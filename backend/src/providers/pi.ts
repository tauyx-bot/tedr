import { RpcError } from "./jsonrpc.ts";
import {readPiRpcModelOptions,type PiRpcRequester} from '../orca/pi/rpc-model-options.ts';
import {applyPiRpcSessionOption,PiRpcOptionObservations} from '../orca/pi/rpc-options.ts';
import type {
  AgentAdapter,
  AgentAnswer,
  AgentAttachment,
  AgentEvent,
  AgentModel,
  Capabilities,
  LineTransport,
  SessionSummary,
  TurnOutcome,
} from "./types.ts";

interface Pending {
  resolve: (data: unknown) => void;
  reject: (error: Error) => void;
  timer: NodeJS.Timeout | null;
  type: string;
}

export interface PiOptions {
  transport: LineTransport;
  cwd: string;
}

export class PiAdapter implements AgentAdapter {
  readonly provider = "pi" as const;
  readonly cwd: string;
  private readonly transport: LineTransport;
  private readonly listeners = new Set<(event: AgentEvent) => void>();
  private readonly pending = new Map<string, Pending>();
  private nextId = 1;
  private sessionFile: string | null = null;
  private readonly proof={current:new Map<string,string>(),writes:new Map()};
  private readonly selected=new Map<string,string>();
  private readonly observations=new PiRpcOptionObservations(this.proof,()=>!this.closed);
  private current:{model?:string;thinking?:string}={};
  private readonly optionsRpc:PiRpcRequester={request:(cmd,params,opts)=>this.request(cmd,params??{},opts?.timeoutMs??30_000)};
  settings(){return {...this.current};}
  private async readOptions(){
    const observe=this.observations.prepareState(current=>{
      this.current={model:current.model||undefined,thinking:current.effort};
    });
    const state:any=await this.request('get_state',{},15_000);
    observe(state);
    return state;
  }
  private closed = false;
  private aborting = false;
  private run = 0;
  /** How the last low-level run ended, until Pi says it won't go on by itself. */
  private ended: { outcome: TurnOutcome; error?: string } | null = null;
  /** Whether this Pi sends agent_settled (0.80.4 and later); unknown until the first run is over. */
  private settles: boolean | null = null;
  private settleTimer: NodeJS.Timeout | null = null;

  private constructor(options: PiOptions) {
    this.transport = options.transport;
    this.cwd = options.cwd;
    options.transport.onLine((line) => this.onLine(line));
    options.transport.onClose((info) => {
      this.closed = true;
      this.keepGoing();
      this.failAll(new RpcError("Pi closed"));
      this.emit({ type: "closed", info });
    });
  }

  static async start(options: PiOptions): Promise<PiAdapter> {
    // Only the state after switch_session/new_session identifies the requested conversation.
    return new PiAdapter(options);
  }

  capabilities(): Capabilities {
    return { models: true, thinking: true, plans: false, goals: false, asks: true, approvals: false, images: true, interrupt: true };
  }

