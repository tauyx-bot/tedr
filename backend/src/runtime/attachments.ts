// Copies a local attachment to another machine, for agents that read the file themselves.
import { randomUUID } from "node:crypto";
import { readFile } from "node:fs/promises";
import { extname } from "node:path";
import type { CoreConnection } from "../core-client/index.ts";
import type { MessageAttachment } from "./sessions.ts";

/** Linux takes at most 128 KiB per argument. Divisible by 4, so every chunk decodes by itself. */
const CHUNK = 96_000;
const PARALLEL = 4;
const MAX_BYTES = 20 * 1024 * 1024;

const WRITE_AT =
  "import base64,os,sys\n" +
  "d=os.path.join(os.path.expanduser('~'),'.config','tedr','attachments')\n" +
  "os.makedirs(d,exist_ok=True)\n" +
  "p=os.path.join(d,sys.argv[1])\n" +
  "with os.fdopen(os.open(p,os.O_RDWR|os.O_CREAT,0o600),'r+b') as f:\n" +
  " f.seek(int(sys.argv[2]))\n" +
  " f.write(base64.b64decode(sys.argv[3]))\n" +
  "print(p)";

/** Returns the file's path on `machine`, or undefined when the attachment has no content. */
export async function stageRemoteAttachment(
  conn: Pick<CoreConnection, "request">,
  machine: string,
  item: MessageAttachment,
): Promise<string | undefined> {
  const bytes = item.path ? await readFile(item.path) : item.data ? Buffer.from(item.data, "base64") : null;
  if (!bytes) return undefined;
  if (bytes.length > MAX_BYTES) throw new Error("附件超过 20 MB，无法发送到远端机器");
  const known = extname(item.path || item.name || "").toLowerCase();
  const ext = /^\.\w{1,8}$/.test(known) ? known : item.mimeType === "image/jpeg" ? ".jpg" : item.mimeType === "image/webp" ? ".webp" : ".png";
  const name = `${randomUUID()}${ext}`;
  const encoded = bytes.toString("base64");
  let remotePath = "";
  let next = 0;
  const worker = async (): Promise<void> => {
    while (next < encoded.length || (next === 0 && !encoded.length)) {
      const offset = next;
      next += CHUNK;
      const result = await conn.request<any>(
        "machine.exec",
        { on: machine, argv: ["python3", "-c", WRITE_AT, name, String((offset / 4) * 3), encoded.slice(offset, offset + CHUNK)], timeout: 25 },
        35_000,
      );
      if (result?.code !== 0) {
        next = Infinity; // the other workers stop too
        const reason = Buffer.from(result?.stderr ?? "", "base64").toString("utf8").trim().split("\n").pop();
        throw new Error(`无法把附件复制到远端机器${reason ? `：${reason}` : ""}`);
      }
      remotePath = Buffer.from(result.stdout ?? "", "base64").toString("utf8").trim();
    }
  };
  await Promise.all(Array.from({ length: PARALLEL }, worker));
  return remotePath || undefined;
}
