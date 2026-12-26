import { randomUUID } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { JsonRpcClient } from "./jsonrpc.ts";
import { normalizeFileChanges } from "./changes.ts";
import type {
  AgentAdapter,
  AgentAnswer,
  AgentAttachment,
  AgentEvent,
  AgentFileChange,
  AgentModel,
  AgentSettings,
  Capabilities,
  LineTransport,
  SessionSummary,
} from "./types.ts";

export interface CodexOptions {
  transport: LineTransport;
  cwd: string;
  clientName?: string;
  clientVersion?: string;
}

/** A TurnError (or an older bare string) as one readable line. */
function errorText(error: any): string {
  if (typeof error === "string") return error;
  const message = typeof error?.message === "string" ? error.message : "";
  const details = typeof error?.additionalDetails === "string" ? error.additionalDetails : "";
  return [message, details].filter(Boolean).join("\n") || "Codex 报告了一个错误";
}

/** The requested sandbox additions, one line each. An entry we can't read is shown raw, never dropped. */
function permissionLines(profile: any): string[] {
  const lines: string[] = [];
  if (profile?.network?.enabled) lines.push("访问网络");
  const files = profile?.fileSystem;
  const show = (path: unknown): string => (typeof path === "string" ? path : typeof (path as any)?.path === "string" ? (path as any).path : JSON.stringify(path));
  if (Array.isArray(files?.entries) && files.entries.length) {
    const names: Record<string, string> = { read: "读取", write: "写入", none: "禁止访问", deny: "禁止访问" };
    for (const entry of files.entries) lines.push(`${names[String(entry?.access)] ?? String(entry?.access)} ${show(entry?.path)}`);
  } else {
    for (const path of Array.isArray(files?.read) ? files.read : []) lines.push(`读取 ${show(path)}`);
    for (const path of Array.isArray(files?.write) ? files.write : []) lines.push(`写入 ${show(path)}`);
  }
  return lines;
}

/** The permission mode a thread's policies amount to; undefined when they match none of ours. */
function permissionOf(thread: any): string | undefined {
  const sandbox = thread?.sandbox?.type;
  if (sandbox === "dangerFullAccess") return thread.approvalPolicy === "never" ? "full" : undefined;
  if (thread?.approvalPolicy !== "on-request") return undefined;
  if (sandbox === "readOnly") return thread.collaborationMode?.mode === "plan" ? "plan" : "read-only";
  return sandbox === "workspaceWrite" ? "auto" : undefined;
}

export class CodexAdapter implements AgentAdapter {
  readonly provider = "codex" as const;
  readonly rpc: JsonRpcClient;
  readonly cwd: string;
  private readonly listeners = new Set<(event: AgentEvent) => void>();
  private threadId: string | null = null;
  private activeTurnId: string | null = null;
  private current: AgentSettings = {};
  private readonly pendingAsks = new Map<string, { rpcId: number | string; method: string; params: any }>();
  version: string | null = null;
  private closed = false;

  private constructor(options: CodexOptions) {
    this.cwd = options.cwd;
    this.rpc = new JsonRpcClient(options.transport);
    this.rpc.onNotification((method, params) => this.onNotification(method, params ?? {}));
    this.rpc.onRequest((id, method, params) => this.onServerRequest(id, method, params ?? {}));
    this.rpc.onClose((info) => {
      this.closed = true;
      this.emit({ type: "closed", info });
    });
    this.clientName = options.clientName ?? "tedr";
    this.clientVersion = options.clientVersion ?? "0.0.0";
  }
  private readonly clientName: string;
  private readonly clientVersion: string;

  static async start(options: CodexOptions): Promise<CodexAdapter> {
    const adapter = new CodexAdapter(options);
    await adapter.initialize();
    return adapter;
  }

  private async initialize(): Promise<void> {
    const init: any = await this.rpc.request(
      "initialize",
      {
        clientInfo: { name: this.clientName, title: "tedr", version: this.clientVersion },
        capabilities: { experimentalApi: true },
      },
      30_000,
    );
    this.version = typeof init?.userAgent === "string" ? init.userAgent : null;
    this.rpc.notify("initialized");
  }

