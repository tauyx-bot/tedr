import { JsonRpcClient } from "./jsonrpc.ts";
import { normalizeFileChanges } from "./changes.ts";
import type { AgentAdapter, AgentAnswer, AgentAttachment, AgentEvent, Capabilities, LineTransport, SessionSummary } from "./types.ts";

export interface CursorOptions {
  transport: LineTransport;
  cwd: string;
  clientName?: string;
  clientVersion?: string;
}

/** ACP's allow_once / allow_always / reject_once / reject_always in the page's words. */
function choiceKind(kind: unknown): string {
  const text = String(kind ?? "");
  if (text === "allow_always") return "allow_always";
  return text.startsWith("allow") ? "allow" : "deny";
}

/** What the tool call would do, as far as ACP tells: its command, directory and edits. */
function callDetails(call: any): Record<string, unknown> {
  const input = call?.rawInput && typeof call.rawInput === "object" ? call.rawInput : {};
  const command = Array.isArray(input.command) ? input.command.map(String).join(" ") : typeof input.command === "string" ? input.command : "";
  const cwd = [input.cwd, input.workingDirectory].find((value) => typeof value === "string" && value);
  const side = (text: unknown, mark: string): string[] => (typeof text === "string" && text ? text.replace(/\n$/, "").split("\n").map((line) => mark + line) : []);
  const changes = normalizeFileChanges(
    (Array.isArray(call?.content) ? call.content : [])
      .filter((block: any) => block?.type === "diff")
      .map((block: any) => ({ path: block.path, kind: block.oldText ? "update" : "add", diff: [...side(block.oldText, "-"), ...side(block.newText, "+")].join("\n") || undefined })),
  );
  return { ...(command ? { command } : {}), ...(cwd ? { cwd } : {}), ...(changes.length ? { changes } : {}) };
}

export class CursorAdapter implements AgentAdapter {
  readonly provider = "cursor" as const;
  readonly cwd: string;
  readonly rpc: JsonRpcClient;
  private readonly listeners = new Set<(event: AgentEvent) => void>();
  private sessionId: string | null = null;
  private readonly pendingPermissions = new Map<string, { rpcId: number | string; optionIds: Set<string> }>();
  private closed = false;
  agentInfo: unknown = null;

  private constructor(options: CursorOptions) {
    this.cwd = options.cwd;
    this.rpc = new JsonRpcClient(options.transport, { jsonrpc: true });
    this.clientName = options.clientName ?? "tedr";
    this.clientVersion = options.clientVersion ?? "0.0.0";
    this.rpc.onNotification((method, params) => {
      if (method === "session/update") this.onSessionUpdate(params ?? {});
      else this.emit({ type: "notification", method, params });
    });
    this.rpc.onRequest((id, method, params) => {
      if (method === "session/request_permission") {
        const p = params ?? {};
        if (p.sessionId != null && p.sessionId !== this.sessionId) {
          this.rpc.respond(id, { outcome: { outcome: "cancelled" } });
          return;
        }
        const options: any[] = Array.isArray(p.options) ? p.options : [];
        const choices = options
          .filter((option) => typeof option?.optionId === "string")
          .map((option) => ({
            id: String(option.optionId),
            label: String(option.name ?? option.optionId),
            kind: choiceKind(option.kind),
          }));
        if (!choices.length) choices.push({ id: "allow_once", label: "允许一次", kind: "allow" }, { id: "reject_once", label: "拒绝", kind: "deny" });
        this.pendingPermissions.set(String(id), { rpcId: id, optionIds: new Set(choices.map((choice) => choice.id)) });
        const toolCall = p.toolCall ?? {};
        this.emit({
          type: "ask",
          ask: {
            id: String(id),
            kind: "permission",
            title: String(toolCall.title ?? (toolCall.name ? `允许 ${toolCall.name}？` : "允许执行操作？")),
            ...callDetails(toolCall),
            choices,
          },
        });
        return;
      }
      this.emit({ type: "server-request", id, method, params: params ?? {} });
    });
    this.rpc.onClose((info) => {
      this.closed = true;
      this.emit({ type: "closed", info });
    });
  }
  retryMs = 1000;
  private readonly clientName: string;
  private readonly clientVersion: string;

  static async start(options: CursorOptions): Promise<CursorAdapter> {
    const adapter = new CursorAdapter(options);
    const init: any = await adapter.rpc.request(
      "initialize",
      {
        protocolVersion: 1,
        clientCapabilities: { fs: { readTextFile: false, writeTextFile: false }, terminal: false },
        clientInfo: { name: options.clientName ?? "tedr", version: options.clientVersion ?? "0.0.0" },
      },
      30_000,
    );
    adapter.agentInfo = init?.agentInfo ?? null;
    return adapter;
  }

  capabilities(): Capabilities {
    return { models: true, thinking: false, plans: false, goals: false, asks: false, approvals: true, images: true, interrupt: true };
  }

