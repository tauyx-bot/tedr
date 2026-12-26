import { randomUUID } from "node:crypto";
import { LocalPipeProcess, type CoreConnection } from "../core-client/index.ts";
import { keepImage, withImagePaths } from "../history/inline-images.ts";
import type { AgentAdapter, AgentEvent, AgentAttachment } from "./types.ts";

type LocalPipeOptions = Parameters<typeof LocalPipeProcess.start>[1];
export type CliProcess = Pick<LocalPipeProcess, "onLine" | "onExit" | "finishInput" | "close" | "stderrTail">;

/** cursor-agent now and then loses its connection while starting, before the message is on file. */
const NETWORK = /socket hang up|ECONNRESET|ECONNREFUSED|ETIMEDOUT|EAI_AGAIN|ENOTFOUND|fetch failed|network/i;
const ATTEMPTS = 3;
const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));

const clip = (value: unknown): unknown => (typeof value === "string" && value.length > 4000 ? value.slice(0, 4000) + "…" : value);

/** One stream-json tool_call: { "<name>ToolCall": { args, result?: { success | failure | error | rejected } } }. */
function readTool(event: any) {
  const entry = Object.entries<any>(event.tool_call ?? {}).find(([key, value]) => key.endsWith("ToolCall") && value && typeof value === "object");
  if (!entry || !event.call_id) return null;
  const [key, call] = entry;
  const { toolCallId: _id, ...args } = call.args ?? {};
  const [outcome, value] = Object.entries<any>(call.result ?? {})[0] ?? ["", null];
  const rejected = outcome === "rejected";
  const output = [value?.stdout, value?.stderr].filter((part) => typeof part === "string" && part).join("\n");
  const text = typeof value === "string" ? value : value?.content ?? (output || (value?.error ?? value?.errorMessage));
  const exitCode = typeof value?.exitCode === "number" ? value.exitCode : null;
  return {
    callId: String(event.call_id),
    name: key.slice(0, -"ToolCall".length),
    // A shell call carries its parse tree too; the page only needs the command.
    args: typeof args.command === "string" ? args.command : Object.fromEntries(Object.entries(args).map(([name, arg]) => [name, clip(arg)])),
    result: rejected ? "未获批准，没有执行" : typeof text === "string" ? text : value && exitCode === null ? String(clip(JSON.stringify(value))) : "",
    isError: rejected || outcome === "failure" || outcome === "error" || (exitCode !== null && exitCode !== 0),
    rejected,
  };
}

/** Turns one turn's stream-json events (with --stream-partial-output) into what the page shows of them. */
export function cursorCliReader(): (event: any) => AgentEvent[] {
  let streamed = false; // the message being written already came as partial events
  let refused = false;
  let textId = `a-${randomUUID()}`; // one item per message and per thought, as the history has them
  let thoughtId = `t-${randomUUID()}`;
  return (event) => {
    if (event.type === "assistant") {
      // Partial events have a timestamp and no model_call_id; the whole message follows them once more.
      const partial = event.timestamp_ms !== undefined && event.model_call_id === undefined;
      const repeat = !partial && streamed;
      streamed = partial;
      const itemId = textId;
      if (!partial) textId = `a-${randomUUID()}`;
      if (repeat) return [];
      return (event.message?.content ?? [])
        .filter((block: any) => block.type === "text" && block.text)
        .map((block: any) => ({ type: "text-delta", itemId, delta: String(block.text) }));
    }
    if (event.type === "thinking") {
      if (event.subtype === "delta" && event.text) return [{ type: "thinking-delta", itemId: thoughtId, delta: String(event.text) }];
      if (event.subtype === "completed") thoughtId = `t-${randomUUID()}`;
      return [];
    }
    if (event.type !== "tool_call") return [];
    const tool = readTool(event);
    if (!tool) return [];
    streamed = false;
    const { callId, name, args, result, isError, rejected } = tool;
    if (event.subtype === "started") return [{ type: "tool-started", callId, name, args }];
    if (event.subtype !== "completed") return [];
    const out: AgentEvent[] = [{ type: "tool-ended", callId, name, result, isError }];
    if (rejected && !refused) {
      refused = true;
      out.push({ type: "notice", isError: true, message: "Cursor 拒绝了需要批准的操作：命令行旧对话不能在这里审批。可以在 Cursor CLI 里允许该命令，或新建一个 Cursor 对话。" });
    }
    return out;
  };
}

