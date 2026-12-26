import { spawn, type ChildProcessWithoutNullStreams } from "node:child_process";
import { EventEmitter } from "node:events";
import {
  Kind,
  FrameParser,
  creditPayload,
  encodeFrame,
  resizePayload,
  type Frame,
} from "./wire.ts";

export interface CoreIdentity {
  id: string;
  name: string;
}

export interface HelloResult {
  core: CoreIdentity;
  version: string;
  generation: number;
  framed: boolean;
  methods: string[];
  features: string[];
  keeps_running_after_logout: boolean | null;
  logout_linger_user: string | null;
  login_session?: unknown;
}

export interface CoreTerminal {
  address: string;
  name: string | null;
  labels: Record<string, string>;
  argv: string[];
  cwd: string;
  state: "live" | "finished";
  pid?: number | null;
  exit_code?: number | null;
  reason?: string | null;
  cols?: number;
  rows?: number;
  title?: string;
  [key: string]: unknown;
}

export interface RunResult {
  address: string;
  state?: string;
  argv?: string[];
  cwd?: string;
  [key: string]: unknown;
}

export interface AttachResult {
  channel: number;
  terminal: CoreTerminal;
  resize_notifications?: boolean;
  automatic_input?: boolean;
}

export interface AttachOptions {
  terminal: string;
  cols: number;
  rows: number;
  history?: number;
  observe?: boolean;
  resumed?: boolean;
}

export interface TerminalClose {
  reason?: string;
  exit_code?: number | null;
  signal?: number | null;
  [key: string]: unknown;
}

type JsonRpcMessage = {
  jsonrpc?: string;
  id?: number | string | null;
  method?: string;
  params?: unknown;
  result?: unknown;
  error?: { code?: number; message?: string; data?: { kind?: string; hint?: string } };
};

interface Pending {
  resolve: (value: unknown) => void;
  reject: (error: Error) => void;
  method: string;
}

export class CoreRpcError extends Error {
  readonly kind: string | null;
  readonly code: number | null;
  readonly hint: string | null;

  constructor(message: string, opts: { kind?: string | null; code?: number | null; hint?: string | null } = {}) {
    super(message);
    this.name = "CoreRpcError";
    this.kind = opts.kind ?? null;
    this.code = opts.code ?? null;
    this.hint = opts.hint ?? null;
  }
}

export class TerminalStream {
  readonly channel: number;
  readonly attach: AttachResult;
  private readonly conn: CoreConnection;
  private dataListeners = new Set<(bytes: Buffer) => void>();
  private bufferedData: Buffer[] = [];
  private closeListeners = new Set<(info: TerminalClose) => void>();
  private closedFlag = false;
  private closeInfo: TerminalClose = {};
  private readonly closeWaiters: Array<(info: TerminalClose) => void> = [];

  constructor(conn: CoreConnection, attach: AttachResult) {
    this.conn = conn;
    this.channel = attach.channel;
    this.attach = attach;
  }

  get closed(): boolean {
    return this.closedFlag;
  }

  onData(listener: (bytes: Buffer) => void): () => void {
    this.dataListeners.add(listener);
    if (this.bufferedData.length) {
      const buffered = this.bufferedData;
      this.bufferedData = [];
      for (const bytes of buffered) {
        listener(bytes);
        if (!this.closedFlag) this.conn.sendFrame(this.channel, Kind.CREDIT, creditPayload(bytes.length));
      }
    }
    return () => this.dataListeners.delete(listener);
  }

  onClose(listener: (info: TerminalClose) => void): () => void {
    this.closeListeners.add(listener);
    if (this.closedFlag) queueMicrotask(() => listener(this.closeInfo));
    return () => this.closeListeners.delete(listener);
  }

