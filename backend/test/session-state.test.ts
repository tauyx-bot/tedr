import assert from "node:assert/strict";
import test from "node:test";
import { SessionStateStore, applyOps } from "../src/runtime/session-state.ts";

const KEY = "local:codex:s1";

test("session state store: snapshot plus patches equals the final state", () => {
  const store = new SessionStateStore("epoch-1");
  const base = JSON.parse(JSON.stringify(store.snapshot(KEY)));
  let replay = base;
  let patches = 0;

  const feed = (message: Record<string, unknown>): void => {
    store.apply(message);
    const change = store.take(KEY);
    if (!change) return;
    patches += 1;
    assert.equal(change.from, replay.rev, "patches are contiguous");
    replay = applyOps(replay, change.ops);
    assert.equal(replay.rev, change.to);
  };

  feed({ event: "session.status", key: KEY, status: "working" });
  feed({ event: "session.item", key: KEY, item: { id: "m1", kind: "assistant", text: "" } });
  feed({ event: "session.delta", key: KEY, itemId: "m1", delta: "Hello" });
  feed({ event: "session.delta", key: KEY, itemId: "m1", delta: " world" });
  feed({ event: "session.ask", key: KEY, ask: { id: "a1", kind: "permission", title: "run?", command: "ls" } });
  feed({ event: "session.ask-resolved", key: KEY, requestId: "a1" });
  feed({ event: "session.plan", key: KEY, steps: [{ text: "one", status: "completed" }] });
  feed({ event: "session.queue", key: KEY, list: [{ id: "q1", text: "next" }] });
  feed({ event: "session.status", key: KEY, status: "connected" });

  const snap = JSON.parse(JSON.stringify(store.snapshot(KEY)));
  assert.ok(patches >= 8);
  assert.equal(snap.rev, patches);
  assert.equal(snap.phase, "idle");
  assert.equal(snap.unread, true);
  assert.equal(snap.items[0].text, "Hello world");
  assert.equal(snap.asks.length, 0);
  assert.equal(snap.progress?.[0]?.text, "one");
  assert.equal(snap.queue[0]?.text, "next");
  // The replay from the first snapshot must land exactly on the live snapshot.
  assert.deepEqual(replay, snap);
});

test("session state store: an ask puts the phase on waiting until it is resolved", () => {
  const store = new SessionStateStore("epoch-1");
  store.apply({ event: "session.status", key: KEY, status: "connected" });
  store.take(KEY);
  store.apply({ event: "session.ask", key: KEY, ask: { id: "a1", kind: "questions", title: "which?" } });
  let change = store.take(KEY);
  assert.equal(store.snapshot(KEY).phase, "waiting");
  assert.equal(store.snapshot(KEY).asks.length, 1);
  assert.ok(change!.ops.some((op) => op.op === "asks"));
  store.apply({ event: "session.ask-resolved", key: KEY, requestId: "a1" });
  change = store.take(KEY);
  assert.equal(store.snapshot(KEY).phase, "idle");
  assert.equal(store.snapshot(KEY).asks.length, 0);
  assert.deepEqual(store.summaries().map((s) => [s.key, s.phase, s.asks]), [[KEY, "idle", 0]]);
});


test("session state replay handles tool updates, multiple asks, errors and reconnect summary", () => {
  const store = new SessionStateStore("epoch-2");
  const base = JSON.parse(JSON.stringify(store.snapshot(KEY)));
  let replay = base;
  const feed = (message: Record<string, unknown>): void => {
    store.apply(message);
    const change = store.take(KEY);
    if (change) replay = applyOps(replay, change.ops);
  };
  feed({ event: "session.status", key: KEY, status: "working" });
  feed({ event: "session.item", key: KEY, item: { id: "u1", kind: "user", text: "run", pending: true, clientId: "c1" } });
  feed({ event: "session.item", key: KEY, item: { id: "u1", pending: false } });
  feed({ event: "session.item", key: KEY, item: { id: "th", kind: "thinking", text: "why" } });
  feed({ event: "session.delta", key: KEY, itemId: "th", delta: " now" });
  feed({ event: "session.item", key: KEY, item: { id: "t1", kind: "tool", status: "running", category: "command", text: "npm test" } });
  feed({ event: "session.item", key: KEY, item: { id: "t1", kind: "tool", status: "error", exitCode: 1, output: "failed", durationMs: 12 } });
  feed({ event: "session.status", key: KEY, status: "connected" });
  feed({ event: "session.ask", key: KEY, ask: { id: "a1", kind: "permission", title: "allow?" } });
  feed({ event: "session.ask", key: KEY, ask: { id: "a2", kind: "questions", title: "which?" } });
  feed({ event: "session.ask-resolved", key: KEY, requestId: "a1" });
  feed({ event: "session.ask-resolved", key: KEY, requestId: "a2" });
  feed({ event: "session.status", key: KEY, status: "error", error: "agent crashed" });
  assert.equal(store.snapshot(KEY).phase, "error");
  assert.match(store.snapshot(KEY).error?.message ?? "", /crashed/);
  feed({ event: "session.status", key: KEY, status: "connected" });
  feed({ event: "session.queue", key: KEY, list: [{ id: "q1", text: "queued" }] });
  const snap = JSON.parse(JSON.stringify(store.snapshot(KEY)));
  assert.deepEqual(replay, snap);
  assert.equal(snap.items.find((i: any) => i.id === "th").text, "why now");
  assert.equal(snap.items.find((i: any) => i.id === "t1").status, "error");
  assert.equal(snap.items.find((i: any) => i.id === "t1").exitCode, 1);
  assert.equal(snap.items.find((i: any) => i.id === "u1").pending, false);
  assert.equal(snap.unread, true);
  assert.equal(snap.queue.length, 1);
});

test("session state patch replay matches snapshot for a pseudo-random event sequence", () => {
  const store = new SessionStateStore("epoch-r");
  let replay: any = JSON.parse(JSON.stringify(store.snapshot(KEY)));
  let seed = 7;
  const rnd = () => ((seed = (seed * 1103515245 + 12345) & 0x7fffffff) / 0x7fffffff);
  const feed = (message: Record<string, unknown>): void => {
    store.apply(message);
    const change = store.take(KEY);
    if (change) replay = applyOps(replay, change.ops);
  };
  for (let n = 0; n < 200; n++) {
    const pick = Math.floor(rnd() * 6);
    if (pick === 0) feed({ event: "session.status", key: KEY, status: rnd() > 0.5 ? "working" : "connected" });
    else if (pick === 1) feed({ event: "session.item", key: KEY, item: { id: `i${n % 7}`, kind: "assistant", text: `part${n}` } });
    else if (pick === 2) feed({ event: "session.delta", key: KEY, itemId: `i${n % 7}`, delta: "x" });
    else if (pick === 3) feed({ event: "session.ask", key: KEY, ask: { id: `ask${n % 3}`, kind: "permission", title: "ok?" } });
    else if (pick === 4) feed({ event: "session.ask-resolved", key: KEY, requestId: `ask${n % 3}` });
    else feed({ event: "session.queue", key: KEY, list: rnd() > 0.5 ? [{ id: "q", text: "t" }] : [] });
  }
  const snap = JSON.parse(JSON.stringify(store.snapshot(KEY)));
  assert.deepEqual(replay, snap);
});
