import assert from "node:assert/strict";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import test from "node:test";
import { applyCodexDesktopOrdering, readCodexHistory, readCursorHistory, readPiHistory } from "../src/history/index.ts";
import { HistoryStore, syncLocalHistory } from "../src/storage/index.ts";

async function tempDir(prefix: string): Promise<string> {
  return mkdtemp(join(tmpdir(), prefix));
}

async function removeDir(path: string): Promise<void> {
  await rm(path, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
}

test("native history readers group projects, preserve native order and keep paths internal", async () => {
  const home = await tempDir("cip-home-");
  try {
    await mkdir(join(home, ".codex"), { recursive: true });
    const db = new DatabaseSync(join(home, ".codex", "state_5.sqlite"));
    db.exec(`
      CREATE TABLE threads (
        id TEXT PRIMARY KEY, title TEXT, name TEXT, cwd TEXT, updated_at INTEGER,
        updated_at_ms INTEGER, rollout_path TEXT, archived INTEGER, is_pinned INTEGER,
        first_user_message TEXT, preview TEXT
      );
    `);
    const insert = db.prepare(
      "INSERT INTO threads (id, title, name, cwd, updated_at, updated_at_ms, rollout_path, archived, is_pinned, first_user_message, preview) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    );
    insert.run("t1", "Alpha one", null, "C:\\work\\alpha", 1000, 1000_000, "C:\\roll\\t1.jsonl", 0, 0, null, null);
    insert.run("t2", "Beta two", null, "C:\\work\\beta", 2000, 2000_000, "C:\\roll\\t2.jsonl", 0, 0, null, null);
    insert.run("t3", "Alpha pinned", null, "C:\\work\\alpha", 1500, 1500_000, "C:\\roll\\t3.jsonl", 0, 1, null, null);
    insert.run("t4", "Archived", null, "C:\\work\\alpha", 3000, 3000_000, "C:\\archived_sessions\\t4.jsonl", 0, 0, null, null);
    db.close();
    await writeFile(
      join(home, ".codex", ".codex-global-state.json"),
      JSON.stringify({
        "local-projects": [
          { id: "p1", name: "Alpha" },
          { id: "p2", name: "Beta" },
        ],
        "project-order": ["p2", "p1"],
        "thread-project-assignments": {
          t1: { projectId: "p1" },
          t2: { projectId: "p2" },
          t3: { projectId: "p1" },
        },
        "pinned-thread-ids": ["t3"],
        "sidebar-project-thread-orders": { p1: { threadIds: ["t3", "t1"] } },
      }),
      "utf8",
    );
    const codex = readCodexHistory(home);
    assert.deepEqual(codex.map((s) => s.id), ["t2", "t3", "t1"]);
    assert.equal(codex.find((s) => s.id === "t3")!.pinned, true);
    assert.equal(codex.find((s) => s.id === "t3")!.projectName, "Alpha");
    assert.equal(codex.find((s) => s.id === "t2")!.projectName, "Beta");
    assert.equal(codex.find((s) => s.id === "t2")!.path, "C:/roll/t2.jsonl");

    await mkdir(join(home, ".pi", "agent", "sessions", "--proj--"), { recursive: true });
    await writeFile(
      join(home, ".pi", "agent", "sessions", "--proj--", "s1.jsonl"),
      [
        JSON.stringify({ type: "session", id: "s1", cwd: "/home/me/proj" }),
        JSON.stringify({ type: "message", message: { role: "user", content: [{ type: "text", text: "Fix the parser" }] } }),
      ].join("\n") + "\n",
      "utf8",
    );
    const pi = readPiHistory(home);
    assert.equal(pi.length, 1);
    assert.equal(pi[0]!.provider, "pi");
    assert.equal(pi[0]!.projectName, "proj");
    assert.match(pi[0]!.title, /Fix the parser/);

    await mkdir(join(home, ".cursor", "acp-sessions", "c1"), { recursive: true });
    await writeFile(
      join(home, ".cursor", "acp-sessions", "c1", "meta.json"),
      JSON.stringify({ cwd: "/home/me/other", title: "Cursor chat", updatedAtMs: 12345 }),
      "utf8",
    );
    const cursor = readCursorHistory(home);
    assert.equal(cursor.length, 1);
    assert.equal(cursor[0]!.projectName, "other");
    assert.equal(cursor[0]!.title, "Cursor chat");
  } finally {
    await removeDir(home);
  }
});

test("SQLite store persists profiles, drafts, preferences and restores order", async () => {
  const home = await tempDir("cip-home-");
  const stateDir = await tempDir("cip-state-");
  try {
    await mkdir(join(home, ".codex"), { recursive: true });
    const db = new DatabaseSync(join(home, ".codex", "state_5.sqlite"));
    db.exec(`
      CREATE TABLE threads (
        id TEXT PRIMARY KEY, title TEXT, name TEXT, cwd TEXT, updated_at INTEGER,
        updated_at_ms INTEGER, rollout_path TEXT, archived INTEGER, is_pinned INTEGER,
        first_user_message TEXT, preview TEXT
      );
    `);
    const insert = db.prepare("INSERT INTO threads VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)");
    insert.run("t2", "Second", null, "C:\\work\\beta", 2000, 2000_000, null, 0, 0, null, null);
    insert.run("t1", "First", null, "C:\\work\\alpha", 1000, 1000_000, null, 0, 0, null, null);
    db.close();

    const store = new HistoryStore(stateDir);
    assert.equal(store.journalMode().toLowerCase(), "wal");
    const counts = syncLocalHistory(store, home);
    assert.equal(counts.codex, 2);
    assert.deepEqual(store.listSessions("local", "codex").map((s) => s.id), ["t2", "t1"]);
    const projects = store.listProjects("local", "codex");
    assert.equal(projects.length, 1);
    assert.equal(projects[0]!.key, "chats");
    assert.equal(projects[0]!.name, "最近");

    store.setDraft("local:codex:t1", "写了一半的草稿");
    store.setPreference("pins", { t1: true });
    store.close();

    const reopened = new HistoryStore(stateDir);
    assert.equal(reopened.getDraft("local:codex:t1"), "写了一半的草稿");
    assert.deepEqual(reopened.getPreference("pins"), { t1: true });
    assert.deepEqual(reopened.listSessions("local", "codex").map((s) => s.id), ["t2", "t1"]);
    reopened.close();
  } finally {
    await removeDir(home);
    await removeDir(stateDir);
  }
});

test("codex desktop project grouping applies to sessions read from another machine", async () => {
  const home = await tempDir("cip-home-");
  try {
    await mkdir(join(home, ".codex"), { recursive: true });
    await writeFile(
      join(home, ".codex", ".codex-global-state.json"),
      JSON.stringify({
        "remote-projects": [
          { id: "p1", hostId: "remote:box", remotePath: "/home/t/alpha", label: "alpha" },
          { id: "p2", hostId: "remote:box", remotePath: "/home/t/beta", label: "beta" },
        ],
        "project-order": ["p2", "p1"],
        "thread-project-assignments": {
          a1: { projectId: "p1", projectKind: "remote", hostId: "remote:box" },
          a2: { projectId: "p2", projectKind: "remote", hostId: "remote:box" },
          a3: { projectId: "p1", projectKind: "remote", hostId: "remote:box" },
        },
        "sidebar-project-thread-orders": { p1: { threadIds: ["a3", "a1"] } },
        "pinned-thread-ids": ["a3"],
      }),
      "utf8",
    );
    const raw = [
      { id: "u1", provider: "codex" as const, title: "Unassigned", cwd: "/home/t/random/dir", updatedAt: 9, projectKey: "dir:x", projectName: "dir", projectRank: 100000, threadRank: null, pinned: false },
      { id: "a1", provider: "codex" as const, title: "Alpha one", cwd: "/home/t/alpha", updatedAt: 1, projectKey: "dir:x", projectName: "alpha", projectRank: 100000, threadRank: null, pinned: false },
      { id: "a2", provider: "codex" as const, title: "Beta one", cwd: "/home/t/beta", updatedAt: 2, projectKey: "dir:y", projectName: "beta", projectRank: 100000, threadRank: null, pinned: false },
      { id: "a3", provider: "codex" as const, title: "Alpha pinned", cwd: "/home/t/alpha", updatedAt: 3, projectKey: "dir:x", projectName: "alpha", projectRank: 100000, threadRank: null, pinned: false },
    ];
    const ordered = applyCodexDesktopOrdering(raw, home);
    assert.deepEqual(ordered.map((item) => item.id), ["a2", "a3", "a1", "u1"]);
    assert.deepEqual(
      ordered.map((item) => [item.projectKey, item.projectName]),
      [
        ["codex:p2", "beta"],
        ["codex:p1", "alpha"],
        ["codex:p1", "alpha"],
        ["chats", "最近"],
      ],
    );
    assert.equal(ordered[1]!.pinned, true);
    assert.equal(ordered[3]!.pinned, false);
  } finally {
    await removeDir(home);
  }
});
