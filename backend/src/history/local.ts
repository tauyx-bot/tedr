import { existsSync, readFileSync, readdirSync, readSync, closeSync, openSync, statSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { homedir } from "node:os";
import { basename, join, resolve } from "node:path";
import type { ProviderId } from "../providers/types.ts";
import type { HistoryProject, HistorySession } from "./types.ts";

const str = (value: unknown): string => (typeof value === "string" ? value : "");
const readJson = (path: string): any => {
  try {
    return JSON.parse(readFileSync(path, "utf8"));
  } catch {
    return null;
  }
};
const clean = (value: string): string => value.replace(/\s+/g, " ").trim().slice(0, 180);
const normPath = (value: string): string => value.replace(/^\\\\\?\\/, "").replace(/\\/g, "/").replace(/\/+$/, "");

export function projectFromCwd(cwd: string | null | undefined, home = homedir()): { projectKey: string; projectName: string } {
  const p = normPath(str(cwd));
  const h = normPath(home);
  if (!p || p === "/" || /^[A-Za-z]:$/.test(p)) return { projectKey: "unassigned", projectName: "未归属项目" };
  if (p.toLowerCase() === h.toLowerCase()) return { projectKey: "personal", projectName: "个人对话" };
  const name = p.split("/").filter(Boolean).pop() || "未归属项目";
  return { projectKey: "dir:" + p.toLowerCase(), projectName: clean(name) || "未归属项目" };
}

function walkFiles(root: string, match: (path: string) => boolean, depth = 8): string[] {
  const out: string[] = [];
  const visit = (dir: string, left: number): void => {
    if (left < 0) return;
    let entries: import("node:fs").Dirent[] = [];
    try {
      entries = readdirSync(dir, { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      const path = join(dir, entry.name);
      if (entry.isDirectory()) visit(path, left - 1);
      else if (entry.isFile() && match(path)) out.push(path);
    }
  };
  visit(root, depth);
  return out;
}

interface CodexDesktopState {
  assignments: Record<string, any>;
  projects: Map<string, { name: string; rank: number; pinned: boolean }>;
  pinned: Set<string>;
  pinnedRank: Map<string, number>;
  threadRank: Map<string, Map<string, number>>;
}

function codexDesktopState(home: string): CodexDesktopState {
  const values: Record<string, any> = {};
  try {
    const db = new DatabaseSync(join(home, ".codex", ".codex-global-state.sqlite"), { readOnly: true });
    try {
      for (const row of db.prepare("select key, value from settings where scope = 'global'").all() as any[]) {
        if (/^(remote-projects|local-projects|project-order|pinned-project-ids|pinned-thread-ids|thread-project-assignments|sidebar-project-thread-orders|projectless-thread-ids)$/.test(row.key)) {
          try {
            values[row.key] = JSON.parse(row.value);
          } catch {}
        }
      }
    } finally {
      db.close();
    }
  } catch {}
  const json = readJson(join(home, ".codex", ".codex-global-state.json")) ?? {};
  for (const key of Object.keys(values)) json[key] = values[key];
  const order: string[] = Array.isArray(json["project-order"]) ? json["project-order"] : [];
  const pinnedProjects = new Set<string>(Array.isArray(json["pinned-project-ids"]) ? json["pinned-project-ids"] : []);
  const projects = new Map<string, { name: string; rank: number; pinned: boolean }>();
  const addProject = (id: string, name: string) => {
    if (!id || !name) return;
    const index = order.indexOf(id);
    projects.set(id, { name: clean(name), rank: index < 0 ? 9999 : index, pinned: pinnedProjects.has(id) });
  };
  const remotes: any[] = Array.isArray(json["remote-projects"]) ? json["remote-projects"] : [];
  for (const p of remotes) addProject(str(p?.id), str(p?.label) || str(p?.name) || str(p?.remotePath).split("/").filter(Boolean).pop() || "");
  const locals = json["local-projects"];
  if (Array.isArray(locals)) {
    for (const p of locals) addProject(str(p?.id), str(p?.label) || str(p?.name));
  } else if (locals && typeof locals === "object") {
    for (const [id, p] of Object.entries(locals) as [string, any][]) addProject(str(p?.id) || id, str(p?.label) || str(p?.name));
  }
  const assignments: Record<string, any> =
    json["thread-project-assignments"] && typeof json["thread-project-assignments"] === "object"
      ? json["thread-project-assignments"]
      : {};
  const threadRank = new Map<string, Map<string, number>>();
  for (const [projectId, orderValue] of Object.entries(json["sidebar-project-thread-orders"] ?? {}) as [string, any][]) {
    const ranks = new Map<string, number>();
    for (const [index, id] of (Array.isArray(orderValue?.threadIds) ? orderValue.threadIds : []).entries()) ranks.set(id, index);
    threadRank.set(projectId, ranks);
  }
  const pinnedList: string[] = Array.isArray(json["pinned-thread-ids"]) ? json["pinned-thread-ids"] : [];
  return {
    assignments,
    projects,
    pinned: new Set(pinnedList),
    pinnedRank: new Map(pinnedList.map((id, index) => [id, index])),
    threadRank,
  };
}

export function readCodexHistory(home = homedir()): HistorySession[] {
  const dbPath = join(home, ".codex", "state_5.sqlite");
  if (!existsSync(dbPath)) return [];
  let db: DatabaseSync;
  try {
    db = new DatabaseSync(dbPath, { readOnly: true });
  } catch {
    return [];
  }
  let raw: HistorySession[] = [];
  try {
    const cols = new Set((db.prepare("pragma table_info(threads)").all() as any[]).map((row) => row.name));
    if (!cols.has("id") || !cols.has("updated_at")) return [];
    const pick = (name: string, fallback: string) => (cols.has(name) ? name : `${fallback} as ${name}`);
    const rows = db
      .prepare(
        `select id, ${pick("title", "null")}, ${pick("name", "null")}, ${pick("cwd", "null")}, updated_at, ${pick("updated_at_ms", "null")}, ${pick("rollout_path", "null")}, ${pick("archived", "0")}, ${pick("is_pinned", "0")}, ${pick("first_user_message", "null")}, ${pick("preview", "null")} from threads`,
      )
      .all() as any[];
    raw = rows
      .filter((row) => !row.archived && !normPath(str(row.rollout_path)).includes("/archived_sessions/"))
      .map((row) => {
        const cwd = normPath(str(row.cwd)) || null;
        const project = projectFromCwd(cwd, home);
        return {
          id: String(row.id),
          provider: "codex" as const,
          title: clean(str(row.title) || str(row.name) || str(row.first_user_message) || str(row.preview) || String(row.id)),
          cwd,
          updatedAt: Number(row.updated_at_ms ?? (row.updated_at ? row.updated_at * 1000 : 0)),
          pinned: Boolean(row.is_pinned),
          nativePinned: Boolean(row.is_pinned),
          projectKey: project.projectKey,
          projectName: project.projectName,
          projectRank: 100000,
          threadRank: null,
          path: normPath(str(row.rollout_path)) || undefined,
        };
      });
  } catch {
    return [];
  } finally {
    try {
      db.close();
    } catch {}
  }

  const desktop = codexDesktopState(home);
  const ordered = raw.map((session) => {
    const projectId = desktop.assignments[session.id]?.projectId;
    const project = projectId ? desktop.projects.get(String(projectId)) : null;
    const pinned = desktop.pinned.has(session.id) || session.pinned;
    const manual = projectId ? desktop.threadRank.get(String(projectId))?.get(session.id) : undefined;
    return {
      session: {
        ...session,
        projectKey: project ? "codex:" + projectId : "chats",
        projectName: project ? project.name : "最近",
        projectRank: project ? project.rank : 100000,
        threadRank: pinned ? desktop.pinnedRank.get(session.id) ?? 999999 : manual ?? 999999,
        pinned,
      },
      order: [
        project ? project.rank : 100000,
        pinned ? 0 : 1,
        pinned ? desktop.pinnedRank.get(session.id) ?? 999999 : manual ?? 999999,
        -session.updatedAt,
      ],
    };
  });
  ordered.sort((a, b) => {
    for (let i = 0; i < a.order.length; i++) {
      if (a.order[i]! !== b.order[i]!) return a.order[i]! - b.order[i]!;
    }
    return a.session.id.localeCompare(b.session.id);
  });
  return ordered.map((item) => item.session);
}

/** Apply Codex Desktop's native project/metadata ordering to sessions read elsewhere. */
export function applyCodexDesktopOrdering(sessions: HistorySession[], home = homedir()): HistorySession[] {
  if (!sessions.length) return sessions;
  const desktop = codexDesktopState(home);
  const ordered = sessions.map((session) => {
    const projectId = desktop.assignments[session.id]?.projectId;
    const project = projectId ? desktop.projects.get(String(projectId)) : null;
    const pinned = desktop.pinned.has(session.id) || session.pinned;
    const manual = projectId ? desktop.threadRank.get(String(projectId))?.get(session.id) : undefined;
    return {
      session: {
        ...session,
        projectKey: project ? "codex:" + projectId : "chats",
        projectName: project ? project.name : "最近",
        projectRank: project ? project.rank : 100000,
        threadRank: pinned ? desktop.pinnedRank.get(session.id) ?? 999999 : manual ?? 999999,
        pinned,
      },
      order: [
        project ? project.rank : 100000,
        pinned ? 0 : 1,
        pinned ? desktop.pinnedRank.get(session.id) ?? 999999 : manual ?? 999999,
        -session.updatedAt,
      ],
    };
  });
  ordered.sort((a, b) => {
    for (let i = 0; i < a.order.length; i++) {
      if (a.order[i]! !== b.order[i]!) return a.order[i]! - b.order[i]!;
    }
    return a.session.id.localeCompare(b.session.id);
  });
  return ordered.map((entry) => entry.session);
}

export function readPiHistory(home = homedir()): HistorySession[] {
  const root = process.env.PI_CODING_AGENT_DIR ?? join(home, ".pi", "agent");
  const out: HistorySession[] = [];
  for (const path of walkFiles(join(root, "sessions"), (file) => file.endsWith(".jsonl"))) {
    let stat: import("node:fs").Stats;
    try {
      stat = statSync(path);
    } catch {
      continue;
    }
    let text = "";
    let fd: number | undefined;
    try {
      fd = openSync(path, "r");
      const buffer = Buffer.alloc(Math.min(stat.size, 131072));
      const read = readSync(fd, buffer, 0, buffer.length, 0);
      text = buffer.subarray(0, read).toString("utf8");
    } catch {
      continue;
    } finally {
      if (fd !== undefined) {
        try {
          closeSync(fd);
        } catch {}
      }
    }
    let header: any = null;
    let name = "";
    let first = "";
    let cwd = "";
    for (const line of text.split("\n")) {
      if (!line.trim()) continue;
      let entry: any;
      try {
        entry = JSON.parse(line);
      } catch {
        continue;
      }
      if (entry.type === "session") {
        header = entry;
        cwd = str(entry.cwd);
      } else if (entry.type === "session_info" && str(entry.name)) {
        name = entry.name;
      } else if (!first && entry.type === "message" && entry.message?.role === "user") {
        const content = entry.message.content;
        first =
          typeof content === "string"
            ? content
            : Array.isArray(content)
              ? content.filter((block: any) => block?.type === "text").map((block: any) => block.text).join(" ")
              : "";
      }
    }
    if (!header) continue;
    const id = str(header.id) || basename(path, ".jsonl");
    const project = projectFromCwd(cwd || null, home);
    out.push({
      id,
      provider: "pi",
      title: clean(name || first || id),
      cwd: cwd || null,
      updatedAt: stat.mtimeMs,
      pinned: false,
      projectKey: project.projectKey,
      projectName: project.projectName,
      projectRank: 100000,
      threadRank: null,
      path,
    });
  }
  return out.sort((a, b) => b.updatedAt - a.updatedAt);
}

export function readCursorHistory(home = homedir()): HistorySession[] {
  const seen = new Set<string>();
  const out: HistorySession[] = [];
  const add = (path: string, meta: any, fallback: number) => {
    const id = basename(resolve(path, ".."));
    if (!id || seen.has(id) || meta?.hasConversation === false) return;
    seen.add(id);
    const cwd = str(meta?.cwd) || null;
    const project = projectFromCwd(cwd, home);
    out.push({
      id,
      provider: "cursor",
      path: resolve(path, "..", "store.db"),
      title: clean(str(meta?.title) || `Cursor · ${id.slice(0, 8)}`),
      cwd,
      updatedAt: Number(meta?.updatedAtMs ?? meta?.createdAtMs ?? fallback),
      pinned: false,
      projectKey: project.projectKey,
      projectName: project.projectName,
      projectRank: 100000,
      threadRank: null,
    });
  };
  for (const path of walkFiles(join(home, ".cursor", "acp-sessions"), (file) => basename(file) === "meta.json", 2)) {
    try {
      add(path, readJson(path), statSync(path).mtimeMs);
    } catch {}
  }
  for (const path of walkFiles(join(home, ".cursor", "chats"), (file) => basename(file) === "meta.json", 4)) {
    try {
      add(path, readJson(path), statSync(path).mtimeMs);
    } catch {}
  }
  return out.sort((a, b) => b.updatedAt - a.updatedAt);
}

export const LOCAL_READERS: Record<ProviderId, (home?: string) => HistorySession[]> = {
  codex: readCodexHistory,
  pi: readPiHistory,
  cursor: readCursorHistory,
};

export function readLocalHistory(provider: ProviderId, home = homedir()): HistorySession[] {
  return LOCAL_READERS[provider](home);
}

/** Build the tree the sidebar uses: projects in first-seen order, sessions in native order. */
export function groupProjects(sessions: HistorySession[]): HistoryProject[] {
  const map = new Map<string, HistoryProject>();
  for (const session of sessions) {
    let project = map.get(session.projectKey);
    if (!project) {
      project = {
        key: session.projectKey,
        provider: session.provider,
        name: session.projectName,
        rank: session.projectRank,
        pinned: false,
        sessionCount: 0,
        pinnedCount: 0,
      };
      map.set(session.projectKey, project);
    }
    project.sessionCount += 1;
    if (session.pinned) project.pinnedCount += 1;
  }
  return [...map.values()].sort((a, b) => a.rank - b.rank);
}
