// Remote (POSIX) transport through Herdr Core:
// Core starts the official program in a remote terminal. The shell prints
// READY, waits for the first attach, switches the PTY to raw/no-echo mode,
// prints RAW, then execs the Agent. After RAW, the attach stream carries clean
// JSONL; the initial paint and shell echo are discarded.
import type { CoreConnection, CoreTerminal, TerminalStream } from "./core-connection.ts";
import {randomUUID} from 'node:crypto';

export interface RemotePtyOptions {
  machine: string;
  command: string;
  cwd?: string;
  labels?: Record<string, string>;
  name?: string;
  cols?: number;
  rows?: number;
  readyMarker?: string;
}

const READY = "__CIP_READY__";
const RAW = "__CIP_RAW__";

export class RemotePtyProcess {
  readonly address: string;
  readonly terminal: CoreTerminal;
  private readonly conn: CoreConnection;
  private readonly stream: TerminalStream;
  private readonly lineListeners = new Set<(line: string) => void>();
  private readonly closeListeners = new Set<(info: unknown) => void>();
  private readonly marker: string;
  private owner='';
  private phase: "ready" | "raw" | "reading" = "ready";
  private readyBuffer: Buffer<ArrayBufferLike> = Buffer.alloc(0);
  private rawBuffer: Buffer<ArrayBufferLike> = Buffer.alloc(0);
  private lineBuffer: Buffer<ArrayBufferLike> = Buffer.alloc(0);
  private readyResolve: (() => void) | null = null;
  private rawResolve: (() => void) | null = null;
  private closed = false;

  private constructor(
    conn: CoreConnection,
    address: string,
    terminal: CoreTerminal,
    stream: TerminalStream,
    marker: string,
  ) {
    this.conn = conn;
    this.address = address;
    this.terminal = terminal;
    this.stream = stream;
    this.marker = marker;
    stream.onData((bytes) => this.onData(bytes));
    stream.onClose((info) => {
      this.closed = true;
      for (const listener of this.closeListeners) listener(info);
    });
  }

  static async start(conn: CoreConnection, options: RemotePtyOptions): Promise<RemotePtyProcess> {
    const marker = options.readyMarker ?? READY;
    const cols = options.cols ?? 120;
    const rows = options.rows ?? 40;
    const line =
      `export PATH="$HOME/.local/bin:$HOME/bin:$PATH"; printf '${marker}\\n'; read -r _; stty raw -echo; printf '${RAW}\\n'; exec ${options.command} 2>/dev/null`;
    const owner=randomUUID();
    const started = await conn.run({
      on: options.machine,
      line,
      ...(options.cwd ? { cwd: options.cwd } : {}),
      labels: {...options.labels,'tedr.owner':owner},
      ...(options.name ? { name: options.name } : {}),
      no_parent: true,
      no_notify: true,
    });
    const address = started.address;
    let stream: TerminalStream;
    try {
      stream = await conn.attach({ terminal: address, cols, rows, history: 0 });
    } catch (error) {
      await conn.closeOwned(address,owner).catch(() => {});
      throw error;
    }
    const proc = new RemotePtyProcess(conn, address, stream.attach.terminal, stream, marker);
    proc.owner=owner;
    await proc.waitReady(8000);
    // Let the shell's read consume the line, switch to raw mode and print RAW.
    stream.write("go\r");
    proc.phase = "raw";
    await proc.waitRaw(8000);
    return proc;
  }

  private waitReady(timeoutMs: number): Promise<void> {
    if (this.readyBuffer.includes(Buffer.from(this.marker))) return Promise.resolve();
    return new Promise((resolve, reject) => {
      const timer = setTimeout(
        () => reject(new Error(`remote terminal did not print ${this.marker} in ${timeoutMs}ms`)),
        timeoutMs,
      );
      this.readyResolve = () => {
        clearTimeout(timer);
        resolve();
      };
    });
  }

  private waitRaw(timeoutMs: number): Promise<void> {
    if (this.phase === "reading") return Promise.resolve();
    return new Promise((resolve, reject) => {
      const timer = setTimeout(
        () => reject(new Error(`remote terminal did not enter raw mode (${RAW}) in ${timeoutMs}ms`)),
        timeoutMs,
      );
      this.rawResolve = () => {
        clearTimeout(timer);
        resolve();
      };
    });
  }

  private onData(bytes: Buffer): void {
    if (this.phase === "ready") {
      this.readyBuffer = Buffer.concat([this.readyBuffer, bytes]);
      if (this.readyResolve && this.readyBuffer.includes(Buffer.from(this.marker))) {
        const done = this.readyResolve;
        this.readyResolve = null;
        done();
      }
      return;
    }
    if (this.phase === "raw") {
      this.rawBuffer = Buffer.concat([this.rawBuffer, bytes]);
      const index = this.rawBuffer.indexOf(Buffer.from(RAW));
      if (index < 0) return;
      this.phase = "reading";
      this.lineBuffer = this.rawBuffer.subarray(index + RAW.length);
      this.rawBuffer = Buffer.alloc(0);
      this.processLines();
      const done = this.rawResolve;
      this.rawResolve = null;
      done?.();
      return;
    }
    this.lineBuffer = Buffer.concat([this.lineBuffer, bytes]);
    this.processLines();
  }

  private processLines(): void {
    for (;;) {
      const nl = this.lineBuffer.indexOf(0x0a);
      if (nl < 0) break;
      const line = this.lineBuffer.subarray(0, nl).toString("utf8").replace(/\r$/, "");
      this.lineBuffer = this.lineBuffer.subarray(nl + 1);
      if (!line.startsWith("{")) continue;
      try {
        JSON.parse(line);
      } catch {
        continue;
      }
      for (const listener of this.lineListeners) listener(line);
    }
  }

  onLine(listener: (line: string) => void): () => void {
    this.lineListeners.add(listener);
    return () => this.lineListeners.delete(listener);
  }

  onClose(listener: (info: unknown) => void): () => void {
    this.closeListeners.add(listener);
    return () => this.closeListeners.delete(listener);
  }

  writeLine(value: unknown): void {
    const line = typeof value === "string" ? value : JSON.stringify(value);
    this.stream.write(line + "\n");
  }

  get exited(): boolean {
    return this.closed;
  }

  async close(): Promise<void> {
    this.closed = true;
    this.stream.close();
    await this.conn.closeOwned(this.address,this.owner).catch(() => {});
  }
}
