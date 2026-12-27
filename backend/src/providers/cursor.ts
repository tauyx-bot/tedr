import { JsonRpcClient } from "./jsonrpc.ts";
import {CURSOR_ACP_DIALECT as dialect} from '../orca/acp/cursor-dialect.ts';
import {readCursorModelCatalog} from '../orca/acp/cursor-model-catalog.ts';
import {SessionConfigOptionSchema} from '../orca/acp/acp-protocol.generated.ts';
import {acpSelectChoices,acpSelectByCategory,acpEffortOption,acpListedModels} from '../orca/acp/acp-select-choices.ts';
import type {AgentModel, AgentSettings} from './types.ts';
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
  private readonly questions=new Map<string,{id:number|string;reply:(answer:AgentAnswer)=>unknown}>();
  private config:ReturnType<typeof SessionConfigOptionSchema.parse>[]=[];
  private current:AgentSettings={};
  private failure?:string;
  private resumeMethod='session/load';
  settings(){return {...this.current};}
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
      if(params?.sessionId!=null&&params.sessionId!==this.sessionId){this.rpc.respond(id,{outcome:{outcome:'cancelled'}});return;}
      try {
        const settled=dialect.settleRequest?.(method,params);
        if(settled?.plan){
          this.questions.set(String(id),{id,reply:a=>a.choice==='accept'?settled.reply:{outcome:{outcome:'cancelled'}}});
          this.emit({type:'ask',ask:{id:String(id),kind:'permission',title:'确认计划',message:settled.plan,choices:[{id:'accept',label:'接受计划',kind:'allow'},{id:'deny',label:'拒绝',kind:'deny'}]}});
          return;
        }
        if(settled){this.rpc.respond(id,settled.reply);return;}
        const request=dialect.request?.(method,params);
        if(request?.body.kind==='question'){
          const questions=request.body.questions??[{...request.body,id:'q1'}];
          this.questions.set(String(id),{id,reply:answer=>request.reply(answer.cancelled?null:{kind:'answers',answers:questions.map(q=>({
            questionId:q.id,optionIds:[answer.answers?.[q.id]??[]].flat().map(label=>q.options.find(o=>o.label===label)?.id??label)
          }))})});
          this.emit({type:'ask',ask:{id:String(id),kind:'questions',questions}});return;
        }
      }catch{this.rpc.respond(id,{outcome:{outcome:'cancelled'}});return;}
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
        if (!choices.length){this.rpc.respond(id,{outcome:{outcome:'cancelled'}});return;}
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
        clientCapabilities: { ...dialect.clientCapabilities,fs: { readTextFile: false, writeTextFile: false }, terminal: false },
        clientInfo: { name: options.clientName ?? "tedr", version: options.clientVersion ?? "0.0.0" },
      },
      30_000,
    );
    adapter.agentInfo = init?.agentInfo ?? null;
    if(!init?.agentCapabilities?.loadSession&&init?.agentCapabilities?.sessionCapabilities?.resume)adapter.resumeMethod='session/resume';
    return adapter;
  }

  capabilities(): Capabilities {
    return { models: true, thinking: !!acpEffortOption(this.config), plans: false, goals: false, asks: true, approvals: true, images: true, interrupt: true };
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
    if(kind==='config_option_update'){
      this.readConfig(update);this.emit({type:'settings',settings:this.settings(),models:this.models});return;
    }
    const notice=dialect.notification?.('session/update',params);
    if(notice?.failure){this.failure=notice.failure.failureDetail;return;}
    if (kind === "agent_message_chunk" || kind === "agent_thought_chunk") {
      const content = update.content ?? {};
      const text = typeof content.text === "string" ? content.text : "";
      if (text) {
        if(kind==='agent_message_chunk')this.failure=undefined;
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
        raw: dialect.normalizeToolUpdate?.(update)??update,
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

  private models: AgentModel[] = [];
  private readConfig(result:any){
    if(Array.isArray(result?.configOptions))this.config=result.configOptions.flatMap((raw:unknown)=>SessionConfigOptionSchema.safeParse(raw).data??[]);
    const model=acpSelectByCategory(this.config,'model'),effort=acpEffortOption(this.config);
    const id=model?.currentValue??result?.models?.currentModelId??this.current.model;
    this.current={model:id,thinking:effort?.currentValue};
    const listed=acpListedModels(model,result?.models?.availableModels?result.models:null);
    if(listed.length)this.models=listed.map(m=>({id:m.id,name:m.label||m.id}));
    const selected=this.models.find(m=>m.id===id);
    if(selected&&effort)selected.reasoning=acpSelectChoices(effort).map(c=>c.value);
  }
  async listModels(){
    if(this.models.length&&!this.config.length)return this.models;
    try{
      const rows=await readCursorModelCatalog({requestSessionFreeExtension:(method,params)=>this.rpc.request(method,params,8000)});
      return rows.map(row=>({id:row.id,name:row.label,reasoning:row.efforts.map(e=>e.value),defaultReasoning:row.defaultEffort}));
    }catch(error){if(this.models.length)return this.models;throw error;}
  }
  private async select(configId:string,value:string){
    if(!this.sessionId)throw Error('Cursor 未连接');
    const result:any=await this.rpc.request('session/set_config_option',{sessionId:this.sessionId,configId,value},30_000);
    this.readConfig(result);
    if(!this.config.some(opt=>opt.id===configId&&opt.currentValue===value))throw Error('Cursor 未确认配置');
  }
  async setThinking(value:string){
    const effort=acpEffortOption(this.config);
    if(!effort||!acpSelectChoices(effort).some(c=>c.value===value))throw Error('此模型不支持所选思考程度');
    await this.select(effort.id,value);
  }
  async setModel(modelId: string) {
    if (!this.sessionId) throw new Error("no Cursor session is open");
    const option=acpSelectByCategory(this.config,'model');
    if(option)return this.select(option.id,modelId);
    await this.rpc.request("session/set_model", { sessionId: this.sessionId, modelId }, 30_000);
    this.current={model:modelId};
  }

  async openSession(sessionId?: string, cwd?: string): Promise<{ sessionId: string }> {
    const open = (): Promise<any> => sessionId
      ? this.rpc.request(this.resumeMethod, { sessionId, cwd: cwd ?? this.cwd, mcpServers: [] }, 60_000)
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
    this.models=[];this.current={};this.config=[];this.readConfig(result);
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
    this.failure=undefined;
    this.emit({ type: "turn-started", turnId: null });
    void this.rpc
      .request("session/prompt", { sessionId: this.sessionId, prompt }, 0)
      .then((data: any) => this.emit(this.failure?{type:'error',message:this.failure}:{ type: "turn-completed", data, outcome: data?.stopReason === "cancelled" ? "interrupted" : "completed" }))
      .catch((error) => this.emit({ type: "error", message: error instanceof Error ? error.message : String(error) }));
    return { accepted: true };
  }

  async interrupt(): Promise<void> {
    if (!this.sessionId || this.closed) return;
    this.rpc.notify("session/cancel", { sessionId: this.sessionId });
  }

  async answer(requestId: string, answer: AgentAnswer): Promise<void> {
    const question=this.questions.get(requestId);
    if(question){this.rpc.respond(question.id,question.reply(answer));this.questions.delete(requestId);this.emit({type:'ask-resolved',id:requestId});return;}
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
