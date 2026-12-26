import { statSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { readSessionPreview, type PreviewItem } from "./preview.ts";
import type { HistorySession } from "./types.ts";

export interface Preview {
  /** Changes whenever the session's file does; equal revisions mean equal items. */
  rev: string;
  items: PreviewItem[];
}

function stamp(path: string): string {
  try {
    const stat = statSync(path);
    return `${stat.size}:${stat.mtimeMs}`;
  } catch {
    return "-";
  }
}

function localRevision(session: HistorySession, home: string): string {
  if (session.provider !== "cursor") return session.path ? stamp(session.path) : "-";
  // Cursor's store is SQLite: recent writes may only be in the WAL.
  const db = session.path || join(home, ".cursor", "acp-sessions", session.id, "store.db");
  return `${stamp(db)}/${stamp(`${db}-wal`)}`;
}

/** Recently opened previews, revalidated by revision so an unchanged session is never re-read. */
export class PreviewCache {
  private readonly entries = new Map<string, Preview>();
  private readonly limit: number;

  constructor(limit = 64) {
    this.limit = limit;
  }

  get(key: string): Preview | undefined {
    const found = this.entries.get(key);
    if (found) {
      this.entries.delete(key);
      this.entries.set(key, found);
    }
    return found;
  }

  set(key: string, preview: Preview): Preview {
    this.entries.delete(key);
    this.entries.set(key, preview);
    if (this.entries.size > this.limit) this.entries.delete(this.entries.keys().next().value!);
    return preview;
  }

  local(key: string, session: HistorySession, limit: number, home = homedir()): Preview {
    const rev = localRevision(session, home);
    const cached = this.get(key);
    if (cached?.rev === rev) return cached;
    return this.set(key, { rev, items: readSessionPreview(session, limit, home) });
  }
}