  waitClosed(timeoutMs = 10_000): Promise<TerminalClose> {
    if (this.closedFlag) return Promise.resolve(this.closeInfo);
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        const index = this.closeWaiters.indexOf(done);
        if (index >= 0) this.closeWaiters.splice(index, 1);
        reject(new Error(`terminal stream ${this.channel} did not close within ${timeoutMs}ms`));
      }, timeoutMs);
      const done = (info: TerminalClose) => {
        clearTimeout(timer);
        resolve(info);
      };
      this.closeWaiters.push(done);
    });
  }

  /** Send raw terminal input bytes on this stream. */
  write(data: string | Uint8Array): void {
    const bytes = typeof data === "string" ? Buffer.from(data, "utf8") : Buffer.from(data);
    this.conn.sendFrame(this.channel, Kind.DATA, bytes);
  }

  resize(cols: number, rows: number): void {
    this.conn.sendFrame(this.channel, Kind.RESIZE, resizePayload(cols, rows));
  }

  close(): void {
    if (this.closedFlag) return;
    this.conn.sendFrame(this.channel, Kind.CLOSE, Buffer.alloc(0));
  }

  /** Called by CoreConnection when a frame for this channel arrives. */
  _deliver(frame: Frame): void {
    if (frame.kind === Kind.DATA) {
      if (this.dataListeners.size === 0) {
        this.bufferedData.push(frame.payload);
        return;
      }
      for (const listener of [...this.dataListeners]) listener(frame.payload);
      if (!this.closedFlag) this.conn.sendFrame(this.channel, Kind.CREDIT, creditPayload(frame.payload.length));
      return;
    }
    if (frame.kind === Kind.CLOSE) {
      let info: TerminalClose = {};
      if (frame.payload.length > 0) {
        try {
          info = JSON.parse(frame.payload.toString("utf8")) as TerminalClose;
        } catch {
          info = { reason: frame.payload.toString("utf8") };
        }
      }
      this.closedFlag = true;
      this.closeInfo = info;
      for (const listener of [...this.closeListeners]) listener(info);
      for (const waiter of this.closeWaiters.splice(0)) waiter(info);
      return;
    }
    // RESIZE/SIZE_CONTROL/FACTS are terminal-display control. The P0 raw-byte probe
    // ignores screen layout frames; a viewer keeps handling them before DATA.
  }
}

export interface CoreConnectionOptions {
  hc?: string;
  args?: string[];
  cwd?: string;
  env?: NodeJS.ProcessEnv;
}

export class CoreConnection extends EventEmitter {
  private readonly proc: ChildProcessWithoutNullStreams;
  private readonly parser = new FrameParser();
  private nextId = 1;
  private pending = new Map<number, Pending>();
  private channels = new Map<number, TerminalStream>();
  private orphanFrames = new Map<number, Frame[]>();
  private plainBuffer = Buffer.alloc(0);
  private framed = false;
  private exited = false;
  private exitError: Error | null = null;
  readonly hello: HelloResult;

  private constructor(proc: ChildProcessWithoutNullStreams, hello: HelloResult) {
    super();
    this.proc = proc;
    this.hello = hello;
    proc.stdout.on("data", (chunk: Buffer) => this.onStdout(chunk));
    proc.stderr.on("data", (chunk: Buffer) => this.emit("stderr", chunk.toString("utf8")));
    proc.on("error", (error) => this.failAll(error));
    proc.on("exit", (code, signal) => {
      this.exited = true;
      this.exitError = new Error(`hc connect exited (code=${code}, signal=${signal})`);
      this.failAll(this.exitError);
    });
  }