  onEvent(listener: (event: AgentEvent) => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  private emit(event: AgentEvent): void {
    for (const listener of this.listeners) listener(event);
  }

  private onLine(line: string): void {
    let msg: any;
    try {
      msg = JSON.parse(line);
    } catch {
      return;
    }
    if (!msg || typeof msg !== "object") return;
    if (msg.id !== undefined && this.pending.has(String(msg.id))) {
      const id = String(msg.id);
      const pending = this.pending.get(id)!;
      if (msg.type === "response" && msg.command !== undefined) {
        this.pending.delete(id);
        if (pending.timer) clearTimeout(pending.timer);
        if (msg.success === false) pending.reject(new RpcError(String(msg.error ?? `${pending.type} failed`)));
        else pending.resolve(msg.data);
      }
      return;
    }
    this.onEventRecord(msg);
  }

  private onEventRecord(msg: any): void {
    if (msg.id !== undefined && msg.type !== "extension_ui_request") return;
    switch (msg.type) {
      case "agent_start":
        this.keepGoing();
        this.aborting = false;
        this.emit({ type: "turn-started", turnId: null });
        return;
      case "agent_end": {
        const ended = this.ending(msg);
        if (msg.willRetry === true && ended.outcome !== "interrupted") {
          this.emit({ type: "retrying", turnId: String(this.run), message: ended.error ?? "" });
          return;
        }
        this.ended = ended;
        if (this.settles === false) this.settled();
        else if (this.settles === null) {
          this.settleTimer = setTimeout(() => {
            this.settles = false;
            this.settled();
          }, 2_000);
        }
        return;
      }
      case "agent_settled":
        this.settles = true;
        if (msg.aborted === true && this.ended) this.ended = { outcome: "interrupted" };
        this.settled();
        return;
      case "auto_retry_start":
      case "compaction_start":
        this.keepGoing();
        return;
      case "message_update": {
        const update = msg.assistantMessageEvent ?? {};
        if (update.type === "text_delta") {
          this.emit({ type: "text-delta", delta: String(update.delta ?? update.content ?? "") });
        } else if (update.type === "thinking_delta") {
          this.emit({ type: "thinking-delta", delta: String(update.delta ?? update.content ?? "") });
        }
        return;
      }
      case "tool_execution_start":
        this.emit({ type: "tool-started", callId: msg.toolCallId ?? null, name: msg.toolName ?? "tool", args: msg.args });
        return;
      case "tool_execution_end":
        this.emit({
          type: "tool-ended",
          callId: msg.toolCallId ?? null,
          name: msg.toolName ?? "tool",
          isError: msg.isError === true,
          result: msg.result,
        });
        return;
      case "session_info_changed":
        this.emit({ type: "session-updated", name: msg.name ?? null });
        return;
      case "extension_error":
        // The run goes on without the extension.
        this.emit({ type: "notice", isError: true, message: `Pi 扩展出错：${String(msg.error ?? "")}` });
        return;
      case "extension_ui_request":
        this.emit({
          type: "ask",
          ask: {
            id: String(msg.id ?? ""),
            kind: String(msg.method ?? "confirm"),
            title: String(msg.title ?? "Pi 需要你的确认"),
            ...(typeof msg.message === "string" ? { message: msg.message } : {}),
            ...(Array.isArray(msg.options) ? { options: msg.options.map(String) } : {}),
            ...(typeof msg.placeholder === "string" ? { placeholder: msg.placeholder } : {}),
            ...(typeof msg.prefill === "string" ? { prefill: msg.prefill } : {}),
          },
        });
        return;
      default:
        this.emit({ type: "notification", method: msg.type ?? "unknown", params: msg });
    }
  }

  private keepGoing(): void {
    if (this.settleTimer) clearTimeout(this.settleTimer);
    this.settleTimer = null;
  }

  private settled(): void {
    this.keepGoing();
    const ended = this.ended;
    this.ended = null;
    if (ended) this.emit({ type: "turn-completed", ...ended });
  }

  /** agent_end lists the run's messages; the last assistant one says why it stopped. */
  private ending(msg: any): { outcome: TurnOutcome; error?: string } {
    const messages: any[] = Array.isArray(msg.messages) ? msg.messages : [];
    const last = messages.filter((message) => message?.role === "assistant").pop();
    const aborted = msg.aborted === true || last?.stopReason === "aborted" || this.aborting;
    this.aborting = false;
    if (aborted) return { outcome: "interrupted" };
    if (last?.stopReason === "error") return { outcome: "failed", error: String(last.errorMessage ?? "Pi 的模型请求失败") };
    return { outcome: "completed" };
  }

  private request(type: string, args: Record<string, unknown>, timeoutMs: number): Promise<unknown> {
    if (this.closed) return Promise.reject(new RpcError("Pi is closed"));
    const id = `p${this.nextId++}`;
    return new Promise((resolve, reject) => {
      let timer: NodeJS.Timeout | null = null;
      if (timeoutMs > 0) {
        timer = setTimeout(() => {
          this.pending.delete(id);
          reject(new RpcError(`${type} timed out after ${timeoutMs}ms`));
        }, timeoutMs);
      }
      this.pending.set(id, { resolve, reject: (error) => reject(error), timer, type });
      this.transport.writeLine({ id, type, ...args });
    });
  }

  async listSessions(_limit = 20): Promise<SessionSummary[]> {
    // Pi RPC has no session list; the history index reads Pi's native session files.
    return [];
  }

  async openSession(sessionId?: string, _cwd?: string): Promise<{ sessionId: string }> {
    const result: any = sessionId
      ? await this.request("switch_session", { sessionPath: sessionId }, 30_000)
      : await this.request("new_session", {}, 30_000);
    if (result?.cancelled) throw new Error("Pi cancelled the session change");
    const state = await this.readOptions();
    this.sessionFile =
      typeof state?.sessionFile === "string"
        ? state.sessionFile
        : typeof result?.sessionFile === "string"
          ? result.sessionFile
          : sessionId ?? this.sessionFile;
    return { sessionId: this.sessionFile ?? "current" };
  }

  async send(text: string, attachments: AgentAttachment[] = []): Promise<{ accepted: true }> {
    // Older versions answer only when the run is complete. Dispatch without
    // blocking; completion/failure is reported through the event stream.
    const images = attachments
      .filter((attachment) => attachment.kind === "image" && attachment.data && attachment.mimeType)
      .map((attachment) => ({ type: "image", data: attachment.data, mimeType: attachment.mimeType }));
    this.run++;
    void this.request("prompt", { message: text, ...(images.length ? { images } : {}) }, 0)
      .then((data) => this.emit({ type: "prompt-accepted", data }))
      .catch((error) => this.emit({ type: "error", message: error instanceof Error ? error.message : String(error) }));
    return { accepted: true };
  }

  async interrupt(): Promise<void> {
    this.aborting = true;
    await this.request("abort", {}, 15_000);
  }

  async answer(requestId: string, answer: AgentAnswer): Promise<void> {
    const response: Record<string, unknown> = { type: "extension_ui_response", id: requestId };
    if (answer.cancelled === true) response.cancelled = true;
    else if (typeof answer.confirmed === "boolean") response.confirmed = answer.confirmed;
    else response.value = answer.choice ?? answer.value ?? "";
    this.transport.writeLine(response);
    this.emit({ type: "ask-resolved", id: requestId });
  }

  async listModels(): Promise<AgentModel[]> {
    return (await readPiRpcModelOptions(this.optionsRpc)).map(row=>({
      id:row.id,name:row.label,provider:row.id.split('/')[0],reasoning:row.efforts.map(e=>e.value)
    }));
  }
  private async applyOption(key:'model'|'effort',value:string){
    await applyPiRpcSessionOption(this.optionsRpc,this.selected,key,value,{},this.proof);
    await this.readOptions();
    if((key==='model'?this.current.model:this.current.thinking)!==value)throw Error('Pi 未确认所选模型或思考程度');
  }
  async setModel(value:string){await this.applyOption('model',value);}
  async setThinking(value:string){await this.applyOption('effort',value);}

  private failAll(error: Error): void {
    for (const [id, pending] of this.pending) {
      this.pending.delete(id);
      if (pending.timer) clearTimeout(pending.timer);
      pending.reject(error);
    }
  }

  async close(): Promise<void> {
    if (this.closed) return;
    this.closed = true;
    this.keepGoing();
    this.failAll(new RpcError("Pi closed"));
    await this.transport.close();
  }
}
