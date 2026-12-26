// Local (Windows) transport through Herdr Core:
// Core starts the official program, whose stdio is redirected by cmd.exe to
// private named pipes owned by this Node runtime. Core still owns and manages
// the terminal/process; the pipes only carry bytes.
import { randomUUID } from "node:crypto";
import net from "node:net";
import type { CoreConnection } from "./core-connection.ts";

export interface LocalPipeOptions {
  commandLine: string;
  cwd?: string;
  labels?: Record<string, string>;
  name?: string;
}

interface PipeServer {
  name: string;
  server: net.Server;
  accepted(timeoutMs?: number): Promise<net.Socket>;
  close(): void;
}

function makePipe(id: string, role: string): PipeServer {
  const name = `\\\\.\\pipe\\tedr-${id}-${role}`;
  const server = net.createServer();
  const waiters: Array<(socket: net.Socket) => void> = [];
  let socket: net.Socket | null = null;
  server.on("connection", (sock) => {
    socket = sock;
    const waiter = waiters.shift();
    if (waiter) waiter(sock);
  });
  return {
    name,
    server,
    accepted(timeoutMs = 10_000) {
      if (socket) return Promise.resolve(socket);
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error(`${name} was not opened within ${timeoutMs}ms`)), timeoutMs);
        waiters.push((sock) => {
          clearTimeout(timer);
          resolve(sock);
        });
      });
    },
    close() {
      try {
        socket?.destroy();
      } catch {}
      try {
        server.close();
      } catch {}
    },
  };
}

function listenPipe(p: PipeServer): Promise<void> {
  return new Promise((resolve, reject) => {
    p.server.once("error", reject);
    p.server.listen(p.name, () => resolve());
  });
}

export class LocalPipeProcess {
  readonly address: string;
  readonly labelValue: string;
  private readonly conn: CoreConnection;
  private readonly input: PipeServer;
  private readonly output: PipeServer;
  private readonly errors: PipeServer;
  private readonly inputSocket: net.Socket;
  private readonly outputSocket: net.Socket;
  private readonly errorSocket: net.Socket;
  private readonly lineListeners = new Set<(line: string) => void>();
  private readonly stderrListeners = new Set<(text: string) => void>();
  private readonly exitListeners = new Set<() => void>();
  private buffer: Buffer<ArrayBufferLike> = Buffer.alloc(0);
  private stderrBuffer = "";
  private closed = false;
  private inputFinished = false;

  private constructor(
    conn: CoreConnection,
    address: string,
    labelValue: string,
    input: PipeServer,
    output: PipeServer,
    errors: PipeServer,
    inputSocket: net.Socket,
    outputSocket: net.Socket,
    errorSocket: net.Socket,
  ) {
    this.conn = conn;
    this.address = address;
    this.labelValue = labelValue;
    this.input = input;
    this.output = output;
    this.errors = errors;
    this.inputSocket = inputSocket;
    this.outputSocket = outputSocket;
    this.errorSocket = errorSocket;

    outputSocket.on("data", (chunk: Buffer) => this.onStdout(chunk));
    errorSocket.on("data", (chunk: Buffer) => {
      this.stderrBuffer = (this.stderrBuffer + chunk.toString("utf8")).slice(-16_384);
      for (const listener of this.stderrListeners) listener(chunk.toString("utf8"));
    });
    const exited = () => {
      if (this.closed) return;
      this.closed = true;
      for (const listener of this.exitListeners) listener();
    };
    outputSocket.on("close", exited);
    inputSocket.on("close", () => { if (!this.inputFinished) exited(); });
    inputSocket.on("error", exited);
    outputSocket.on("error", exited);
    errorSocket.on("error", () => {});
  }

  static async start(conn: CoreConnection, options: LocalPipeOptions): Promise<LocalPipeProcess> {
    const id = randomUUID().replaceAll("-", "").slice(0, 12);
    const input = makePipe(id, "in");
    const output = makePipe(id, "out");
    const errors = makePipe(id, "err");
    await Promise.all([listenPipe(input), listenPipe(output), listenPipe(errors)]);
    const labels = { ...(options.labels ?? {}), "tedr.owner": id };
    const line = `${options.commandLine} < ${input.name} > ${output.name} 2> ${errors.name}`;
    let started: { address: string };
    try {
      started = await conn.run({
        line,
        ...(options.cwd ? { cwd: options.cwd } : {}),
        labels,
        name: options.name ?? `cip-${id}`,
        no_parent: true,
        no_notify: true,
      });
    } catch (error) {
      input.close();
      output.close();
      errors.close();
      throw error;
    }
    try {
      const [inputSocket, outputSocket, errorSocket] = await Promise.all([
        input.accepted(),
        output.accepted(),
        errors.accepted(),
      ]);
      return new LocalPipeProcess(
        conn,
        started.address,
        id,
        input,
        output,
        errors,
        inputSocket,
        outputSocket,
        errorSocket,
      );
    } catch (error) {
      input.close();
      output.close();
      errors.close();
      await conn.closeOwned(started.address,id).catch(() => {});
      throw error;
    }
  }

  private onStdout(chunk: Buffer): void {
    this.buffer = Buffer.concat([this.buffer, chunk]);
    for (;;) {
      const nl = this.buffer.indexOf(0x0a);
      if (nl < 0) break;
      const line = this.buffer.subarray(0, nl).toString("utf8").replace(/\r$/, "");
      this.buffer = this.buffer.subarray(nl + 1);
      if (!line.trim()) continue;
      for (const listener of this.lineListeners) listener(line);
    }
  }

  onLine(listener: (line: string) => void): () => void {
    this.lineListeners.add(listener);
    return () => this.lineListeners.delete(listener);
  }

  onStderr(listener: (text: string) => void): () => void {
    this.stderrListeners.add(listener);
    return () => this.stderrListeners.delete(listener);
  }

  onExit(listener: () => void): () => void {
    this.exitListeners.add(listener);
    return () => this.exitListeners.delete(listener);
  }

  onClose(listener: (info: unknown) => void): () => void {
    return this.onExit(() => listener({ reason: "exit" }));
  }

  writeLine(value: unknown): void {
    const line = typeof value === "string" ? value : JSON.stringify(value);
    this.inputSocket.write(line + "\n");
  }

  writeRaw(bytes: string | Uint8Array): void {
    this.inputSocket.write(bytes);
  }

  /** One-shot CLI prompts end at EOF, before the response arrives on stdout. */
  finishInput(text: string): void {
    this.inputFinished = true;
    this.inputSocket.end(text);
  }

  get stderrTail(): string {
    return this.stderrBuffer;
  }

  get exited(): boolean {
    return this.closed;
  }

  async close(): Promise<void> {
    this.closed = true;
    this.input.close();
    this.output.close();
    this.errors.close();
    await this.conn.closeOwned(this.address,this.labelValue).catch(() => {});
  }
}