  settings(): AgentSettings {
    return { ...this.current };
  }

  capabilities(): Capabilities {
    return { models: true, thinking: true, plans: true, goals: true, asks: true, approvals: true, images: true, interrupt: true };
  }

  onEvent(listener: (event: AgentEvent) => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  private emit(event: AgentEvent): void {
    for (const listener of this.listeners) listener(event);
  }

  private onNotification(method: string, params: any): void {
    switch (method) {
      case "turn/started": {
        const id = params?.turn?.id ?? null;
        if (id) this.activeTurnId = String(id);
        this.emit({ type: "turn-started", turnId: id });
        return;
      }
      case "turn/completed":
        if (params?.turn?.id && String(params.turn.id) === this.activeTurnId) this.activeTurnId = null;
        this.emit({
          type: "turn-completed",
          turn: params?.turn ?? null,
          outcome: params?.turn?.status === "failed" || params?.turn?.status === "interrupted" ? params.turn.status : "completed",
          ...(params?.turn?.error ? { error: errorText(params.turn.error) } : {}),
        });
        return;
      case "item/agentMessage/delta":
        this.emit({ type: "text-delta", itemId: params?.itemId ?? null, delta: String(params?.delta ?? "") });
        return;
      case "item/plan/delta":
        this.emit({ type: "plan-delta", itemId: params?.itemId ?? null, delta: String(params?.delta ?? "") });
        return;
      case "item/reasoning/summaryTextDelta":
        this.emit({ type: "thinking-delta", itemId: params?.itemId ?? null, delta: String(params?.delta ?? "") });
        return;
      case "item/reasoning/summaryPartAdded":
        if (Number(params?.summaryIndex) > 0) this.emit({ type: "thinking-delta", itemId: params?.itemId ?? null, delta: "\n\n" });
        return;
      case "serverRequest/resolved": {
        // Answered elsewhere, or dropped with its turn: the card must not stay.
        const id = String(params?.requestId ?? "");
        if (this.pendingAsks.delete(id)) this.emit({ type: "ask-resolved", id });
        return;
      }
      case "item/started":
        this.rememberItem(params?.item);
        this.emit({ type: "item-started", item: params?.item ?? null });
        return;
      case "turn/plan/updated": {
        const steps = (Array.isArray(params?.plan) ? params.plan : []).map((step: any) => ({
          text: String(step?.step ?? ""),
          status: String(step?.status ?? "pending"),
        }));
        this.emit({
          type: "plan",
          ...(typeof params?.explanation === "string" ? { explanation: params.explanation } : {}),
          steps,
        });
        return;
      }
      case "item/completed":
        this.rememberItem(params?.item);
        this.emit({ type: "item-completed", item: params?.item ?? null });
        return;
      case "thread/tokenUsage/updated": {
        const usage = params?.tokenUsage ?? params?.usage ?? params ?? {};
        // `total` adds up every request of the thread; what fills the context is the last one.
        const used = Number(usage?.last?.totalTokens ?? usage?.totalTokens);
        const limit = Number(usage?.modelContextWindow ?? params?.modelContextWindow);
        if (Number.isFinite(used) && Number.isFinite(limit) && limit > 0) this.emit({ type: "usage", used, limit });
        return;
      }
      case "error":
        this.emit({
          type: params?.willRetry === true ? "retrying" : "error",
          message: errorText(params?.error ?? params?.message),
          turnId: params?.turnId ?? null,
          raw: params,
        });
        return;
      default:
        this.emit({ type: "notification", method, params });
    }
  }

  async listSessions(limit = 20): Promise<SessionSummary[]> {
    const result: any = await this.rpc.request("thread/list", { limit, sortKey: "updated_at" }, 30_000);
    const rows: any[] = Array.isArray(result?.data) ? result.data : [];
    return rows
      .filter((row) => typeof row?.id === "string")
      .map((row) => {
        const updated = typeof row.updatedAt === "number" ? (row.updatedAt < 1e12 ? row.updatedAt * 1000 : row.updatedAt) : null;
        return {
          id: row.id,
          title: typeof row.name === "string" ? row.name : typeof row.preview === "string" ? row.preview.slice(0, 120) : null,
          cwd: typeof row.cwd === "string" ? row.cwd : null,
          updatedAt: updated,
          raw: row,
        };
      });
  }

  async openSession(sessionId?: string, cwd?: string): Promise<{ sessionId: string }> {
    let result: any;
    if (sessionId) {
      result = await this.rpc.request(
        "thread/resume",
        { threadId: sessionId, ...(cwd ? { cwd } : {}) },
        60_000,
      );
    } else {
      result = await this.rpc.request("thread/start", { cwd: cwd ?? this.cwd }, 60_000);
    }
    const id = result?.thread?.id;
    if (typeof id !== "string") throw new Error("Codex did not return a thread id");
    this.threadId = id;
    const permission = permissionOf(result);
    this.current = {
      ...(typeof result.model === "string" && result.model ? { model: result.model } : {}),
      ...(typeof result.reasoningEffort === "string" && result.reasoningEffort ? { thinking: result.reasoningEffort } : {}),
      ...(permission ? { permission } : {}),
    };
    return { sessionId: id };
  }

  async send(text: string, attachments: AgentAttachment[] = []): Promise<{ accepted: true; turnId?: string | null }> {
    if (!this.threadId) throw new Error("no Codex thread is open");
    const input: Array<Record<string, unknown>> = [{ type: "text", text }];
    for (const attachment of attachments) {
      if (attachment.kind !== "image") continue;
      let path = attachment.path;
      if (!path && attachment.data) {
        const dir = join(tmpdir(), "tedr-images");
        mkdirSync(dir, { recursive: true });
        const ext = attachment.mimeType === "image/jpeg" ? "jpg" : attachment.mimeType === "image/webp" ? "webp" : "png";
        path = join(dir, `${randomUUID()}.${ext}`);
        writeFileSync(path, Buffer.from(attachment.data, "base64"));
      }
      if (path) input.push({ type: "localImage", path });
    }
    const result: any = await this.rpc.request(
      "turn/start",
      {
        threadId: this.threadId,
        input,
        clientUserMessageId: randomUUID(),
      },
      60_000,
    );
    const turnId = typeof result?.turn?.id === "string" ? result.turn.id : null;
    if (turnId) this.activeTurnId = turnId;
    return { accepted: true, turnId };
  }

  async interrupt(): Promise<void> {
    if (!this.threadId) return;
    await this.rpc.request(
      "turn/interrupt",
      { threadId: this.threadId, ...(this.activeTurnId ? { turnId: this.activeTurnId } : {}) },
      15_000,
    );
  }

  private fileChanges = new Map<string, AgentFileChange[]>();

  private rememberItem(item: any): void {
    if (!item || item.type !== "fileChange") return;
    if (typeof item.id !== "string" || !item.id) return;
    const changes = normalizeFileChanges(item.changes);
    if (!changes.length) return;
    this.fileChanges.set(item.id, changes);
    if (this.fileChanges.size > 20) this.fileChanges.delete(this.fileChanges.keys().next().value as string);
  }

  /** Exactly the changes of the item being approved, or nothing: another item's diff would mislead the user. */
  private changesFor(params: any): AgentFileChange[] | undefined {
    const direct = normalizeFileChanges(params?.changes);
    return direct.length ? direct : this.fileChanges.get(String(params?.itemId ?? params?.callId ?? ""));
  }

  private onServerRequest(id: number | string, method: string, params: any): void {
    const askId = String(id);
    if (method === "item/commandExecution/requestApproval" || method === "item/fileChange/requestApproval") {
      // Some decisions are objects (e.g. with a rule to add); those aren't offered here.
      const offered: string[] = Array.isArray(params.availableDecisions)
        ? params.availableDecisions.filter((item: unknown): item is string => typeof item === "string")
        : [];
      const decisions = offered.length ? offered : ["accept", "acceptForSession", "decline", "cancel"];
      const labels: Record<string, string> = {
        accept: "允许一次",
        acceptForSession: "本会话始终允许",
        decline: "拒绝",
        cancel: "拒绝并停止",
      };
      this.pendingAsks.set(askId, { rpcId: id, method, params });
      const command =
        typeof params.command === "string"
          ? params.command
          : Array.isArray(params.command)
            ? params.command.map(String).join(" ")
            : Array.isArray(params.commandActions)
              ? params.commandActions.map((a: any) => String(a?.command ?? "")).filter(Boolean).join(" && ")
              : undefined;
      const changes = method === "item/fileChange/requestApproval" ? this.changesFor(params) : undefined;
      this.emit({
        type: "ask",
        ask: {
          id: askId,
          kind: "permission",
          title: method === "item/fileChange/requestApproval" ? "应用这次文件修改？" : "运行这条命令？",
          ...(typeof params.reason === "string" && params.reason ? { message: params.reason } : {}),
          ...(command ? { command } : {}),
          ...(typeof params.cwd === "string" && params.cwd ? { cwd: params.cwd } : {}),
          ...(changes && changes.length ? { changes } : {}),
          ...(typeof params.grantRoot === "string" && params.grantRoot ? { permissions: [`本会话内写入 ${params.grantRoot}`] } : {}),
          choices: decisions.map((decision) => ({
            id: decision,
            label: labels[decision] ?? decision,
            kind: decision === "accept" ? "allow" : decision === "acceptForSession" ? "allow_always" : "deny",
          })),
        },
      });
      return;
    }
    if (method === "item/permissions/requestApproval") {
      this.pendingAsks.set(askId, { rpcId: id, method, params });
      this.emit({
        type: "ask",
        ask: {
          id: askId,
          kind: "permission",
          title: "授予额外权限？",
          ...(typeof params.reason === "string" && params.reason ? { message: params.reason } : {}),
          ...(typeof params.cwd === "string" && params.cwd ? { cwd: params.cwd } : {}),
          permissions: permissionLines(params.permissions),
          choices: [
            { id: "turn", label: "本轮允许", kind: "allow" },
            { id: "session", label: "本会话允许", kind: "allow_always" },
            { id: "deny", label: "拒绝", kind: "deny" },
          ],
        },
      });
      return;
    }
    if (method === "item/tool/requestUserInput" || method === "tool/requestUserInput") {
      const questions = (Array.isArray(params.questions) ? params.questions : []).map((question: any, index: number) => ({
        id: typeof question?.id === "string" ? question.id : `q${index}`,
        ...(typeof question?.header === "string" ? { header: question.header } : {}),
        question: typeof question?.question === "string" ? question.question : "",
        options: (Array.isArray(question?.options) ? question.options : []).map((option: any) => ({
          label: String(option?.label ?? ""),
          ...(typeof option?.description === "string" ? { description: option.description } : {}),
        })),
        multiSelect: question?.multiSelect === true,
        allowOther: question?.isOther === true || !Array.isArray(question?.options) || !question.options.length,
      }));
      this.pendingAsks.set(askId, { rpcId: id, method, params });
      this.emit({
        type: "ask",
        ask: {
          id: askId,
          kind: "questions",
          title: questions.length === 1 ? questions[0]?.header || "Agent 想确认一下" : "Agent 有几个问题",
          questions,
        },
      });
      return;
    }
    this.rpc.respondError(id, -32601, `${method} is not supported by this client`);
    this.emit({ type: "notice", message: `Codex 发来了暂不支持的请求：${method}` });
  }

  async answer(requestId: string, answer: AgentAnswer): Promise<void> {
    const pending = this.pendingAsks.get(requestId);
    if (!pending) throw new Error("This request is no longer pending");
    this.pendingAsks.delete(requestId);
    const cancelled = answer.cancelled === true;
    if (pending.method === "item/commandExecution/requestApproval" || pending.method === "item/fileChange/requestApproval") {
      const decision = cancelled ? "cancel" : answer.choice ?? "decline";
      this.rpc.respond(pending.rpcId, { decision });
    } else if (pending.method === "item/permissions/requestApproval") {
      if (cancelled || !answer.choice || answer.choice === "deny") {
        this.rpc.respond(pending.rpcId, { permissions: {}, scope: "turn" });
      } else {
        this.rpc.respond(pending.rpcId, {
          permissions: pending.params.permissions ?? {},
          scope: answer.choice === "session" ? "session" : "turn",
        });
      }
    } else {
      const answers: Record<string, { answers: string[] }> = {};
      for (const [key, value] of Object.entries(answer.answers ?? {})) {
        answers[key] = { answers: Array.isArray(value) ? value : [value] };
      }
      this.rpc.respond(pending.rpcId, { answers });
    }
    this.emit({ type: "ask-resolved", id: requestId });
  }

  async listModels(): Promise<AgentModel[]> {
    const result: any = await this.rpc.request("model/list", { includeHidden: true }, 30_000);
    const rows: any[] = Array.isArray(result?.data) ? result.data : [];
    return rows.map((row) => ({
      id: String(row.id ?? row.model ?? ""),
      name: String(row.displayName ?? row.name ?? row.id ?? ""),
      provider: typeof row.provider === "string" ? row.provider : null,
      reasoning: Array.isArray(row.supportedReasoningEfforts)
        ? row.supportedReasoningEfforts.map((item: any) => String(item.reasoningEffort ?? item))
        : [],
      defaultReasoning: typeof row.defaultReasoningEffort === "string" ? row.defaultReasoningEffort : null,
    })).filter((model) => model.id);
  }

  private async updateThreadSettings(patch: Record<string, unknown>): Promise<void> {
    if (!this.threadId) throw new Error("no Codex thread is open");
    await this.rpc.request("thread/settings/update", { threadId: this.threadId, ...patch }, 30_000);
  }

  async setModel(modelId: string): Promise<void> {
    await this.updateThreadSettings({ model: modelId });
    this.current.model = modelId;
  }

  async setThinking(level: string): Promise<void> {
    await this.updateThreadSettings({ effort: level });
    this.current.thinking = level;
  }

  async setPermissionMode(mode: string): Promise<void> {
    const sandbox =
      mode === "read-only" || mode === "plan"
        ? { type: "readOnly", networkAccess: false }
        : mode === "full"
          ? { type: "dangerFullAccess" }
          : { type: "workspaceWrite", writableRoots: [], networkAccess: false, excludeTmpdirEnvVar: false, excludeSlashTmp: false };
    const patch: Record<string, unknown> = {
      approvalPolicy: mode === "full" ? "never" : mode === "untrusted" ? "untrusted" : "on-request",
      sandboxPolicy: sandbox,
    };
    // A collaboration mode carries its own model and effort: repeat the thread's, or it would lose them.
    if (this.current.model) {
      patch.collaborationMode = {
        mode: mode === "plan" ? "plan" : "default",
        settings: { model: this.current.model, reasoning_effort: this.current.thinking ?? null, developer_instructions: null },
      };
    } else if (mode === "plan") throw new Error("Codex 没有报告当前模型，无法进入计划模式");
    await this.updateThreadSettings(patch);
    this.current.permission = mode;
  }

  async goal(action: string, objective: string): Promise<unknown> {
    if (!this.threadId) throw new Error("no Codex thread is open");
    if (action === "get") return this.rpc.request("thread/goal/get", { threadId: this.threadId }, 15_000);
    if (action === "clear") return this.rpc.request("thread/goal/clear", { threadId: this.threadId, origin: "user" }, 15_000);
    if (action === "create") {
      if (!objective.trim()) throw new Error("目标不能为空");
      return this.rpc.request(
        "thread/goal/set",
        { threadId: this.threadId, origin: "user", objective, status: "active" },
        15_000,
      );
    }
    if (action === "active" || action === "paused") {
      return this.rpc.request("thread/goal/set", { threadId: this.threadId, origin: "user", status: action }, 15_000);
    }
    throw new Error(`Unknown goal action: ${action}`);
  }

  async close(): Promise<void> {
    if (this.closed) return;
    this.closed = true;
    await this.rpc.dispose();
  }
}