  onEvent(listener: (event: AgentEvent) => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  private emit(event: AgentEvent): void {
    for (const listener of this.listeners) listener(event);
  }

  private onSessionUpdate(params: any): void {
    if (params.sessionId != null && params.sessionId !== this.sessionId) return;
    const update = params?.update ?? {};
    const kind = update.sessionUpdate;
    if (kind === "agent_message_chunk" || kind === "agent_thought_chunk") {
      const content = update.content ?? {};
      const text = typeof content.text === "string" ? content.text : "";
      if (text) {
        this.emit({
          type: kind === "agent_message_chunk" ? "text-delta" : "thinking-delta",
          delta: text,
          sessionId: params.sessionId ?? this.sessionId,
        });
      }
      return;
    }
    if (kind === "tool_call" || kind === "tool_call_update") {
      this.emit({
        type: kind === "tool_call" ? "tool-started" : "tool-updated",
        callId: update.toolCallId ?? null,
        name: update.title ?? update.kind ?? "tool",
        status: update.status ?? null,
        raw: update,
      });
      return;
    }
    if (kind === "plan") {
      const steps = (Array.isArray(update.entries) ? update.entries : []).map((entry: any) => ({
        text: String(entry?.content ?? ""),
        status: entry?.status === "in_progress" ? "inProgress" : String(entry?.status ?? "pending"),
      }));
      this.emit({ type: "plan", steps });
      return;
    }
    this.emit({ type: "notification", method: "session/update", params });
  }

  async listSessions(limit = 50): Promise<SessionSummary[]> {
    const result: any = await this.rpc.request("session/list", {}, 30_000);
    const rows: any[] = Array.isArray(result?.sessions) ? result.sessions : [];
    return rows.slice(0, limit).map((row) => {
      const updated = typeof row.updatedAt === "string" ? Date.parse(row.updatedAt) || null : typeof row.updatedAt === "number" ? row.updatedAt : null;
      return {
        id: String(row.sessionId),
        title: typeof row.title === "string" ? row.title : null,
        cwd: typeof row.cwd === "string" ? row.cwd : null,
        updatedAt: updated,
        raw: row,
      };
    });
  }

  private models: Array<{id: string; name: string}> = [];
  async listModels() { return this.models; }
  async setModel(modelId: string) {
    if (!this.sessionId) throw new Error("no Cursor session is open");
    await this.rpc.request("session/set_model", { sessionId: this.sessionId, modelId }, 30_000);
  }

  async openSession(sessionId?: string, cwd?: string): Promise<{ sessionId: string }> {
    const open = (): Promise<any> => sessionId
      ? this.rpc.request("session/load", { sessionId, cwd: cwd ?? this.cwd, mcpServers: [] }, 60_000)
      : this.rpc.request("session/new", { cwd: cwd ?? this.cwd, mcpServers: [] }, 60_000);
    let result: any;
    for (let attempt = 1; ; attempt++) {
      try {
        result = await open();
        break;
      } catch (error) {
        // Cursor couldn't reach its server while starting: no session was opened, so asking again is safe.
        const why = String((error as { data?: { message?: unknown } })?.data?.message ?? "");
        if (!/Failed to initialize session services/i.test(why)) throw error;
        if (attempt >= 3) throw new Error(`连不上 Cursor，已自动重试 ${attempt - 1} 次：${why}`);
        await new Promise((done) => setTimeout(done, this.retryMs * attempt));
      }
    }
    const id = typeof result?.sessionId === "string" ? result.sessionId : sessionId ?? null;
    if (!id?.trim() || id === "current" || (sessionId && sessionId !== id)) throw new Error("Cursor 未确认会话身份");
    this.sessionId = id;
    this.models = (result?.models?.availableModels ?? []).map((m: any) => ({ id: m.modelId, name: m.name || m.modelId }));
    return { sessionId: id };
  }

  async send(text: string, attachments: AgentAttachment[] = []): Promise<{ accepted: true }> {
    if (!this.sessionId) throw new Error("no Cursor session is open");
    const prompt: Array<Record<string, unknown>> = [{ type: "text", text }];
    for (const attachment of attachments) {
      if (attachment.kind === "image" && attachment.data && attachment.mimeType) {
        prompt.push({ type: "image", data: attachment.data, mimeType: attachment.mimeType });
      }
    }
    // session/prompt's reply means the turn finished; completion is emitted on resolve.
    this.emit({ type: "turn-started", turnId: null });
    void this.rpc
      .request("session/prompt", { sessionId: this.sessionId, prompt }, 0)
      .then((data: any) => this.emit({ type: "turn-completed", data, outcome: data?.stopReason === "cancelled" ? "interrupted" : "completed" }))
      .catch((error) => this.emit({ type: "error", message: error instanceof Error ? error.message : String(error) }));
    return { accepted: true };
  }

  async interrupt(): Promise<void> {
    if (!this.sessionId || this.closed) return;
    this.rpc.notify("session/cancel", { sessionId: this.sessionId });
  }

  async answer(requestId: string, answer: AgentAnswer): Promise<void> {
    const pending = this.pendingPermissions.get(requestId);
    if (!pending) throw new Error("This permission request is no longer pending");
    this.pendingPermissions.delete(requestId);
    if (answer.cancelled === true || !answer.choice || !pending.optionIds.has(answer.choice)) {
      this.rpc.respond(pending.rpcId, { outcome: { outcome: "cancelled" } });
    } else {
      this.rpc.respond(pending.rpcId, { outcome: { outcome: "selected", optionId: answer.choice } });
    }
    this.emit({ type: "ask-resolved", id: requestId });
  }

  async close(): Promise<void> {
    if (this.closed) return;
    this.closed = true;
    await this.rpc.dispose();
  }
}