// CLI chats and ACP sessions have separate stores. Only --resume reads the former.
export class CursorCli implements AgentAdapter {
  readonly provider = "cursor" as const;
  private readonly listeners = new Set<(event: AgentEvent) => void>();
  private proc?: CliProcess;
  private model = "";
  private closed = false;
  private readonly start: (options: LocalPipeOptions) => Promise<CliProcess>;
  private cwd:string; private id:string; private retryMs:number;
  constructor(conn: CoreConnection, cwd: string, id: string, start?: (options: LocalPipeOptions) => Promise<CliProcess>, retryMs = 1000) {
    this.cwd=cwd; this.id=id; this.retryMs=retryMs;
    this.start = start ?? ((options) => LocalPipeProcess.start(conn, options));
    if (!/^[\da-f-]{36}$/i.test(id)) throw new Error("无效的 Cursor CLI 会话 ID");
  }
  capabilities() { return { models: true, thinking: false, plans: false, goals: false, asks: false, approvals: false, images: true, interrupt: true }; }
  async listSessions() { return []; }
  async openSession() { return { sessionId: this.id }; }
  onEvent(listener: (event: AgentEvent) => void) {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }
  private emit(event: AgentEvent) { for (const listener of this.listeners) listener(event); }
  async setModel(id: string) {
    if (!/^[a-z0-9._:/-]+$/i.test(id)) throw new Error("不支持此 Cursor 模型标识");
    this.model = id;
  }
  async send(text: string, attachments: AgentAttachment[] = []) {
    if (this.closed || this.proc) throw new Error("Cursor CLI 正忙或已关闭");
    // The CLI has no way to take a picture, but it can open a file: it gets the paths.
    const paths = attachments.map((attachment) => (attachment.data ? keepImage(attachment.data) : null));
    if (paths.includes(null)) throw new Error("图片发不出去：只支持 6 MB 以内的 PNG、JPG、GIF、WebP");
    text = withImagePaths(text, paths as string[]);
    const proc = await this.launch();
    if (this.closed) { await proc.close(); throw new Error("会话已关闭"); }
    this.emit({ type: "turn-started" });
    this.run(proc, text, 1);
    return { accepted: true as const };
  }
  private launch(): Promise<CliProcess> {
    return this.start({
      cwd: this.cwd, labels: { "tedr.role": "agent", "tedr.provider": "cursor" },
      commandLine: `cursor-agent --print --output-format stream-json --stream-partial-output --resume ${this.id}${this.model ? ` --model ${this.model}` : ""}`,
    });
  }
  private run(proc: CliProcess, text: string, attempt: number): void {
    this.proc = proc;
    let heard = false; // any event: from then on Cursor has the message, and sending it again would repeat it
    let replied = false;
    const read = cursorCliReader();
    const finish = (error?: string) => {
      if (this.proc !== proc) return;
      this.proc = undefined;
      this.emit(error ? { type: "error", message: error } : { type: "turn-completed", outcome: "completed" });
    };
    proc.onLine(line => {
      if (this.proc !== proc) return;
      let event;
      try { event = JSON.parse(line); } catch { return; }
      heard = true;
      for (const shown of read(event)) {
        if (shown.type === "text-delta") replied = true;
        this.emit(shown);
      }
      if (event.type === "error" || event.is_error) finish(String(event.result || event.message || "Cursor 请求失败"));
      else if (event.type === "result") {
        if (!replied && event.result) this.emit({ type: "text-delta", delta: String(event.result) });
        finish();
      }
    });
    proc.onExit(async () => {
      await sleep(100); // stderr is another pipe: its last words can come after stdout has closed
      const reason = proc.stderrTail.trim().slice(-400);
      void proc.close().catch(() => {}); // its pipes
      if (this.proc !== proc) return;
      if (heard || !NETWORK.test(reason)) return finish(reason || "Cursor CLI 未返回完成状态");
      if (attempt >= ATTEMPTS) return finish(`连不上 Cursor，已自动重试 ${ATTEMPTS - 1} 次，这条消息没有送达：${reason}`);
      await sleep(this.retryMs * attempt);
      if (this.proc !== proc) return; // stopped meanwhile
      try {
        const next = await this.launch();
        if (this.proc === proc) this.run(next, text, attempt + 1);
        else await next.close();
      } catch (error) {
        finish(error instanceof Error ? error.message : String(error));
      }
    });
    proc.finishInput(text + "\n");
  }
  async interrupt() {
    const proc = this.proc;
    if (!proc) return;
    this.proc = undefined;
    await proc.close();
    if (!this.closed) this.emit({ type: "turn-completed", outcome: "interrupted" });
  }
  async close() { this.closed = true; await this.interrupt(); }
}
