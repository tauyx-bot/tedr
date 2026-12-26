// The live state of every session the Runtime has touched, kept here so a mod
// only displays and sends actions. Every change bumps `rev` and yields a patch
// the subscribed client applies on top of its snapshot.
import { randomUUID } from "node:crypto";
import type {
  ChatItem,
  PatchOp,
  QueuedMessage,
  SessionAsk,
  SessionPhase,
  SessionState,
  SessionSummary,
} from "../protocol/index.ts";

type Message = Record<string, unknown>;

export class SessionStateStore {
  private readonly states = new Map<string, SessionState>();
  private readonly touched = new Map<string, number>();
  private readonly pending = new Map<string, PatchOp[]>();

  private readonly epoch: string;
  constructor(epoch: string) {this.epoch=epoch;}

  /** Ops collected since the last take(key); called once per delivered batch. */
  take(key: string): { from: number; to: number; ops: PatchOp[] } | null {
    const ops = this.pending.get(key);
    if (!ops || !ops.length) return null;
    this.pending.delete(key);
    const state = this.ensure(key);
    const from = state.rev;
    state.rev += 1;
    this.touched.set(key, Date.now());
    return { from, to: state.rev, ops };
  }

  private ensure(key: string): SessionState {
    let state = this.states.get(key);
    if (!state) {
      state = this.fresh(key);
      this.states.set(key, state);
    }
    return state;
  }

  private fresh(key: string): SessionState {
    return {
      key,
      epoch: this.epoch,
      rev: 0,
      phase: "idle",
      turn: null,
      items: [],
      asks: [],
      plan: null,
      progress: null,
      queue: [],
      settings: {},
      usage: null,
      error: null,
      unread: false,
    };
  }

  /** Reading a session nobody has used doesn't create one: it would only show up in every summary list. */
  snapshot(key: string): SessionState {
    return this.states.get(key) ?? this.fresh(key);
  }

  has(key: string): boolean {
    return this.states.has(key);
  }

  summaryOf(state: SessionState): SessionSummary {
    return {
      key: state.key,
      phase: state.phase,
      unread: state.unread,
      asks: state.asks.length,
      ...(state.error ? { error: state.error.message } : {}),
      updatedAt: this.touched.get(state.key) ?? 0,
    };
  }

  summaries(): SessionSummary[] {
    return [...this.states.values()].map((state) => this.summaryOf(state));
  }

  private flush(state: SessionState, ops: PatchOp[]): void {
    if (!ops.length) return;
    const list = this.pending.get(state.key) ?? [];
    for (const op of ops) {
      const last = list[list.length - 1];
      // One append per item and batch, not one per token.
      if (op.op === "append" && last?.op === "append" && last.id === op.id) list[list.length - 1] = { ...op, text: last.text + op.text };
      else list.push(op);
    }
    this.pending.set(state.key, list);
  }

  /** Server-only changes (settings after a control request, unread flag). */
  patch(key: string, change: (state: SessionState, ops: PatchOp[]) => void): void {
    const state = this.ensure(key);
    const ops: PatchOp[] = [];
    change(state, ops);
    this.flush(state, ops);
  }

