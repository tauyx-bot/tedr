export type ProviderId = "codex" | "pi" | "cursor";

export interface LineTransport {
  writeLine(value: unknown): void;
  onLine(listener: (line: string) => void): () => void;
  onClose(listener: (info: unknown) => void): () => void;
  close(): Promise<void>;
}

export interface AgentEvent {
  type: string;
  [key: string]: unknown;
}

export interface SessionSummary {
  id: string;
  title: string | null;
  cwd: string | null;
  updatedAt: number | null;
  raw?: unknown;
}

export interface Capabilities {
  models: boolean;
  thinking: boolean;
  plans: boolean;
  goals: boolean;
  asks: boolean;
  approvals: boolean;
  images: boolean;
  interrupt: boolean;
}

export interface AskChoice {
  id: string;
  label: string;
  kind?: "allow" | "allow_always" | "deny" | string;
  description?: string;
}

export interface AskQuestionOption {
  label: string;
  description?: string;
}

export interface AskQuestion {
  id: string;
  header?: string;
  question: string;
  options: AskQuestionOption[];
  multiSelect: boolean;
  allowOther: boolean;
}

export interface AgentAsk {
  id: string;
  kind: "permission" | "questions" | "select" | "confirm" | "input" | "editor" | string;
  title: string;
  message?: string;
  choices?: AskChoice[];
  questions?: AskQuestion[];
  options?: string[];
  placeholder?: string;
  prefill?: string;
  /** Permission asks: the exact command / directory / file changes the user is approving. */
  command?: string;
  cwd?: string;
  changes?: AgentFileChange[];
  /** Extra access the agent asks for, one readable line each. */
  permissions?: string[];
}

export interface AgentFileChange {
  path: string;
  kind?: string;
  diff?: string;
}

export interface AgentAnswer {
  choice?: string;
  answers?: Record<string, string | string[]>;
  value?: string;
  confirmed?: boolean;
  cancelled?: boolean;
}

export interface AgentModel {
  id: string;
  name: string;
  provider?: string | null;
  reasoning?: string[];
  defaultReasoning?: string | null;
}

export interface AgentAttachment {
  kind: "image";
  path?: string;
  data?: string;
  mimeType?: string;
  name?: string;
}

/** What the open session runs with, as far as the agent says. */
export interface AgentSettings {
  model?: string;
  thinking?: string;
  permission?: string;
}

/**
 * How a turn ended. `turn-completed` events carry it as `outcome` (absent: completed),
 * with the reason in `error` when it failed.
 */
export type TurnOutcome = "completed" | "interrupted" | "failed";

export interface AgentAdapter {
  readonly provider: ProviderId;
  settings?(): AgentSettings;
  onEvent(listener: (event: AgentEvent) => void): () => void;
  listSessions(limit?: number): Promise<SessionSummary[]>;
  openSession(sessionId?: string, cwd?: string): Promise<{ sessionId: string }>;
  send(text: string, attachments?: AgentAttachment[]): Promise<{ accepted: true; turnId?: string | null }>;
  interrupt(): Promise<void>;
  answer?(requestId: string, answer: AgentAnswer): Promise<void>;
  listModels?(): Promise<AgentModel[]>;
  setModel?(modelId: string): Promise<void>;
  setThinking?(level: string): Promise<void>;
  setPermissionMode?(mode: string): Promise<void>;
  goal?(action: string, objective: string): Promise<unknown>;
  capabilities(): Capabilities;
  close(): Promise<void>;
}
