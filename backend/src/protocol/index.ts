export const PROTOCOL_VERSION = 2 as const;

export type ClientHello = {
  t: "hello";
  v: number;
  token: string;
  client?: string;
};

export type ServerWelcome = {
  t: "welcome";
  v: number;
  protocol: number;
  runtimeId: string;
  epoch: string;
  pid: number;
  buildId?: string;
};

export type ClientRequest = {
  t: "req";
  id: string;
  op: string;
  [key: string]: unknown;
};

export type ServerResponse =
  | { t: "res"; id: string; ok: true; data?: unknown }
  | { t: "res"; id: string; ok: false; error: { code: string; message: string; retryable?: boolean } };

export type ClientMessage = ClientHello | ClientRequest | { t: "ack"; n?: number };
export type ServerMessage = ServerWelcome | ServerResponse | { t: "status"; [key: string]: unknown };

export function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function isClientHello(value: unknown): value is ClientHello {
  return (
    isObject(value) &&
    value.t === "hello" &&
    typeof value.v === "number" &&
    typeof value.token === "string"
  );
}

export function isClientRequest(value: unknown): value is ClientRequest {
  return (
    isObject(value) &&
    value.t === "req" &&
    typeof value.id === "string" &&
    typeof value.op === "string"
  );
}

// ---- Session state (protocol v2) ------------------------------------------

export type SessionPhase = "idle" | "starting" | "working" | "waiting" | "error";

export interface ChatItem {
  messagePhase?: "commentary" | "final_answer";
  turnId?: string;
  turnDone?: boolean;
  turnMs?: number;
  id: string;
  kind: string;
  text: string;
  name?: string;
  status?: string;
  output?: string;
  exitCode?: number;
  durationMs?: number;
  time?: number;
  images?: number;
  imageRefs?: (string | null)[];
  pending?: boolean;
  failed?: boolean;
  clientId?: string;
  [key: string]: unknown;
}

export interface SessionAsk {
  id: string;
  kind: string;
  title: string;
  message?: string;
  choices?: unknown[];
  questions?: unknown[];
  options?: string[];
  placeholder?: string;
  prefill?: string;
  command?: string;
  cwd?: string;
  changes?: unknown[];
  [key: string]: unknown;
}

export interface SessionSettings {
  model?: string;
  thinking?: string;
  permission?: string;
}

export interface QueuedMessage {
  id: string;
  text: string;
  /** How many files go with it; the Runtime keeps the files' paths. */
  attachments?: number;
}

export interface SessionState {
  key: string;
  epoch: string;
  rev: number;
  phase: SessionPhase;
  turn: { id: string; startedAt: number } | null;
  items: ChatItem[];
  asks: SessionAsk[];
  /** A plan the agent proposed and nobody has answered: `id` is the item with its text. */
  plan: { id: string } | unknown | null;
  progress: Array<{ text?: string; status?: string }> | null;
  queue: QueuedMessage[];
  settings: SessionSettings;
  usage: { used: number; limit: number } | null;
  error: { code: string; message: string; retryable: boolean } | null;
  unread: boolean;
}

export interface SessionSummary {
  key: string;
  phase: SessionPhase;
  unread: boolean;
  asks: number;
  error?: string | null;
  updatedAt?: number;
}

export type PatchOp =
  | { op: "set"; field: string; value: unknown }
  | { op: "upsert"; item: ChatItem }
  | { op: "append"; id: string; text: string }
  | { op: "remove"; id: string }
  | { op: "asks"; list: SessionAsk[] }
  | { op: "queue"; list: QueuedMessage[] };