  static async open(options: CoreConnectionOptions = {}): Promise<CoreConnection> {
    const hc = options.hc ?? process.env.HC_BIN ?? "hc";
    const proc = spawn(hc, ["connect", ...(options.args ?? [])], {
      cwd: options.cwd,
      env: options.env ?? process.env,
      stdio: ["pipe", "pipe", "pipe"],
      windowsHide: true,
    });
    const helloLine = await new Promise<string>((resolve, reject) => {
      let text = "";
      let settled = false;
      const timer = setTimeout(() => {
        if (settled) return;
        settled = true;
        reject(new Error(`hc connect hello timed out after 10s; stderr: ${text}`));
      }, 10_000);
      const onData = (chunk: Buffer) => {
        text += chunk.toString("utf8");
        const nl = text.indexOf("\n");
        if (nl < 0 || settled) return;
        settled = true;
        clearTimeout(timer);
        proc.stdout.off("data", onData);
        // Put back any bytes after the hello line for the framed parser.
        if (nl + 1 < text.length) proc.stdout.unshift(Buffer.from(text.slice(nl + 1), "utf8"));
        resolve(text.slice(0, nl));
      };
      proc.stdout.on("data", onData);
      proc.on("error", (error) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        reject(error);
      });
      proc.on("exit", (code) => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        reject(new Error(`hc connect exited before hello (code=${code})`));
      });
      proc.stdin.write(
        JSON.stringify({ jsonrpc: "2.0", id: 0, method: "hello", params: { generation: 1, framed: true } }) + "\n",
      );
    });

    let reply: JsonRpcMessage;
    try {
      reply = JSON.parse(helloLine) as JsonRpcMessage;
    } catch (error) {
      proc.kill();
      throw new Error(`invalid hello reply from hc connect: ${helloLine.slice(0, 200)}`);
    }
    if (reply.error || !reply.result) {
      proc.kill();
      throw new CoreRpcError(reply.error?.message ?? "hello failed", {
        kind: reply.error?.data?.kind ?? null,
        code: reply.error?.code ?? null,
      });
    }
    const hello = reply.result as HelloResult;
    const conn = new CoreConnection(proc, hello);
    conn.framed = hello.framed === true;
    return conn;
  }

  private onStdout(chunk: Buffer): void {
    if (!this.framed) {
      this.plainBuffer = Buffer.concat([this.plainBuffer, chunk]);
      return;
    }
    let frames: Frame[];
    try {
      frames = this.parser.push(chunk);
    } catch (error) {
      this.failAll(error instanceof Error ? error : new Error(String(error)));
      return;
    }
    for (const frame of frames) this.dispatchFrame(frame);
  }

  private dispatchFrame(frame: Frame): void {
    if (frame.channel === 0) {
      if (frame.kind !== Kind.DATA) return;
      let message: JsonRpcMessage;
      try {
        message = JSON.parse(frame.payload.toString("utf8")) as JsonRpcMessage;
      } catch (error) {
        this.emit("protocolError", error, frame.payload.toString("utf8"));
        return;
      }
      if (message.id !== undefined && message.id !== null && this.pending.has(Number(message.id))) {
        const pending = this.pending.get(Number(message.id))!;
        this.pending.delete(Number(message.id));
        if (message.error) {
          pending.reject(
            new CoreRpcError(message.error.message ?? `${pending.method} failed`, {
              kind: message.error.data?.kind ?? null,
              code: message.error.code ?? null,
              hint: message.error.data?.hint ?? null,
            }),
          );
        } else {
          pending.resolve(message.result);
        }
        return;
      }
      this.emit("message", message);
      return;
    }
    const stream = this.channels.get(frame.channel);
    if (stream) {
      stream._deliver(frame);
      return;
    }
    const list = this.orphanFrames.get(frame.channel) ?? [];
    list.push(frame);
    this.orphanFrames.set(frame.channel, list);
  }

  request<T = unknown>(method: string, params: Record<string, unknown> = {}, timeoutMs = 30_000): Promise<T> {
    if (this.exited) return Promise.reject(this.exitError ?? new Error("hc connect exited"));
    const id = this.nextId++;
    return new Promise<T>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`${method} timed out after ${timeoutMs}ms`));
      }, timeoutMs);
      this.pending.set(id, {
        method,
        resolve: (value) => {
          clearTimeout(timer);
          resolve(value as T);
        },
        reject: (error) => {
          clearTimeout(timer);
          reject(error);
        },
      });
      const message = JSON.stringify({ jsonrpc: "2.0", id, method, params });
      this.sendFrame(0, Kind.DATA, Buffer.from(message, "utf8"));
    });
  }

  notify(method: string, params: Record<string, unknown> = {}): void {
    const message = JSON.stringify({ jsonrpc: "2.0", method, params });
    this.sendFrame(0, Kind.DATA, Buffer.from(message, "utf8"));
  }

  sendFrame(channel: number, kind: number, payload: Uint8Array): void {
    if (!this.framed) throw new Error("connection is not framed");
    if (!this.proc.stdin.write(encodeFrame(channel, kind, payload))) {
      // Backpressure on a local pipe is fine to leave to Node's stream buffer.
    }
  }

  async closeOwned(address:string, owner:string): Promise<void> {
    const current=await this.request<any>('terminal.get',{terminal:address});
    if(owner && current.address===address && current.state==='live' && current.labels?.['tedr.owner']===owner)
      await this.request('terminal.kill',{terminal:address});
  }

  async run(params: Record<string, unknown>): Promise<RunResult> {
    return this.request<RunResult>("terminal.run", params);
  }

  async list(labels?: Record<string, string>, all = false): Promise<{ terminals: CoreTerminal[] }> {
    return this.request("terminal.list", { ...(labels ? { labels } : {}), ...(all ? { all: true } : {}) });
  }

  async attach(options: AttachOptions): Promise<TerminalStream> {
    const reply = await this.request<AttachResult>("terminal.attach", {
      terminal: options.terminal,
      cols: options.cols,
      rows: options.rows,
      ...(options.history !== undefined ? { history: options.history } : {}),
      ...(options.observe !== undefined ? { observe: options.observe } : {}),
      ...(options.resumed !== undefined ? { resumed: options.resumed } : {}),
    });
    const stream = new TerminalStream(this, reply);
    this.channels.set(reply.channel, stream);
    const buffered = this.orphanFrames.get(reply.channel);
    if (buffered) {
      this.orphanFrames.delete(reply.channel);
      for (const frame of buffered) stream._deliver(frame);
    }
    return stream;
  }

  private failAll(error: Error): void {
    for (const [id, pending] of this.pending) {
      this.pending.delete(id);
      pending.reject(error);
    }
    for (const stream of this.channels.values()) {
      if (!stream.closed) stream._deliver({ channel: stream.channel, kind: Kind.CLOSE, payload: Buffer.alloc(0) });
    }
  }

  get isClosed(): boolean {
    return this.exited;
  }

  close(): void {
    if (this.exited) return;
    this.proc.stdin.end();
    // Give hc connect a moment to notice EOF, then ensure it is gone.
    setTimeout(() => {
      if (!this.exited) this.proc.kill();
    }, 500).unref();
  }
}
