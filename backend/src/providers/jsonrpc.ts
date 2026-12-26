import type { LineTransport } from "./types.ts";

export class RpcError extends Error {
  readonly code: number | string | null;
  readonly data: unknown;
  constructor(message: string, code: number | string | null = null, data?: unknown) {
    super(message);
    this.name = "RpcError";
    this.code = code;
    this.data = data;
  }
}

interface Pending {
  resolve: (value: unknown) => void;
  reject: (error: Error) => void;
  timer: NodeJS.Timeout | null;
  method: string;
}

export interface JsonRpcOptions {
  jsonrpc?: boolean;
}

export class JsonRpcClient {
  private readonly transport: LineTransport;
  private readonly envelope: boolean;
  private readonly pending = new Map<number, Pending>();
  private readonly notificationListeners = new Set<(method: string, params: any) => void>();
  private readonly requestListeners = new Set<(id: number | string, method: string, params: any) => void>();
  private readonly closeListeners = new Set<(info: unknown) => void>();
  private nextId = 1;
  private readonly unsubLine: () => void;

  constructor(transport: LineTransport, options: JsonRpcOptions = {}) {
    this.transport = transport;
    this.envelope = options.jsonrpc === true;
    this.unsubLine = transport.onLine((line) => this.onLine(line));
    transport.onClose((info) => {
      this.failAll(new RpcError("agent process closed"));
      for (const listener of this.closeListeners) listener(info);
    });
  }

  private onLine(line: string): void {
    let message: any;
    try {
      message = JSON.parse(line);
    } catch {
      return;
    }
    if (!message || typeof message !== "object") return;
    if (message.id !== undefined && message.id !== null && this.pending.has(Number(message.id))) {
      const pending = this.pending.get(Number(message.id))!;
      this.pending.delete(Number(message.id));
      if (pending.timer) clearTimeout(pending.timer);
      if (message.error) {
        pending.reject(
          new RpcError(
            String(message.error.message ?? `${pending.method} failed`),
            message.error.code ?? null,
            message.error.data,
          ),
        );
      } else {
        pending.resolve(message.result);
      }
      return;
    }
    if (message.method && message.id !== undefined && message.id !== null) {
      for (const listener of this.requestListeners) listener(message.id, message.method, message.params);
      return;
    }
    if (message.method) {
      for (const listener of this.notificationListeners) listener(message.method, message.params);
    }
  }

  request<T = unknown>(method: string, params?: unknown, timeoutMs = 30_000): Promise<T> {
    const id = this.nextId++;
    return new Promise<T>((resolve, reject) => {
      let timer: NodeJS.Timeout | null = null;
      if (timeoutMs > 0) {
        timer = setTimeout(() => {
          this.pending.delete(id);
          reject(new RpcError(`${method} timed out after ${timeoutMs}ms`));
        }, timeoutMs);
      }
      this.pending.set(id, {
        resolve: resolve as (value: unknown) => void,
        reject,
        timer,
        method,
      });
      const message: Record<string, unknown> = {
        ...(this.envelope ? { jsonrpc: "2.0" } : {}),
        id,
        method,
        ...(params === undefined ? {} : { params }),
      };
      this.transport.writeLine(message);
    });
  }

  notify(method: string, params?: unknown): void {
    this.transport.writeLine({
      ...(this.envelope ? { jsonrpc: "2.0" } : {}),
      method,
      ...(params === undefined ? {} : { params }),
    });
  }

  respond(id: number | string, result: unknown): void {
    this.transport.writeLine({ ...(this.envelope ? { jsonrpc: "2.0" } : {}), id, result });
  }

  respondError(id: number | string, code: number, message: string): void {
    this.transport.writeLine({
      ...(this.envelope ? { jsonrpc: "2.0" } : {}),
      id,
      error: { code, message },
    });
  }

  onNotification(listener: (method: string, params: any) => void): () => void {
    this.notificationListeners.add(listener);
    return () => this.notificationListeners.delete(listener);
  }

  onRequest(listener: (id: number | string, method: string, params: any) => void): () => void {
    this.requestListeners.add(listener);
    return () => this.requestListeners.delete(listener);
  }

  onClose(listener: (info: unknown) => void): () => void {
    this.closeListeners.add(listener);
    return () => this.closeListeners.delete(listener);
  }

  private failAll(error: Error): void {
    for (const [id, pending] of this.pending) {
      this.pending.delete(id);
      if (pending.timer) clearTimeout(pending.timer);
      pending.reject(error);
    }
  }

  async dispose(): Promise<void> {
    this.failAll(new RpcError("client disposed"));
    this.unsubLine();
    await this.transport.close();
  }
}
