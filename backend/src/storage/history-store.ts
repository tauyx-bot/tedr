import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import type { HistoryProject, HistorySession } from "../history/index.ts";
import type { ProviderId } from "../providers/types.ts";

export interface StoredSession extends HistorySession {
  machineId: string;
  ordinal: number;
  syncedAt: number;
}

export interface StoredProject extends HistoryProject {
  machineId: string;
  ordinal: number;
}

export class HistoryStore {
  readonly path: string;
  private readonly db: DatabaseSync;

  constructor(stateDir: string) {
    mkdirSync(stateDir, { recursive: true });
    this.path = join(stateDir, "history.sqlite");
    this.db = new DatabaseSync(this.path);
    this.db.exec(`
      PRAGMA journal_mode = WAL;
      PRAGMA synchronous = NORMAL;
      CREATE TABLE IF NOT EXISTS meta (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
      );
      CREATE TABLE IF NOT EXISTS projects (
        machine_id TEXT NOT NULL,
        provider TEXT NOT NULL,
        key TEXT NOT NULL,
        name TEXT NOT NULL,
        rank INTEGER NOT NULL,
        pinned INTEGER NOT NULL,
        session_count INTEGER NOT NULL,
        pinned_count INTEGER NOT NULL,
        ordinal INTEGER NOT NULL,
        PRIMARY KEY (machine_id, provider, key)
      );
      CREATE TABLE IF NOT EXISTS sessions (
        machine_id TEXT NOT NULL,
        provider TEXT NOT NULL,
        id TEXT NOT NULL,
        title TEXT NOT NULL,
        cwd TEXT,
        project_key TEXT NOT NULL,
        project_name TEXT NOT NULL,
        project_rank INTEGER NOT NULL,
        thread_rank INTEGER,
        updated_at INTEGER NOT NULL,
        pinned INTEGER NOT NULL,
        path TEXT,
        ordinal INTEGER NOT NULL,
        synced_at INTEGER NOT NULL,
        PRIMARY KEY (machine_id, provider, id)
      );
      CREATE INDEX IF NOT EXISTS sessions_profile_order
        ON sessions (machine_id, provider, ordinal);
      CREATE TABLE IF NOT EXISTS drafts (
        session_key TEXT PRIMARY KEY,
        text TEXT NOT NULL,
        updated_at INTEGER NOT NULL
      );
      CREATE TABLE IF NOT EXISTS preferences (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
      );
      CREATE TABLE IF NOT EXISTS timeline (
        session_key TEXT NOT NULL,
        seq INTEGER NOT NULL,
        item_json TEXT NOT NULL,
        PRIMARY KEY (session_key, seq)
      );
    `);
  }

  journalMode(): string {
    const row = this.db.prepare("PRAGMA journal_mode").get() as { journal_mode?: string } | undefined;
    return row?.journal_mode ?? "";
  }

