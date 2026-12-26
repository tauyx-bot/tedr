import { randomUUID } from "node:crypto";
import {
  LocalPipeProcess,
  RemotePtyProcess,
  type CoreConnection,
} from "../core-client/index.ts";
import type { LineTransport, ProviderId } from "./types.ts";

export const LOCAL_COMMANDS: Record<ProviderId, string> = {
  codex: "codex app-server",
  pi: "pi --mode rpc",
  cursor: "cursor-agent acp",
};

export interface LaunchOptions {
  provider: ProviderId;
  machine?: string | null;
  cwd: string;
  name?: string;
}

export interface LaunchedAgent {
  transport: LineTransport;
  address: string;
  process: LocalPipeProcess | RemotePtyProcess;
}

export async function launchAgent(conn: CoreConnection, options: LaunchOptions): Promise<LaunchedAgent> {
  const id = randomUUID().replaceAll("-", "").slice(0, 8);
  const name = options.name ?? `cip-${options.provider}-${id}`;
  const labels = { "tedr.role": "agent", "tedr.provider": options.provider };
  if (options.machine) {
    if (!options.cwd.startsWith("/")) {
      throw new Error("A remote Agent needs an absolute POSIX working directory");
    }
    const proc = await RemotePtyProcess.start(conn, {
      machine: options.machine,
      command: LOCAL_COMMANDS[options.provider],
      cwd: options.cwd,
      labels,
      name,
      cols: 120,
      rows: 40,
    });
    return { transport: proc, address: proc.address, process: proc };
  }
  if (process.platform !== "win32") {
    throw new Error("Local POSIX Agent launch is not verified; use a Windows local Runtime");
  }
  const proc = await LocalPipeProcess.start(conn, {
    commandLine: LOCAL_COMMANDS[options.provider],
    cwd: options.cwd,
    labels,
    name,
  });
  return { transport: proc, address: proc.address, process: proc };
}
