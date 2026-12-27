import { randomUUID } from "node:crypto";
import {dedupeInFlightRun} from '../orca/lifecycle/in-flight-run-dedupe.ts';
import {waitForPromiseWithSignal} from '../orca/session-options/abort-signal-reason.ts';
import {readSessionModel} from '../history/preview.ts';
import { publicProjectKey } from './workspace.ts';
import { CursorCli } from "../providers/cursor-cli.ts";
import { existsSync, readFileSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { basename, extname } from "node:path";
import { CoreConnection } from "../core-client/index.ts";
import {
  CodexAdapter,
  CursorAdapter,
  PiAdapter,
  launchAgent,
  normalizeFileChanges,
  type AgentAdapter,
  type AgentAnswer,
  type AgentAttachment,
  type AgentEvent,
  type AgentModel,
  type ProviderId,
} from "../providers/index.ts";
import type { SessionSettings } from "../protocol/index.ts";
import type { HistoryStore, StoredSession } from "../storage/index.ts";
import type { SessionStateStore } from "./session-state.ts";

type SessionStatus = "connecting" | "connected" | "working" | "error";
export type MessageAttachment = { path?: string; data?: string; mimeType?: string; name?: string; imageRef?: string | null };

interface Target {
  key: string;
  machine: string;
  provider: ProviderId;
  id: string;
}

interface LiveSession extends Target {
  adapter: AgentAdapter;
  status: SessionStatus;
  activeAssistantId: string | null;
  turnId?: string;
  started?: number;
  activeThinkingId: string | null;
  seenItems: Set<string>;
  asks: Set<string>;
  answering: Set<string>;
  toolsStarted: Map<string, number>;
  fullOutputs: Map<string, string>;
  /** When a message was handed to the agent and its turn hasn't started yet; 0 otherwise. */
  dispatchedAt: number;
  /** The agent process is gone: nothing may mark this session usable again. */
  closed: boolean;
}

interface QueueEntry {
  id: string;
  text: string;
  attachments: MessageAttachment[];
}

/** Queues outlive the agent process: a crash or an idle release must not drop what the user typed. */
interface SessionQueue extends Target {
  entries: QueueEntry[];
}

export interface OpenAgentRequest {
  signal?:AbortSignal;
  machine: string;
  provider: ProviderId;
  cwd: string;
  /** Absent: start a new native session. */
  session?: StoredSession;
}

/** Starts an agent process and opens (or creates) one native session in it. */
export type OpenAgent = (request: OpenAgentRequest) => Promise<{ adapter: AgentAdapter; id: string }>;

export interface SessionManagerOptions {
  route?: (id:string)=>string;
  env?: NodeJS.ProcessEnv;
  openAgent?: OpenAgent;
  resumeTimeoutMs?:number;
  onModels?: (machine: string, provider: ProviderId, models: AgentModel[],complete?:boolean) => void;
  refreshModels?: (machine:string,provider:ProviderId,load:()=>Promise<AgentModel[]>)=>void;
}

/** The timeline shows at most 12,000 characters of a tool's text; megabytes of output would only stall it. */
const MAX_TOOL_TEXT = 16_000;
/** Full outputs kept for "load full output", per session; the oldest go first. */
const MAX_FULL_OUTPUTS = 8_000_000;
/** An agent that never reports a turn for a message stops counting as busy after this long. */
const DISPATCH_MS = 15_000;
const clipText = (value: string): string => (value.length > MAX_TOOL_TEXT ? value.slice(0, MAX_TOOL_TEXT) + "…" : value);
const messageOf = (error: unknown): string => (error instanceof Error ? error.message : String(error));

export function sessionKey(machine: string, provider: ProviderId, id: string): string {
  return `${machine}:${provider}:${id}`;
}

export class SessionManager {
  private readonly sessions = new Map<string, LiveSession>();
  private corePromise: Promise<CoreConnection> | null = null;
  private readonly store: HistoryStore;
  private readonly home: string | undefined;
  private readonly broadcast: (message: unknown) => void;
  private closing = false;
  private readonly connecting = new Map<string, Promise<{ key: string; status: SessionStatus }>>();
  private readonly queues = new Map<string, SessionQueue>();
  private readonly dispatching = new Set<string>();
  /** Display only. Native sessions own their configuration. */
  private readonly remembered = new Map<string,SessionSettings>();
  private readonly openAgent: OpenAgent;

  private readonly sentClients = new Map<string, number>();
  private readonly releaseTimers = new Map<string, NodeJS.Timeout>();
  private readonly releaseMs = Number(process.env.TEDR_AGENT_IDLE_MS ?? 15 * 60_000) || 15 * 60_000;

  private readonly state: SessionStateStore;
  private readonly options: SessionManagerOptions;
  constructor(
    store: HistoryStore,
    home: string | undefined,
    broadcast: (message: unknown) => void,
    state: SessionStateStore,
    options: SessionManagerOptions = {},
  ) {
    this.state = state; this.options = options;
    this.store = store;
    this.home = home;
    this.openAgent = options.openAgent ?? ((request) => this.startAgent(request));
    // Every event goes through the state store first, so snapshots and patches
    // describe exactly what the clients were told.
    this.broadcast = (message: unknown) => {
      this.state.apply(message as Record<string, unknown>);
      broadcast(message);
    };
  }

  private async core(): Promise<CoreConnection> {
    if (this.corePromise) {
      const existing = await this.corePromise.catch(() => null);
      if (existing && !existing.isClosed) return existing;
      this.corePromise = null;
    }
    this.corePromise = CoreConnection.open({env:this.options.env});
    return this.corePromise;
  }

  coreConnection(): Promise<CoreConnection> {
    return this.core();
  }

  list(): Array<{ key: string; machine: string; provider: ProviderId; id: string; status: SessionStatus }> {
    return [...this.sessions.values()].map((session) => ({
      key: session.key,
      machine: session.machine,
      provider: session.provider,
      id: session.id,
      status: session.status,
    }));
  }

  private find(machine: string, provider: ProviderId, id: string): StoredSession | undefined {
    return this.store.getSession(machine, id, provider);
  }

  savedSettings(key:string):SessionSettings {
    if(!this.remembered.has(key))this.remembered.set(key,this.store.getPreference<SessionSettings>(`session-options:${key}`)??{});
    return this.remembered.get(key)!;
  }

  supportsThinking(key:string){
    return this.sessions.get(key)?.adapter.capabilities?.().thinking??true;
  }

  private cancelRelease(key: string): void {
    const timer = this.releaseTimers.get(key);
    if (timer) {
      clearTimeout(timer);
      this.releaseTimers.delete(key);
    }
  }

  private armRelease(key: string, ms: number): void {
    this.cancelRelease(key);
    if (!(ms > 0)) return;
    const timer = setTimeout(() => {
      this.releaseTimers.delete(key);
      void this.releaseIdle(key);
    }, ms);
    timer.unref?.();
    this.releaseTimers.set(key, timer);
  }

  private queued(key: string): number {
    return this.queues.get(key)?.entries.length ?? 0;
  }

  /** An idle agent process is let go; history stays, the next send connects again. */
  private async releaseIdle(key: string): Promise<void> {
    const live = this.sessions.get(key);
    if (!live) return;
    if (live.status !== "connected" || this.busy(live) || live.asks.size > 0 || this.queued(key) > 0) return;
    this.sessions.delete(key);
    this.stateChanged(key);
    await live.adapter.close().catch(() => {});
    if(this.closing||this.sessions.has(key)||this.connecting.has(key))return;
    // A failed turn's error stays on screen; only a healthy session goes back to idle.
    if (this.state.snapshot(key).phase !== "error") this.broadcast({ t: "event", event: "session.status", key, status: "idle" });
  }

  /** Wakes the state store's patch delivery for a change made outside the event switch. */
  private stateChanged(key: string): void {
    this.broadcast({ t: "event", event: "session.state", key });
  }

  private setStatus(live: LiveSession, status: SessionStatus, error?: string): void {
    live.status = status;
    this.broadcast({
      t: "event",
      event: "session.status",
      key: live.key,
      machine: live.machine,
      provider: live.provider,
      id: live.id,
      status,
      ...(error ? { error } : {}),
    });
    if (status === "connected") this.armRelease(live.key, this.releaseMs);
    else this.cancelRelease(live.key);
  }

  /** The turn failed but the agent is still there: show the error, keep the process for the next message. */
  private turnFailed(live: LiveSession, message: string): void {
    if (live.closed) return;
    live.dispatchedAt = 0;
    this.settle(live);
    // Where the answer would have been, not only as a word in the header. One per turn, however often it is reported.
    this.notice(live, `err-${live.turnId ?? randomUUID()}`, message, true);
    // Report the failed turn without invalidating an otherwise live connection.
    live.status="connected";
    this.broadcast({t:'event',event:'session.status',key:live.key,status:'error',error:message});
    this.armRelease(live.key, this.releaseMs);
  }

  /** Nothing of an ended turn may stay open: its tools stop spinning and its asks can't be answered. */
  private settle(live: LiveSession): void {
    for (const [id, started] of live.toolsStarted) {
      this.broadcast({ t: "event", event: "session.item", key: live.key, item: { id, status: "cancelled", durationMs: Date.now() - started } });
    }
    live.toolsStarted.clear();
    this.settleAsks(live);
  }

  private settleAsks(live: LiveSession): void {
    for (const requestId of live.asks) this.broadcast({ t: "event", event: "session.ask-resolved", key: live.key, requestId });
    live.asks.clear();
  }

  /** A turn is running, or a message was just handed over and its turn is about to start. */
  private busy(live: LiveSession): boolean {
    return live.status === "working" || (live.dispatchedAt > 0 && Date.now() - live.dispatchedAt < DISPATCH_MS);
  }

  /** Callers that overlap (sending while the model menu loads) share one agent launch. */
  owns(key:string):boolean {
    const live=this.sessions.get(key);
    return !!live && !live.closed && live.status!=='error';
  }

  touch(key:string):void {
    const live=this.sessions.get(key);
    if(live?.status==='connected'&&!live.closed)this.armRelease(key,this.releaseMs);
  }

  connect(machine: string, provider: ProviderId, id: string): Promise<{ key: string; status: SessionStatus }> {
    const key = sessionKey(machine, provider, id);
    return dedupeInFlightRun(this.connecting,key,()=>this.launch(key,machine,provider,id));
  }

  /** A catalog probe initializes the protocol but never opens a conversation. */
  async probeModels(machine:string,provider:ProviderId,cwd:string):Promise<AgentModel[]>{
    const live=[...this.sessions.values()].find(s=>s.machine===machine&&s.provider===provider&&this.owns(s.key)&&s.adapter.listModels);
    if(live)return live.adapter.listModels!();
    if(this.options.openAgent||this.closing)throw Error('No inventory probe');
    const conn=await this.core();
    const {transport}=await launchAgent(conn,{provider,machine:machine==='local'?null:this.options.route?.(machine)??machine,cwd});
    try{
      const opts={transport,cwd};
      const adapter=provider==='cursor'?await CursorAdapter.start(opts):provider==='pi'?await PiAdapter.start(opts):await CodexAdapter.start(opts);
      return await adapter.listModels();
    }finally{await transport.close().catch(()=>{});}
  }

  /** The default OpenAgent: through herdr-core, with the provider's official protocol. */
  private async startAgent({ machine, provider, cwd, session,signal }: OpenAgentRequest): Promise<{ adapter: AgentAdapter; id: string }> {
    const conn = await this.core();
    signal?.throwIfAborted();
    if (provider === "cursor" && machine === "local" && session?.path && /[\\/]\.cursor[\\/]chats[\\/]/i.test(session.path)) {
      return { adapter: new CursorCli(conn, cwd, session.id), id: session.id };
    }
    const launched = await launchAgent(conn, {
      provider,
      machine: machine === "local" ? null : (this.options.route?.(machine) ?? machine),
      cwd,
      name: `cip-${provider}-${randomUUID().slice(0, 8)}`,
    });
    let cleanup:Promise<void>|undefined;
    const discard=()=>{cleanup??=launched.transport.close().catch(()=>{});};
    signal?.addEventListener('abort',discard,{once:true});
    try {
      signal?.throwIfAborted();
      const options = { transport: launched.transport, cwd };
      const adapter: AgentAdapter =
        provider === "codex" ? await CodexAdapter.start(options) : provider === "pi" ? await PiAdapter.start(options) : await CursorAdapter.start(options);
      signal?.throwIfAborted();
      // Pi opens a session by its file. Cursor's ACP load rejects a cwd that doesn't exist, so it gets the launch directory.
      const native = session ? (provider === "pi" ? session.path ?? session.id : session.id) : undefined;
      const opened = await adapter.openSession(native, provider === "pi" && session?.cwd ? session.cwd : cwd);
      if (!opened.sessionId || opened.sessionId==='current' || (session && opened.sessionId!==(session.path && provider==='pi'?session.path:session.id))) {
        throw Error('Agent 未确认会话身份');
      }
      return { adapter, id: session?.id ?? opened.sessionId };
    } catch (error) {
      discard();
      throw error;
    } finally {
      signal?.removeEventListener('abort',discard);
    }
  }

  private launchDirectory(machine: string, cwd: string): string {
    if (machine !== "local") return cwd;
    try {
      return existsSync(cwd) && statSync(cwd).isDirectory() ? cwd : process.cwd();
    } catch {
      return process.cwd();
    }
  }

  private attach(target: Target, adapter: AgentAdapter): LiveSession {
    const live: LiveSession = {
      ...target,
      adapter,
      status: "connected",
      activeAssistantId: null,
      activeThinkingId: null,
      seenItems: new Set(),
      asks: new Set(),
      answering: new Set(),
      toolsStarted: new Map(),
      fullOutputs: new Map(),
      dispatchedAt: 0,
      closed: false,
    };
    this.sessions.set(target.key, live);
    adapter.onEvent((event) => {
      // An agent that was replaced or released has nothing more to say about this session.
      if (this.sessions.get(live.key) === live) this.onEvent(live, event);
    });
    const settings = adapter.settings?.()??{};
    if (Object.keys(settings).length) this.setSettings(target.key, settings);
    this.setStatus(live, "connected");
    if(adapter.listModels)this.options.refreshModels?.(target.machine,target.provider,async()=>{
      const models=await adapter.listModels!();
      if(this.sessions.get(target.key)!==live||live.closed)throw Error('会话已释放');
      return models;
    });
    return live;
  }


  private async launch(key: string, machine: string, provider: ProviderId, id: string): Promise<{ key: string; status: SessionStatus }> {
    const existing = this.sessions.get(key);
    if (existing && existing.status !== "error") return { key, status: existing.status };
    const signal=AbortSignal.timeout(this.options.resumeTimeoutMs??(machine==='local'?8000:12000));
    if (existing) {
      this.sessions.delete(key);
      void existing.adapter.close().catch(() => {});
    }
    const stored = this.find(machine, provider, id);
    if (!stored) throw new Error(`Session not found: ${provider}/${id}`);
    this.broadcast({ t: "event", event: "session.status", key, machine, provider, id, status: "connecting" });
    let adapter: AgentAdapter | null = null;
    try {
      const cwd = this.launchDirectory(machine, stored.cwd || (await waitForPromiseWithSignal(this.homeOf(machine),signal)));
      const opening=this.openAgent({machine,provider,cwd,session:stored,signal});
      void opening.then(result=>{if(signal.aborted)void result.adapter.close().catch(()=>{});},()=>{});
      ({adapter}=await waitForPromiseWithSignal(opening,signal));
      if(adapter instanceof CursorCli){
        const saved=this.savedSettings(key);
        const model=saved.model??readSessionModel(stored);
        if(model)await adapter.setModel(model);
        if(saved.thinking)await adapter.setThinking(saved.thinking);
      }
      if(this.closing)throw Error('Backend closed');
    } catch (error) {
      await adapter?.close().catch(() => {});
      this.broadcast({ t: "event", event: "session.status", key, machine, provider, id, status: "error", error: messageOf(error) });
      throw error;
    }
    this.attach({ key, machine, provider, id }, adapter);
    return { key, status: "connected" };
  }

  async homeOf(machine: string): Promise<string> {
    return machine === "local" ? homedir() : this.remoteHome(await this.core(), machine);
  }

  private async remoteHome(conn: CoreConnection, machine: string): Promise<string> {
    try {
      const result = await conn.request<any>("machine.exec", {
        on: machine,
        argv: ["sh", "-c", 'printf %s "$HOME"'],
        timeout: 10,
      });
      const home = Buffer.from(result?.stdout ?? "", "base64").toString("utf8").trim();
      return home.startsWith("/") ? home : "/";
    } catch {
      return "/";
    }
  }

  async create(
    machine: string,
    provider: ProviderId,
    projectKey?: string,
    cwd?: string,
  ): Promise<{ key: string; id: string; status: SessionStatus; cwd: string }> {
    let requestedCwd = typeof cwd === "string" && cwd ? cwd : undefined;
    if (!requestedCwd && projectKey) {
      const found = this.store.listSessions(machine, provider).find((session) => session.cwd &&
        (session.projectKey === projectKey || publicProjectKey(machine, session.projectKey) === projectKey));
      requestedCwd = found?.cwd ?? undefined;
      if (!requestedCwd) throw new Error('项目目录不可用，请重新选择工作目录');
    }
    if (!requestedCwd && machine === 'local') throw new Error('请选择工作目录');
    const launchCwd = requestedCwd || await this.remoteHome(await this.core(), machine);
    if (machine === 'local' && (!existsSync(launchCwd) || !statSync(launchCwd).isDirectory())) throw new Error('工作目录不存在，请重新选择');
    const { adapter, id } = await this.openAgent({ machine, provider, cwd: launchCwd });
    const key = sessionKey(machine, provider, id);
    const old = this.sessions.get(key);
    if (old) {
      this.sessions.delete(key);
      await old.adapter.close().catch(() => {});
    }
    this.attach({ key, machine, provider, id }, adapter);
    this.broadcast({ t: "event", event: "session.created", key, machine, provider, id });
    return { key, id, status: "connected", cwd: launchCwd };
  }

  private publishQueue(key: string): void {
    const entries = this.queues.get(key)?.entries ?? [];
    if (!entries.length) this.queues.delete(key);
    this.broadcast({
      t: "event",
      event: "session.queue",
      key,
      list: entries.map((entry) => ({ id: entry.id, text: entry.text, ...(entry.attachments.length ? { attachments: entry.attachments.length } : {}) })),
    });
  }

  private enqueue(target: Target, entry: QueueEntry): void {
    let queue = this.queues.get(target.key);
    if (!queue) {
      queue = { ...target, entries: [] };
      this.queues.set(target.key, queue);
    }
    queue.entries.push(entry);
    this.publishQueue(target.key);
  }

  /** Sends the first queued message. If that fails it goes back to the front, and the queue waits for the user. */
  private runNext(key: string): void {
    const queue = this.queues.get(key);
    const live = this.sessions.get(key);
    if (!queue?.entries.length || this.dispatching.has(key) || (live && this.busy(live))) return;
    this.dispatching.add(key);
    const next = queue.entries.shift()!;
    this.publishQueue(key);
    this.send(queue.machine, queue.provider, queue.id, next.text, next.attachments, next.id, true).catch((error) => {
      this.dispatching.delete(key);
      const now = this.queues.get(key) ?? queue;
      now.entries.unshift(next);
      this.queues.set(key, now);
      this.publishQueue(key);
      const current = this.sessions.get(key);
      if (current) this.turnFailed(current, messageOf(error));
    });
  }

  private rememberOutput(live: LiveSession, id: string, text: string): void {
    live.fullOutputs.delete(id);
    live.fullOutputs.set(id, text.slice(0, 2_000_000));
    let total = 0;
    for (const value of live.fullOutputs.values()) total += value.length;
    for (const [oldest, value] of live.fullOutputs) {
      if (total <= MAX_FULL_OUTPUTS) break;
      live.fullOutputs.delete(oldest);
      total -= value.length;
    }
  }

  /** Streams text into a message row, adding the row with its first delta. */
  private appendText(live: LiveSession, kind: "assistant" | "thinking", id: string, delta: string): void {
    if (!live.seenItems.has(id)) {
      live.seenItems.add(id);
      this.broadcast({ t: "event", event: "session.item", key: live.key, item: { id, kind, text: "", time: Date.now(), turnId: live.turnId, turnDone: false } });
    }
    this.broadcast({ t: "event", event: "session.delta", key: live.key, itemId: id, delta, ...(kind === "thinking" ? { kind } : {}) });
  }

  private notice(live: LiveSession, id: string, text: string, error = false): void {
    this.broadcast({ t: "event", event: "session.item", key: live.key, item: { id, kind: "notice", text, time: Date.now(), ...(error ? { status: "error" } : {}) } });
  }

  private onEvent(live: LiveSession, event: AgentEvent): void {
    const itemId = typeof event.itemId === "string" && event.itemId ? event.itemId : null;
    switch (event.type) {
      case "turn-started":
        live.turnId = String(event.turnId || randomUUID());
        live.started = Date.now();
        live.activeAssistantId = null;
        live.activeThinkingId = null;
        live.dispatchedAt = 0;
        this.setStatus(live, "working");
        return;
      case "prompt-accepted":
        // "handled": an extension took the message and no turn follows. Otherwise turn-started is on its way.
        if ((event.data as { disposition?: unknown } | undefined)?.disposition !== "handled") return;
        live.dispatchedAt = 0;
        this.runNext(live.key);
        return;
      case "turn-completed": {
        if (live.activeAssistantId && event.outcome !== "failed" && event.outcome !== "interrupted") {
          this.broadcast({ t: "event", event: "session.item", key: live.key, item: {
            id: live.activeAssistantId, turnDone: true, turnMs: live.started ? Date.now() - live.started : undefined,
          } });
        }
        live.activeAssistantId = null;
        live.activeThinkingId = null;
        live.dispatchedAt = 0;
        if (event.outcome === "failed") {
          this.turnFailed(live, String(event.error || this.state.snapshot(live.key).error?.message || "任务失败"));
          return;
        }
        if (event.outcome === "interrupted") this.settle(live);
        else this.settleAsks(live);
        this.setStatus(live, "connected");
        // After a stop the queue waits: the user stopped the agent, so nothing may start it again by itself.
        if (event.outcome !== "interrupted") this.runNext(live.key);
        return;
      }
      case "text-delta": {
        live.activeAssistantId = itemId ?? live.activeAssistantId ?? `a-${randomUUID()}`;
        this.appendText(live, "assistant", live.activeAssistantId, String(event.delta ?? ""));
        return;
      }
      case "plan-delta":
        if (itemId) this.appendText(live, "assistant", itemId, String(event.delta ?? ""));
        return;
      case "thinking-delta": {
        live.activeThinkingId = itemId ?? live.activeThinkingId ?? `t-${randomUUID()}`;
        this.appendText(live, "thinking", live.activeThinkingId, String(event.delta ?? ""));
        return;
      }
      case "tool-started": {
        const id = String(event.callId ?? `tool-${randomUUID()}`);
        live.toolsStarted.set(id, Date.now());
        live.activeAssistantId = null;
        live.activeThinkingId = null;
        const toolName = String(event.name ?? "tool");
        this.broadcast({
          t: "event",
          event: "session.item",
          key: live.key,
          item: {
            id,
            kind: "tool",
            name: toolName,
            category: this.categorize(toolName),
            detail: this.toolDetail(toolName, event.args),
            text: typeof event.args === "string" ? event.args : JSON.stringify(event.args ?? {}),
            status: "running",
            time: Date.now(),
          },
        });
        return;
      }
      case "tool-ended": {
        const id = String(event.callId ?? `tool-${randomUUID()}`);
        const started = live.toolsStarted.get(id);
        live.toolsStarted.delete(id);
        const rawOutput = this.toolResultText(event.result);
        if (rawOutput) this.rememberOutput(live, id, rawOutput);
        const output = clipText(rawOutput);
        this.broadcast({
          t: "event",
          event: "session.item",
          key: live.key,
          item: {
            id,
            kind: "tool",
            name: String(event.name ?? "tool"),
            status: event.isError === true ? "error" : "done",
            ...(started ? { durationMs: Date.now() - started } : {}),
            ...(output ? { output } : {}),
            ...(rawOutput.length > MAX_TOOL_TEXT ? { outputTruncated: true } : {}),
          },
        });
        return;
      }
      case "tool-updated": {
        const id = String(event.callId ?? "");
        if (!id) return;
        const raw = (event.raw ?? {}) as any;
        const statusText = String(event.status ?? raw.status ?? "");
        const status =
          statusText === "failed" || statusText === "error" ? "error" : statusText === "completed" ? "done" : "running";
        const started = live.toolsStarted.get(id);
        if (status !== "running") live.toolsStarted.delete(id);
        this.broadcast({
          t: "event",
          event: "session.item",
          key: live.key,
          item: {
            id,
            kind: "tool",
            name: String(event.name ?? "tool"),
            category: this.categorize(String(event.name ?? "tool")),
            status,
            ...(status !== "running" && started ? { durationMs: Date.now() - started } : {}),
          },
        });
        return;
      }
      case "item-started": {
        const item = this.codexToolItem(event.item, true);
        if (item) {
          live.toolsStarted.set(String(item.id), Date.now());
          live.activeAssistantId = null;
          live.activeThinkingId = null;
          this.broadcast({ t: "event", event: "session.item", key: live.key, item: { ...item, time: Date.now() } });
        }
        return;
      }
      case "item-completed": {
        const rawItem = (event.item ?? {}) as any;
        if (rawItem.type === "agentMessage" && rawItem.id) {
          live.activeAssistantId = rawItem.id;
          live.seenItems.add(rawItem.id);
          this.broadcast({ t: "event", event: "session.item", key: live.key, item: {
            id: rawItem.id, kind: "assistant", messagePhase: rawItem.phase, turnId: live.turnId,
            turnDone: false, time: Date.now(), ...(rawItem.text ? { text: rawItem.text } : {}),
          } });
          return;
        }
        if (rawItem.type === "plan" && typeof rawItem.id === "string" && rawItem.id) {
          // The finished plan is authoritative: its deltas needn't add up to it.
          live.seenItems.add(rawItem.id);
          this.broadcast({ t: "event", event: "session.item", key: live.key, item: { id: rawItem.id, kind: "assistant", text: String(rawItem.text ?? ""), time: Date.now() } });
          this.broadcast({ t: "event", event: "session.proposal", key: live.key, plan: { id: rawItem.id } });
          return;
        }
        const item = this.codexToolItem(event.item, false);
        if (item) {
          const started = live.toolsStarted.get(String(item.id));
          live.toolsStarted.delete(String(item.id));
          if (started && item.durationMs === undefined) item.durationMs = Date.now() - started;
          let rawOut = "";
          if (typeof rawItem?.aggregatedOutput === "string") rawOut = rawItem.aggregatedOutput;
          else if (rawItem?.error) rawOut = JSON.stringify(rawItem.error);
          else if (rawItem?.result !== undefined) rawOut = this.toolResultText(rawItem.result);
          if (rawOut) {
            this.rememberOutput(live, String(item.id), rawOut);
            if (rawOut.length > MAX_TOOL_TEXT) {
              item.output = clipText(rawOut);
              item.outputTruncated = true;
            }
          }
          this.broadcast({ t: "event", event: "session.item", key: live.key, item });
        }
        return;
      }
      case "ask": {
        const ask = event.ask as { id?: unknown } | undefined;
        if (!ask || ask.id === undefined) return;
        live.asks.add(String(ask.id));
        this.cancelRelease(live.key);
        this.broadcast({
          t: "event",
          event: "session.ask",
          key: live.key,
          machine: live.machine,
          provider: live.provider,
          id: live.id,
          ask,
        });
        return;
      }
      case "ask-resolved":
        if (!live.asks.delete(String(event.id))) return;
        if (live.asks.size === 0 && live.status === "connected") this.armRelease(live.key, this.releaseMs);
        this.broadcast({
          t: "event",
          event: "session.ask-resolved",
          key: live.key,
          requestId: event.id,
        });
        return;
      case "plan":
        this.broadcast({
          t: "event",
          event: "session.plan",
          key: live.key,
          ...(typeof event.explanation === "string" ? { explanation: event.explanation } : {}),
          steps: Array.isArray(event.steps) ? event.steps : [],
        });
        return;
      case "usage": {
        const used = Number(event.used);
        const limit = Number(event.limit);
        if (!Number.isFinite(used) || !Number.isFinite(limit) || limit <= 0) return;
        this.state.patch(live.key, (state, ops) => {
          state.usage = { used, limit };
          ops.push({ op: "set", field: "usage", value: state.usage });
        });
        this.stateChanged(live.key);
        return;
      }
      case "retrying":
        // The agent handles this one itself; the turn goes on.
        this.notice(live, `retry-${String(event.turnId ?? "turn")}`, `请求出错，Agent 正在自动重试：${String(event.message ?? "")}`);
        return;
      case "notice":
        this.notice(live, `n-${randomUUID()}`, String(event.message ?? ""), event.isError === true);
        return;
      case "error":
        this.turnFailed(live, String(event.message ?? "Agent error"));
        return;
      case 'settings':
        this.setSettings(live.key,event.settings as SessionSettings);
        if(Array.isArray(event.models)&&event.models.length)this.options.onModels?.(live.machine,live.provider,event.models,false);
        return;
      case "closed":
        live.closed = true;
        live.dispatchedAt = 0;
        this.settle(live);
        this.setStatus(live, "error", "Agent exited");
        return;
      default:
        return;
    }
  }

  /** One of command / edit / read / search / web / unknown, from the tool's name or kind. */
  private categorize(name: string): string {
    const n = name.toLowerCase();
    if (/bash|shell|exec|command|terminal|powershell|cmd\b/.test(n)) return "command";
    if (/edit|write|patch|apply|create_file|replace|insert|delete_file/.test(n)) return "edit";
    if (/read|view|open_file|cat\b|get_file/.test(n)) return "read";
    if (/grep|search|find|glob|list_dir/.test(n)) return "search";
    if (/web|fetch|http|browse/.test(n)) return "web";
    return "unknown";
  }

  /** Short one-line detail for a tool row: the command, the file, the query… */
  private toolDetail(name: string, args: unknown): string {
    let value: any = args;
    if (typeof args === "string") {
      try {
        value = JSON.parse(args);
      } catch {
        return String(args).replace(/\s+/g, " ").trim().slice(0, 160);
      }
    }
    if (!value || typeof value !== "object") return "";
    const pick = value.command ?? value.cmd ?? value.path ?? value.file_path ?? value.file ?? value.query ?? value.pattern ?? value.url ?? value.prompt;
    if (typeof pick === "string") return pick.replace(/\s+/g, " ").trim().slice(0, 160);
    if (Array.isArray(pick)) return pick.map(String).join(" ").replace(/\s+/g, " ").trim().slice(0, 160);
    return "";
  }

  /** Codex app-server item → our tool item, or null for items rendered elsewhere. */
  private codexToolItem(raw: unknown, started: boolean): Record<string, unknown> | null {
    if (!raw || typeof raw !== "object") return null;
    const item = raw as any;
    const type = String(item.type ?? "");
    if (!type || type === "reasoning" || type === "agentMessage" || type === "plan" || type === "todoList" || type === "userMessage") return null;
    const id = typeof item.id === "string" && item.id ? item.id : null;
    if (!id) return null;
    const failed = item.status === "failed" || item.status === "declined" || (typeof item.exitCode === "number" && item.exitCode !== 0);
    const status = started ? "running" : failed ? "error" : "done";
    const out: Record<string, unknown> = { id, kind: "tool", status };
    if (typeof item.durationMs === "number") out.durationMs = item.durationMs;
    if (typeof item.exitCode === "number") out.exitCode = item.exitCode;
    if (type === "commandExecution") {
      out.name = "命令";
      out.category = "command";
      out.text = clipText(String(item.command ?? ""));
      out.detail = String(item.command ?? "").replace(/\s+/g, " ").trim().slice(0, 160);
      if (typeof item.cwd === "string" && item.cwd) out.cwd = item.cwd;
      if (typeof item.aggregatedOutput === "string" && item.aggregatedOutput) out.output = clipText(item.aggregatedOutput);
      return out;
    }
    if (type === "fileChange") {
      out.name = "文件修改";
      out.category = "edit";
      const changes = Array.isArray(item.changes) ? item.changes : [];
      const paths = changes.map((c: any) => String(c?.path ?? c?.file ?? "")).filter(Boolean);
      out.text = paths.length ? paths.join("\n") : JSON.stringify(changes).slice(0, 2000);
      out.changes = normalizeFileChanges(changes)
        .slice(0, 30)
        .map((change) => (change.diff && change.diff.length > 8000 ? { ...change, diff: change.diff.slice(0, 8000) + "\n\\ 内容过长，后面的没有显示" } : change));
      out.detail = paths.length > 1 ? `${paths.length} 个文件` : paths[0] ?? "";
      return out;
    }
    if (type === "mcpToolCall") {
      out.category = "unknown";
      out.name = String(item.tool ?? item.name ?? "MCP 工具");
      out.text = clipText(JSON.stringify(item.arguments ?? {}));
      if (item.error) {
        out.status = "error";
        out.output = JSON.stringify(item.error).slice(0, 4000);
      } else if (item.result !== undefined) {
        out.output = this.toolResultText(item.result).slice(0, 4000);
      }
      return out;
    }
    if (type === "webSearch") {
      out.name = "网络搜索";
      out.category = "web";
      out.text = String(item.query ?? "");
      out.detail = String(item.query ?? "").slice(0, 160);
      return out;
    }
    out.name = type || "工具";
    out.text = JSON.stringify(item).slice(0, 1000);
    return out;
  }

  private toolResultText(result: unknown): string {
    if (result === undefined || result === null) return "";
    if (typeof result === "string") return result;
    if (Array.isArray(result)) {
      return result
        .map((entry) => this.toolResultText(entry))
        .filter(Boolean)
        .join("\n");
    }
    if (typeof result === "object") {
      const value = result as any;
      if (typeof value.text === "string") return value.text;
      if (Array.isArray(value.content)) return this.toolResultText(value.content);
      try {
        return JSON.stringify(result).slice(0, 4000);
      } catch {
        return "";
      }
    }
    return String(result);
  }

  private setSettings(key: string, patch: SessionSettings): void {
    const previous=this.savedSettings(key);
    const next={...previous,...patch};
    if(patch.model&&patch.model!==previous.model&&!patch.thinking)delete next.thinking;
    this.remembered.set(key,next);
    this.store.setPreference(`session-options:${key}`,next);
    this.state.patch(key, (state, ops) => {
      state.settings = next;
      ops.push({ op: "set", field: "settings", value: state.settings });
    });
    this.stateChanged(key);
  }

  /** Anything that would be hurt by the Runtime exiting (or an agent being released) right now. */
  hasWork(): boolean {
    if (this.connecting.size > 0) return true;
    for (const queue of this.queues.values()) if (queue.entries.length > 0) return true;
    for (const live of this.sessions.values()) if (this.busy(live) || live.asks.size > 0) return true;
    return false;
  }

  /**
   * Shows the message at once, then starts the agent if needed and hands it over.
   * While a turn runs it is queued instead. `queued` tells the client which happened.
   */
  async send(
    machine: string,
    provider: ProviderId,
    id: string,
    text: string,
    attachments: MessageAttachment[] = [],
    clientId?: string,
    fromQueue = false,
  ): Promise<{ accepted: true; queued?: true }> {
    const key = sessionKey(machine, provider, id);
    const target: Target = { key, machine, provider, id };
    const seen = clientId && !fromQueue ? `${key}:${clientId}` : null;
    if (seen) {
      if (this.sentClients.has(seen)) return { accepted: true };
      this.sentClients.set(seen, Date.now());
      if (this.sentClients.size > 500) this.sentClients.delete(this.sentClients.keys().next().value as string);
    }
    const echoId = clientId || `u-${randomUUID()}`;
    const queue = (): { accepted: true; queued: true } => {
      this.enqueue(target, { id: echoId, text, attachments });
      return { accepted: true, queued: true };
    };
    const running = this.sessions.get(key);
    if (!fromQueue && (this.dispatching.has(key) || (running && this.busy(running)))) return queue();

    const echo = (item: Record<string, unknown>): void => this.broadcast({ t: "event", event: "session.item", key, item: { id: echoId, ...item } });
    const unecho = (): void => this.broadcast({ t: "event", event: "session.item-removed", key, itemId: echoId });
    let echoed=false;
    let live: LiveSession | undefined;
    try {
      if (!running || running.status === "error") await this.connect(machine, provider, id);
      live = this.sessions.get(key);
      if (!live || live.closed || live.status==='error') throw new Error("Agent exited");
      if (live.asks.size) throw new Error('请先处理当前请求');
      if (!fromQueue && this.busy(live)) {
        // Another message got to the agent first while it was starting.
        live = undefined;
        return queue();
      }
      live.dispatchedAt = Date.now();
      // busy(live) owns the slot now, even if send synchronously emits a completed turn.
      if (fromQueue) this.dispatching.delete(key);
      live.activeAssistantId = null;
      this.cancelRelease(key);
      echoed=true;
      echo({ kind: "user", text, images: attachments.length, ...(attachments.length ? { imageRefs: attachments.map(a => a.imageRef ?? null) } : {}), time: Date.now(), clientId: echoId, pending: true, failed: false });
      await live.adapter.send(text, this.resolveAttachments(provider, attachments));
      echo({ pending: false });
      if (live.status === "connected") this.armRelease(key, this.releaseMs);
    } catch (error) {
      if (live) live.dispatchedAt = 0;
      if (seen) this.sentClients.delete(seen);
      if (echoed) unecho();
      throw error;
    }
    return { accepted: true };
  }

  /** Codex reads the file itself (a remote one was copied over by the server); the others get the bytes. */
  private resolveAttachments(provider: ProviderId, attachments: MessageAttachment[]): AgentAttachment[] {
    return attachments.map((attachment) => {
      const path = typeof attachment.path === "string" && attachment.path ? attachment.path : undefined;
      const name = attachment.name ?? (path ? basename(path) : "image");
      let mimeType = attachment.mimeType;
      if (!mimeType && path) {
        const ext = extname(path).toLowerCase();
        mimeType = ext === ".jpg" || ext === ".jpeg" ? "image/jpeg" : ext === ".webp" ? "image/webp" : ext === ".gif" ? "image/gif" : "image/png";
      }
      let data = attachment.data;
      if (!data && path && provider !== "codex") data = readFileSync(path).toString("base64");
      return { kind: "image" as const, ...(path && provider === "codex" ? { path } : {}), ...(data ? { data } : {}), ...(mimeType ? { mimeType } : {}), name };
    });
  }

  /** `removed` hands a deleted entry back, so "edit" can only restore what really left the queue. */
  async queueOp(key: string, action: string, id: string, text?: string): Promise<{ ok: true; removed?: QueueEntry | null; updated?: boolean }> {
    const queue = this.queues.get(key);
    if (action === "resume") {
      this.runNext(key);
      return { ok: true };
    }
    const index = queue ? queue.entries.findIndex((entry) => entry.id === id) : -1;
    if (!queue || index < 0) {
      this.publishQueue(key);
      return { ok: true, ...(action === "remove" ? { removed: null } : {}), ...(action === "update" ? { updated: false } : {}) };
    }
    const entry = queue.entries[index]!;
    if (action === "remove") {
      queue.entries.splice(index, 1);
      this.publishQueue(key);
      return { ok: true, removed: entry };
    }
    if (action === "update") {
      if (!text?.trim() && !entry.attachments.length) throw new Error("排队消息不能为空");
      queue.entries[index] = { ...entry, text: text ?? entry.text };
      this.publishQueue(key);
      return { ok: true, updated: true };
    }
    if (action === 'up' || action === 'down') {
      const target = index + (action === 'up' ? -1 : 1);
      if (target < 0 || target >= queue.entries.length) return { ok: true };
      queue.entries.splice(index, 1);
      queue.entries.splice(target, 0, entry);
    } else if (action === "promote") {
      queue.entries.splice(index, 1);
      queue.entries.unshift(entry);
    } else throw new Error('Unknown queue action');
    this.publishQueue(key);
    if (action === "promote") this.runNext(key);
    return { ok: true };
  }

  async answer(machine: string, provider: ProviderId, id: string, requestId: string, answer: AgentAnswer): Promise<{ ok: true }> {
    const key = sessionKey(machine, provider, id);
    const live = this.sessions.get(key);
    if (!live) throw new Error("Session is not connected");
    if (!live.adapter.answer) throw new Error(`${provider} does not support interactive answers`);
    if (!live.asks.has(requestId) || live.answering.has(requestId)) throw new Error("审批或提问已失效或正在处理");
    live.answering.add(requestId);
    try {
      await live.adapter.answer(requestId, answer);
    } finally {
      live.answering.delete(requestId);
    }
    return { ok: true };
  }

  async toolOutput(machine: string, provider: ProviderId, id: string, itemId: string): Promise<{ output: string; truncated: boolean }> {
    const live = this.sessions.get(sessionKey(machine, provider, id));
    const full = live?.fullOutputs.get(itemId);
    if (full !== undefined) return { output: full, truncated: false };
    const state = this.state.snapshot(sessionKey(machine, provider, id));
    const item = state.items.find((entry) => entry.id === itemId) as any;
    return { output: String(item?.output ?? ""), truncated: Boolean(item?.outputTruncated) };
  }

  async interrupt(machine: string, provider: ProviderId, id: string, turnId?: string): Promise<{ ok: true }> {
    const live = this.sessions.get(sessionKey(machine, provider, id));
    if (!live) throw new Error("Session is not connected");
    if (turnId && this.state.snapshot(live.key).turn?.id !== turnId) return { ok: true };
    await live.adapter.interrupt();
    return { ok: true };
  }

  /** The setting a control op changes, or null when it isn't one. */
  private settingOf(op: string, payload: Record<string, unknown>): SessionSettings | null {
    if (op === "set_model") return { model: String(payload.modelId ?? "") };
    if (op === "set_thinking") return { thinking: String(payload.level ?? "") };
    if (op === "set_permission_mode") return { permission: String(payload.mode ?? "") };
    return null;
  }

  async control(machine: string, provider: ProviderId, id: string, op: string, payload: Record<string, unknown>): Promise<unknown> {
    const key = sessionKey(machine, provider, id);
    const setting = this.settingOf(op, payload);
    const current = this.sessions.get(key);
    if(setting&&!this.owns(key))throw Error('会话尚未恢复');
    if (!current || current.status === "error") await this.connect(machine, provider, id);
    const live = this.sessions.get(key);
    if (!live) throw new Error("Agent exited");
    if (setting) {
      if (setting.model !== undefined) {
        if (!live.adapter.setModel) throw new Error(`${provider} does not support model switching`);
        await live.adapter.setModel(setting.model);
      } else if (setting.thinking !== undefined) {
        if (!live.adapter.setThinking) throw new Error(`${provider} does not support reasoning levels`);
        await live.adapter.setThinking(setting.thinking);
      } else if (setting.permission !== undefined) {
        if (!live.adapter.setPermissionMode) throw new Error(`${provider} does not support permission modes`);
        await live.adapter.setPermissionMode(setting.permission);
      }
      if(this.sessions.get(key)!==live||live.closed)throw Error('会话已断开');
      this.setSettings(key,{...setting,...live.adapter.settings?.()});
      this.touch(key);
      return { ok: true };
    }
    switch (op) {
      case "models":
        return { models: live.adapter.listModels ? await live.adapter.listModels() : [] };
      case "goal":
        if (!live.adapter.goal) throw new Error(`${provider} does not support goals`);
        return { goal: await live.adapter.goal(String(payload.action ?? "get"), String(payload.objective ?? "")) };
      default:
        throw new Error(`Unknown session control: ${op}`);
    }
  }

  async close(): Promise<void> {
    if (this.closing) return;
    this.closing = true;
    for (const timer of this.releaseTimers.values()) clearTimeout(timer);
    this.releaseTimers.clear();
    const open = [...this.sessions.values()];
    this.sessions.clear();
    for (const live of open) await live.adapter.close().catch(() => {});
    const core = await this.corePromise?.catch(() => null);
    core?.close();
  }
}