  replaceProfile(machineId: string, provider: ProviderId, sessions: HistorySession[]): void {
    const now = Date.now();
    this.db.exec("BEGIN IMMEDIATE");
    try {
      this.db.prepare("DELETE FROM sessions WHERE machine_id = ? AND provider = ?").run(machineId, provider);
      this.db.prepare("DELETE FROM projects WHERE machine_id = ? AND provider = ?").run(machineId, provider);

      const projectMap = new Map<string, HistoryProject & { ordinal: number }>();
      for (const session of sessions) {
        let project = projectMap.get(session.projectKey);
        if (!project) {
          project = {
            key: session.projectKey,
            provider,
            name: session.projectName,
            rank: session.projectRank,
            pinned: false,
            sessionCount: 0,
            pinnedCount: 0,
            ordinal: projectMap.size,
          };
          projectMap.set(session.projectKey, project);
        }
        project.sessionCount += 1;
        if (session.pinned) project.pinnedCount += 1;
      }
      const insertProject = this.db.prepare(
        `INSERT INTO projects (machine_id, provider, key, name, rank, pinned, session_count, pinned_count, ordinal)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      );
      for (const project of projectMap.values()) {
        insertProject.run(
          machineId,
          provider,
          project.key,
          project.name,
          project.rank,
          project.pinned ? 1 : 0,
          project.sessionCount,
          project.pinnedCount,
          project.ordinal,
        );
      }
      const insertSession = this.db.prepare(
        `INSERT INTO sessions
          (machine_id, provider, id, title, cwd, project_key, project_name, project_rank, thread_rank, updated_at, pinned, path, ordinal, synced_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      );
      for (const [ordinal, session] of sessions.entries()) {
        insertSession.run(
          machineId,
          provider,
          session.id,
          session.title,
          session.cwd,
          session.projectKey,
          session.projectName,
          session.projectRank,
          session.threadRank ?? null,
          session.updatedAt,
          session.pinned ? 1 : 0,
          session.path ?? null,
          ordinal,
          now,
        );
      }
      this.db.exec("COMMIT");
    } catch (error) {
      this.db.exec("ROLLBACK");
      throw error;
    }
  }

  listProjects(machineId: string, provider?: ProviderId): StoredProject[] {
    const rows = provider
      ? (this.db
          .prepare("SELECT * FROM projects WHERE machine_id = ? AND provider = ? ORDER BY ordinal")
          .all(machineId, provider) as any[])
      : (this.db.prepare("SELECT * FROM projects WHERE machine_id = ? ORDER BY provider, ordinal").all(machineId) as any[]);
    return rows.map((row) => ({
      machineId: row.machine_id,
      key: row.key,
      provider: row.provider,
      name: row.name,
      rank: row.rank,
      pinned: Boolean(row.pinned),
      sessionCount: row.session_count,
      pinnedCount: row.pinned_count,
      ordinal: row.ordinal,
    }));
  }

  listSessions(machineId: string, provider?: ProviderId): StoredSession[] {
    const rows = provider
      ? (this.db
          .prepare("SELECT * FROM sessions WHERE machine_id = ? AND provider = ? ORDER BY ordinal")
          .all(machineId, provider) as any[])
      : (this.db.prepare("SELECT * FROM sessions WHERE machine_id = ? ORDER BY provider, ordinal").all(machineId) as any[]);
    return rows.map((row) => this.toSession(row));
  }

  getSession(machineId: string, id: string, provider?: ProviderId): StoredSession | undefined {
    const row = provider
      ? this.db.prepare("SELECT * FROM sessions WHERE machine_id = ? AND provider = ? AND id = ?").get(machineId, provider, id)
      : this.db.prepare("SELECT * FROM sessions WHERE machine_id = ? AND id = ? ORDER BY provider LIMIT 1").get(machineId, id);
    return row ? this.toSession(row) : undefined;
  }

  private toSession(row: any): StoredSession {
    return {
      machineId: row.machine_id,
      id: row.id,
      provider: row.provider,
      title: row.title,
      cwd: row.cwd,
      projectKey: row.project_key,
      projectName: row.project_name,
      projectRank: row.project_rank,
      threadRank: row.thread_rank,
      updatedAt: row.updated_at,
      pinned: Boolean(row.pinned),
      path: row.path ?? undefined,
      ordinal: row.ordinal,
      syncedAt: row.synced_at,
    };
  }

  setDraft(sessionKey: string, text: string): void {
    this.db
      .prepare(
        `INSERT INTO drafts (session_key, text, updated_at) VALUES (?, ?, ?)
         ON CONFLICT(session_key) DO UPDATE SET text = excluded.text, updated_at = excluded.updated_at`,
      )
      .run(sessionKey, text, Date.now());
  }

  getDraft(sessionKey: string): string | null {
    const row = this.db.prepare("SELECT text FROM drafts WHERE session_key = ?").get(sessionKey) as { text?: string } | undefined;
    return row?.text ?? null;
  }

  setPreference(key: string, value: unknown): void {
    this.db
      .prepare(
        `INSERT INTO preferences (key, value) VALUES (?, ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value`,
      )
      .run(key, JSON.stringify(value));
  }

  getPreference<T = unknown>(key: string): T | null {
    const row = this.db.prepare("SELECT value FROM preferences WHERE key = ?").get(key) as { value?: string } | undefined;
    if (!row?.value) return null;
    try {
      return JSON.parse(row.value) as T;
    } catch {
      return null;
    }
  }

  setMeta(key: string, value: string): void {
    this.db
      .prepare(
        `INSERT INTO meta (key, value) VALUES (?, ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value`,
      )
      .run(key, value);
  }

  getMeta(key: string): string | null {
    const row = this.db.prepare("SELECT value FROM meta WHERE key = ?").get(key) as { value?: string } | undefined;
    return row?.value ?? null;
  }

  replaceTimeline(sessionKey: string, items: unknown[]): void {
    this.db.exec("BEGIN IMMEDIATE");
    try {
      this.db.prepare("DELETE FROM timeline WHERE session_key = ?").run(sessionKey);
      const insert = this.db.prepare("INSERT INTO timeline (session_key, seq, item_json) VALUES (?, ?, ?)");
      for (const [seq, item] of items.entries()) insert.run(sessionKey, seq, JSON.stringify(item));
      this.db.exec("COMMIT");
    } catch (error) {
      this.db.exec("ROLLBACK");
      throw error;
    }
  }

  getTimeline(sessionKey: string): unknown[] {
    const rows = this.db
      .prepare("SELECT item_json FROM timeline WHERE session_key = ? ORDER BY seq")
      .all(sessionKey) as { item_json: string }[];
    return rows.flatMap((row) => {
      try {
        return [JSON.parse(row.item_json)];
      } catch {
        return [];
      }
    });
  }

  close(): void {
    try {
      this.db.close();
    } catch {}
  }
}