  /** Derives the next state from the SessionManager's event stream. */
  apply(message: Message): void {
    const event = String(message.event ?? "");
    const key = String(message.key ?? "");
    if (!key || !event.startsWith("session.")) return;
    if (event === "session.created") {
      this.ensure(key);
      return;
    }
    const state = this.ensure(key);
    const ops: PatchOp[] = [];
    switch (event) {
      case "session.status": {
        const status = String(message.status ?? "");
        const phase: SessionPhase =
          status === "working" ? "working" : status === "connecting" ? "starting" : status === "error" ? "error" : state.asks.length ? "waiting" : "idle";
        const wasWorking = state.phase === "working";
        if (phase !== state.phase) {
          state.phase = phase;
          ops.push({ op: "set", field: "phase", value: phase });
        }
        if (phase === "working" && !state.turn) {
          state.turn = { id: randomUUID(), startedAt: Date.now() };
          ops.push({ op: "set", field: "turn", value: state.turn });
        }
        if (phase === "working" && state.plan) {
          state.plan = null; // work on: the proposal was taken up or talked past
          ops.push({ op: "set", field: "plan", value: null });
        }
        if (phase !== "working" && state.turn) {
          state.turn = null;
          ops.push({ op: "set", field: "turn", value: null });
        }
        if (wasWorking && (phase === "idle" || phase === "waiting") && !state.unread) {
          state.unread = true;
          ops.push({ op: "set", field: "unread", value: true });
        }
        if (status === "error") {
          state.error = { code: "agent", message: String(message.error ?? "Agent 错误"), retryable: true };
          ops.push({ op: "set", field: "error", value: state.error });
        } else if (state.error) {
          state.error = null;
          ops.push({ op: "set", field: "error", value: null });
        }
        break;
      }
      case "session.item": {
        const item = message.item as ChatItem | undefined;
        if (!item || typeof item.id !== "string" || !item.id) return;
        const index = state.items.findIndex((entry) => entry.id === item.id);
        let next: ChatItem;
        if (index >= 0) {
          next = { ...state.items[index], ...item } as ChatItem;
          state.items[index] = next;
        } else {
          if (!item.kind) return; // an update for a row that isn't there
          next = item;
          state.items.push(next);
        }
        ops.push({ op: "upsert", item: next });
        break;
      }
      case "session.item-removed": {
        const id = String(message.itemId ?? "");
        const next = state.items.filter((entry) => entry.id !== id);
        if (next.length === state.items.length) break;
        state.items = next;
        ops.push({ op: "remove", id });
        break;
      }
      case "session.proposal": {
        state.plan = message.plan ?? null;
        ops.push({ op: "set", field: "plan", value: state.plan });
        break;
      }
      case "session.delta": {
        const id = String(message.itemId ?? "");
        const text = String(message.delta ?? "");
        const index = state.items.findIndex((entry) => entry.id === id);
        if (index >= 0) {
          const previous = state.items[index] as ChatItem;
          state.items[index] = { ...previous, text: String(previous.text ?? "") + text };
          ops.push({ op: "append", id, text });
        } else {
          const item: ChatItem = { id, kind: String(message.kind ?? "assistant"), text };
          state.items.push(item);
          ops.push({ op: "upsert", item });
        }
        break;
      }
      case "session.ask": {
        const ask = message.ask as SessionAsk | undefined;
        if (!ask || ask.id === undefined) return;
        if (!state.asks.some((entry) => String(entry.id) === String(ask.id))) state.asks.push(ask);
        ops.push({ op: "asks", list: [...state.asks] });
        if (state.phase !== "working" && state.phase !== "starting" && state.phase !== "error") {
          state.phase = "waiting";
          ops.push({ op: "set", field: "phase", value: "waiting" });
        }
        break;
      }
      case "session.ask-resolved": {
        const next = state.asks.filter((entry) => String(entry.id) !== String(message.requestId));
        if (next.length !== state.asks.length) {
          state.asks = next;
          ops.push({ op: "asks", list: [...state.asks] });
        }
        if (state.phase === "waiting" && !state.asks.length) {
          state.phase = state.turn ? "working" : "idle";
          ops.push({ op: "set", field: "phase", value: state.phase });
        }
        break;
      }
      case "session.plan": {
        const steps = Array.isArray(message.steps) ? (message.steps as Array<{ text?: string; status?: string }>) : [];
        state.progress = steps;
        ops.push({ op: "set", field: "progress", value: steps });
        break;
      }
      case "session.queue": {
        const list = Array.isArray(message.list) ? (message.list as QueuedMessage[]) : [];
        state.queue = list.map((entry) => ({
          id: String(entry.id ?? ""),
          text: String(entry.text ?? ""),
          ...(entry.attachments ? { attachments: entry.attachments } : {}),
        }));
        ops.push({ op: "queue", list: [...state.queue] });
        break;
      }
      default:
        return;
    }
    this.flush(state, ops);
  }
}

/** Applies one patch on top of a state copy (used by tests and by nobody else). */
export function applyOps(state: SessionState, ops: PatchOp[]): SessionState {
  const next: SessionState = { ...state, items: [...state.items], asks: [...state.asks], queue: [...state.queue] };
  for (const op of ops) {
    if (op.op === "set") {
      (next as unknown as Record<string, unknown>)[op.field] = op.value;
    } else if (op.op === "upsert") {
      const index = next.items.findIndex((entry) => entry.id === op.item.id);
      if (index >= 0) next.items[index] = { ...next.items[index], ...op.item } as ChatItem;
      else next.items.push(op.item);
    } else if (op.op === "append") {
      const index = next.items.findIndex((entry) => entry.id === op.id);
      if (index >= 0) {
        const previous = next.items[index] as ChatItem;
        next.items[index] = { ...previous, text: String(previous.text ?? "") + op.text };
      }
    } else if (op.op === "remove") {
      next.items = next.items.filter((entry) => entry.id !== op.id);
    } else if (op.op === "asks") {
      next.asks = [...op.list];
    } else if (op.op === "queue") {
      next.queue = [...op.list];
    }
  }
  next.rev = state.rev + 1;
  return next;
}
