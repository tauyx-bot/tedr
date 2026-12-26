import { closeSync, existsSync, fstatSync, openSync, readSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { homedir } from "node:os";
import { join } from "node:path";
import type { HistorySession } from "./types.ts";
import { imageMetadata, splitImagePaths } from './inline-images.ts';

export type PreviewKind = "user" | "assistant" | "thinking" | "tool" | "notice";

export interface PreviewItem {
  images?: number;
  imageRefs?: (string | null)[];
  id: string;
  kind: PreviewKind;
  text: string;
  name?: string;
  status?: string;
  category?: string;
  detail?: string;
  exitCode?: number;
  durationMs?: number;
  output?: string;
  time?: number;
  cwd?: string;
  turnMs?: number;
  turnId?: string;
  turnDone?: boolean;
  messagePhase?: "commentary" | "final_answer";
  changes?: Array<{ path: string; kind?: string; diff?: string }>;
}

function toolCategory(name: string): string {
  const n = name.toLowerCase();
  if (/bash|shell|exec|command|terminal|powershell|cmd\b/.test(n)) return "command";
  if (/edit|write|patch|apply|create_file|replace|insert|delete_file/.test(n)) return "edit";
  if (/read|view|open_file|cat\b|get_file/.test(n)) return "read";
  if (/grep|search|find|glob|list_dir/.test(n)) return "search";
  if (/web|fetch|http|browse/.test(n)) return "web";
  return "unknown";
}

function toolDetail(args: unknown): string {
  let value: any = args;
  if (typeof args === "string") {
    try {
      value = JSON.parse(args);
    } catch {
      return String(args).replace(/\s+/g, " ").trim().slice(0, 160);
    }
  }
  if (!value || typeof value !== "object") return "";
  const pick = value.command ?? value.cmd ?? value.path ?? value.file_path ?? value.file ?? value.query ?? value.pattern;
  if (typeof pick === "string") return pick.replace(/\s+/g, " ").trim().slice(0, 160);
  if (Array.isArray(pick)) return pick.map(String).join(" ").replace(/\s+/g, " ").trim().slice(0, 160);
  return "";
}

const MAX_TEXT = 16_000;
const MAX_PREVIEW_BYTES = 4 * 1024 * 1024;
const clip = (value: string): string => (value.length > MAX_TEXT ? value.slice(0, MAX_TEXT) + "…" : value);
const messageText = (value: string) => /^(?:```|~~~)/m.test(value) ? value : clip(value);

/** Read only the tail of a large session file so preview never blocks on a 36 MB rollout. */
function readTail(path: string, maxBytes = MAX_PREVIEW_BYTES): string {
  let fd: number | undefined;
  try {
    fd = openSync(path, "r");
    const size = fstatSync(fd).size;
    const start = Math.max(0, size - maxBytes);
    const buffer = Buffer.alloc(size - start);
    const read = readSync(fd, buffer, 0, buffer.length, start);
    let text = buffer.subarray(0, read).toString("utf8");
    if (start > 0) {
      const nl = text.indexOf("\n");
      if (nl >= 0) text = text.slice(nl + 1);
    }
    return text;
  } catch {
    return "";
  } finally {
    if (fd !== undefined) {
      try {
        closeSync(fd);
      } catch {}
    }
  }
}

function readWindow(path: string, maxBytes: number, endOffset: number): { text: string; start: number; size: number } {
  let fd: number | undefined;
  try {
    fd = openSync(path, "r");
    const size = fstatSync(fd).size;
    const end = Math.max(0, Math.min(size, endOffset));
    const start = Math.max(0, end - maxBytes);
    const buffer = Buffer.alloc(end - start);
    const read = readSync(fd, buffer, 0, buffer.length, start);
    let bytes = buffer.subarray(0, read);
    let consumed = 0;
    if (start > 0) {
      const nl = bytes.indexOf(0x0a);
      if (nl >= 0) {
        consumed = nl + 1;
        bytes = bytes.subarray(consumed);
      }
    }
    if (end < size) {
      const nl = bytes.lastIndexOf(0x0a);
      bytes = nl >= 0 ? bytes.subarray(0, nl + 1) : Buffer.alloc(0);
    }
    return { text: bytes.toString("utf8"), start: start + consumed, size };
  } catch {
    return { text: "", start: 0, size: 0 };
  } finally {
    if (fd !== undefined) {
      try {
        closeSync(fd);
      } catch {}
    }
  }
}

export interface PreviewWindow {
  items: PreviewItem[];
  start: number;
  size: number;
}

function blocksText(content: unknown): string {
  if (typeof content === "string") return content;
  if (!Array.isArray(content)) return "";
  const parts: string[] = [];
  for (const block of content) {
    if (!block || typeof block !== "object") continue;
    const value = block as any;
    if (typeof value.text === "string") parts.push(value.text);
    else if (typeof value.content === "string") parts.push(value.content);
  }
  return parts.join("\n").trim();
}

function parseExitCode(output: string): number | undefined {
  const match = output.match(/(?:Process exited with code|Exit code:|exited with code)\s*(-?\d+)/i);
  if (!match) return undefined;
  const value = Number(match[1]);
  return Number.isFinite(value) ? value : undefined;
}

function patchChanges(input: string): Array<{ path: string; kind?: string; diff?: string }> {
  const changes: Array<{ path: string; kind?: string; diff?: string }> = [];
  let current: { path: string; kind?: string; diff?: string } | undefined;
  for (const line of input.split("\n")) {
    const header = line.match(/^\*\*\* (Update|Add|Delete) File: (.+)$/);
    if (header) {
      current = { path: header[2]!.trim(), kind: header[1]!.toLowerCase(), diff: "" };
      changes.push(current);
    } else if (current && (line.startsWith("+") || line.startsWith("-") || line.startsWith("@@") || line.startsWith(" "))) {
      current.diff = (current.diff ? current.diff + "\n" : "") + line;
    }
  }
  return changes.map((change) => ({ ...change, ...(change.diff ? {} : { diff: undefined }) }));
}

/** Read one Codex rollout read-only. Returns at most `limit` recent timeline items. */
function parseCodexText(text: string, idPrefix = ""): PreviewItem[] {
  const items: PreviewItem[] = [];
  const tools = new Map<string, PreviewItem>();
  let turnStart = 0;
  let turnId: string | undefined;
  let started: number | undefined;
  for (const line of text.split("\n")) {
    if (!line.includes('"response_item"') && !line.includes('"event_msg"')) continue;
    let record: any;
    try {
      record = JSON.parse(line);
    } catch {
      continue;
    }
    const payload = record.payload ?? {};
    const time = Date.parse(String(record.timestamp ?? "")) || undefined;
    if (record.type === "event_msg") {
      if (payload.type === "task_started") {
        if (items.at(-1)?.kind !== "user") turnStart = items.length;
        turnId = payload.turn_id;
        started = time;
      } else if (payload.type === "turn_aborted") {
        turnStart = items.length;
        started = turnId = undefined;
      } else if (payload.type === "task_complete") {
        const raw = Number(payload.duration_ms ?? payload.durationMs ?? (started && time ? time - started : NaN));
        for (let i = turnStart; i < items.length; i++) {
          items[i]!.turnDone = true;
          if (Number.isFinite(raw) && raw >= 0) items[i]!.turnMs = Math.round(raw);
        }
        started = turnId = undefined;
        turnStart = items.length;
      }
      continue;
    }
    if (record.type !== "response_item") continue;
    const at = { ...(time ? { time } : {}), turnId, turnDone: false };
    if (payload.type === "message" && (payload.role === "user" || payload.role === "assistant")) {
      if (payload.role === "user") turnStart = items.length;
      const value = messageText(blocksText(payload.content));
      const media = imageMetadata(payload.role === 'user' ? payload.content : null);
      if (value || media.images) items.push({ id: String(payload.id ?? `${idPrefix}m${items.length}`), kind: payload.role, text: value, messagePhase: payload.phase, ...media, ...at });
    } else if (payload.type === "reasoning") {
      const summary = blocksText(payload.summary);
      if (summary) items.push({ id: String(payload.id ?? `${idPrefix}r${items.length}`), kind: "thinking", text: clip(summary), ...at });
    } else if (payload.type === "function_call" || payload.type === "custom_tool_call") {
      const name = String(payload.name ?? "tool");
      const args = payload.arguments ?? payload.input ?? "";
      const argsText = String(args);
      const id = String(payload.call_id ?? payload.id ?? `t${items.length}`);
      const changes = /apply_patch|patch/i.test(name) ? patchChanges(argsText) : [];
      const item: PreviewItem = {
        id,
        kind: "tool",
        name,
        category: toolCategory(/apply_patch|patch/i.test(name) ? "edit" : name),
        detail: toolDetail(args),
        text: clip(argsText),
        status: "completed",
        ...(changes.length ? { changes } : {}),
        ...at,
      };
      tools.set(id, item);
      items.push(item);
    } else if (payload.type === "function_call_output" || payload.type === "custom_tool_call_output") {
      const id = String(payload.call_id ?? payload.id ?? "");
      const tool = tools.get(id);
      if (tool) {
        const output = clip(blocksText(payload.output ?? payload.content ?? ""));
        if (output) tool.output = output;
        const exitCode = parseExitCode(output);
        if (exitCode !== undefined) {
          tool.exitCode = exitCode;
          tool.status = exitCode === 0 ? "completed" : "error";
        }
        if (time && tool.time && time >= tool.time) tool.durationMs = time - tool.time;
      }
    }
  }
  return items;
}

export function previewCodex(session: HistorySession, limit = 120): PreviewItem[] {
  if (!session.path || !existsSync(session.path)) return [];
  return parseCodexText(readTail(session.path)).slice(-limit);
}

/** Every item in the tail window: the paging source for "load older". */
export function previewCodexAll(session: HistorySession): PreviewItem[] {
  if (!session.path || !existsSync(session.path)) return [];
  return parseCodexText(readTail(session.path));
}

/** One file-offset window of a Codex rollout; older pages pass endOffset = previous window.start. */
export function previewCodexWindow(session: HistorySession, maxBytes = MAX_PREVIEW_BYTES, endOffset = Number.MAX_SAFE_INTEGER, idPrefix = ""): PreviewWindow {
  if (!session.path || !existsSync(session.path)) return { items: [], start: 0, size: 0 };
  const window = readWindow(session.path, maxBytes, endOffset);
  return { items: parseCodexText(window.text, idPrefix), start: window.start, size: window.size };
}

function parsePiText(text: string, idPrefix = ""): PreviewItem[] {
  const items: PreviewItem[] = [];
  const tools = new Map<string, PreviewItem>();
  for (const line of text.split("\n")) {
    if (!line.trim()) continue;
    let entry: any;
    try {
      entry = JSON.parse(line);
    } catch {
      continue;
    }
    if (entry.type !== "message" || !entry.message) continue;
    const role = entry.message.role;
    const time = Date.parse(String(entry.timestamp ?? entry.message.timestamp ?? "")) || undefined;
    const at = time ? { time } : {};
    if (role === "toolResult") {
      const id = String(entry.message.toolCallId ?? entry.message.tool_call_id ?? "");
      const content = blocksText(entry.message.content ?? entry.message.result ?? "");
      const tool = tools.get(id);
      if (tool) {
        if (content) tool.output = clip(content);
        if (entry.message.isError === true) tool.status = "error";
        if (time && tool.time && time >= tool.time) tool.durationMs = time - tool.time;
      } else if (content || entry.message.toolName) {
        items.push({
          id: `${idPrefix}tr-${items.length}`,
          kind: "tool",
          name: String(entry.message.toolName ?? "tool"),
          text: clip(content),
          output: clip(content),
          status: entry.message.isError === true ? "error" : "completed",
          ...at,
        });
      }
      continue;
    }
    if (role !== "user" && role !== "assistant") continue;
    const content = entry.message.content;
    if (Array.isArray(content)) {
      const media = imageMetadata(role === 'user' ? content : null);
      if (media.images) {
        items.push({ id: `${idPrefix}user-${items.length}-0`, kind: 'user', text: clip(blocksText(content)), ...media, ...at });
        continue;
      }
      for (const [index, block] of content.entries()) {
        if (!block || typeof block !== "object") continue;
        if (block.type === "text" && typeof block.text === "string") {
          items.push({ id: `${idPrefix}${role}-${items.length}-${index}`, kind: role as PreviewKind, text: messageText(block.text), ...at });
        } else if (block.type === "thinking" && typeof block.thinking === "string") {
          items.push({ id: `${idPrefix}${role}-${items.length}-${index}`, kind: "thinking", text: clip(block.thinking), ...at });
        } else if (block.type === "toolCall") {
          const name = String(block.name ?? "tool");
          const id = String(block.id ?? `${idPrefix}${role}-${items.length}-${index}`);
          const item: PreviewItem = {
            id,
            kind: "tool",
            name,
            category: toolCategory(name),
            detail: toolDetail(block.arguments),
            text: clip(typeof block.arguments === "string" ? block.arguments : JSON.stringify(block.arguments ?? {})),
            status: "completed",
            ...at,
          };
          tools.set(id, item);
          items.push(item);
        } else if (block.type === "toolResult") {
          const id = String(block.toolCallId ?? "");
          const out = blocksText(block.result ?? block.content ?? "");
          const tool = tools.get(id);
          if (tool) {
            if (out) tool.output = clip(out);
            if (block.isError === true) tool.status = "error";
          } else {
            items.push({
              id: `${idPrefix}tr-${items.length}`,
              kind: "tool",
              name: String(block.toolName ?? "tool"),
              text: clip(out),
              output: clip(out),
              status: block.isError === true ? "error" : "completed",
              ...at,
            });
          }
        }
      }
    } else {
      const value = messageText(blocksText(content));
      if (value) items.push({ id: `${idPrefix}${role}-${items.length}`, kind: role as PreviewKind, text: value, ...at });
    }
  }
  // Derive per-turn duration from user message to the last record before the next user message.
  for (let i = 0; i < items.length; ) {
    if (items[i]!.kind !== "user") { i++; continue; }
    let j = i + 1;
    while (j < items.length && items[j]!.kind !== "user") j++;
    const startTime = items[i]!.time;
    const endTime = items[j - 1]?.time;
    if (startTime && endTime && endTime >= startTime) {
      for (let k = i; k < j; k++) items[k]!.turnMs = endTime - startTime;
    }
    i = j;
  }
  return items;
}

export function previewPi(session: HistorySession, limit = 120): PreviewItem[] {
  if (!session.path || !existsSync(session.path)) return [];
  return parsePiText(readTail(session.path, 2 * 1024 * 1024)).slice(-limit);
}

/** Every item in the tail window: the paging source for "load older". */
export function previewPiAll(session: HistorySession): PreviewItem[] {
  if (!session.path || !existsSync(session.path)) return [];
  return parsePiText(readTail(session.path, 2 * 1024 * 1024));
}

export function previewPiWindow(session: HistorySession, maxBytes = 2 * 1024 * 1024, endOffset = Number.MAX_SAFE_INTEGER, idPrefix = ""): PreviewWindow {
  if (!session.path || !existsSync(session.path)) return { items: [], start: 0, size: 0 };
  const window = readWindow(session.path, maxBytes, endOffset);
  return { items: parsePiText(window.text, idPrefix), start: window.start, size: window.size };
}

/** One block of a Cursor assistant message: text, a thought, or a tool call with its result. */
function cursorBlock(block: any, id: string, results: Map<string, any>): PreviewItem | null {
  if (block?.type === "text" || block?.type === "reasoning") {
    const text = typeof block.text === "string" ? block.text.trim() : "";
    return text ? { id, kind: block.type === "text" ? "assistant" : "thinking", text: clip(text) } : null;
  }
  if (block?.type !== "tool-call" || !block.toolCallId) return null;
  const name = String(block.toolName ?? "tool");
  const args = block.args ?? {};
  const result = results.get(String(block.toolCallId));
  const output = clip(typeof result?.result === "string" ? result.result : blocksText(result?.experimental_content));
  const exitCode = name === "Shell" ? parseExitCode(output.slice(0, 200)) : undefined;
  return {
    id: String(block.toolCallId),
    kind: "tool",
    name,
    category: toolCategory(name),
    detail: toolDetail(args),
    text: clip(typeof args === "string" ? args : typeof args.command === "string" ? args.command : JSON.stringify(args)),
    status: exitCode || output.startsWith("Rejected:") ? "error" : "completed",
    ...(exitCode !== undefined ? { exitCode } : {}),
    ...(output ? { output } : {}),
  };
}

/**
 * Cursor ACP stores message blobs in `store.db` (blobs/meta tables). Only JSON
 * blobs with a role and content are previewable; binary/opaque records are
 * intentionally skipped rather than guessed at.
 */
export function previewCursor(session: HistorySession, limit = 120, home = homedir(), before = ""): PreviewItem[] {
  const path = session.path || join(home, ".cursor", "acp-sessions", session.id, "store.db");
  if (!existsSync(path)) return [];
  let db: DatabaseSync;
  try {
    db = new DatabaseSync(path, { readOnly: true });
  } catch {
    return [];
  }
  const items: PreviewItem[] = []; // newest first
  const results = new Map<string, any>(); // read before their calls, as rows come newest first
  try {
    let from = Number.MAX_SAFE_INTEGER;
    if (before) {
      const row = /^c(\d+)(?:\.\d+)?$/.exec(before);
      // A tool has its call's id, the same one the live stream uses.
      const found = row ? Number(row[1]) : db.prepare(`SELECT rowid FROM blobs WHERE hex(substr(data,1,1)) = '7B'
        AND instr(data, CAST(? AS BLOB)) > 0 ORDER BY rowid LIMIT 1`).get(JSON.stringify(before))?.rowid;
      if (found === undefined) return [];
      from = Number(found);
    }
    const rows = db
      .prepare(`SELECT rowid, data FROM blobs WHERE rowid <= ? AND hex(substr(data,1,1)) = '7B'
                AND length(data) <= 4194304 ORDER BY rowid DESC`)
      .iterate(from);
    for (const row of rows) {
      if (!(row.data instanceof Uint8Array) && typeof row.data !== "string") continue;
      const raw = Buffer.from(row.data);
      if (raw.length === 0 || raw[0] !== 0x7b) continue;
      let value: any;
      try {
        value = JSON.parse(raw.toString("utf8"));
      } catch {
        continue;
      }
      if (value.role === "tool") {
        for (const block of Array.isArray(value.content) ? value.content : []) if (block?.type === "tool-result") results.set(String(block.toolCallId), block);
        continue;
      }
      if (value.role !== "user" && value.role !== "assistant") continue;
      let made: PreviewItem[] = [];
      if (value.role === "user") {
        let text = blocksText(value.content);
        const query = text.match(/<user_query>([\s\S]*?)<\/user_query>/);
        if (query) text = query[1]!.trim();
        else if (text.startsWith("<user_info>") || text.includes("<transcript_location>")) continue;
        const sent = { ...splitImagePaths(text), ...imageMetadata(value.content) };
        if (sent.text || sent.images) made.push({ ...sent, id: `c${row.rowid}`, kind: "user", text: clip(sent.text) });
      } else {
        const blocks = typeof value.content === "string" ? [{ type: "text", text: value.content }] : Array.isArray(value.content) ? value.content : [];
        blocks.forEach((block: any, index: number) => {
          const item = cursorBlock(block, index ? `c${row.rowid}.${index}` : `c${row.rowid}`, results);
          if (item) made.push(item);
        });
      }
      if (before && Number(row.rowid) === from) {
        const at = made.findIndex((item) => item.id === before);
        made = at >= 0 ? made.slice(0, at) : [];
      }
      items.push(...made.reverse());
      if (items.length >= limit) break;
    }
  } catch {
    // An unavailable/opaque store is a metadata-only preview.
  } finally {
    db.close();
  }
  return items.slice(0, limit).reverse();
}

/** Model recorded by the native session. Reads only metadata and a bounded log tail. */
export function readSessionModel(session: HistorySession): string | undefined {
  if (!session.path) return;
  if (session.provider === "cursor") {
    try {
      const db = new DatabaseSync(session.path, { readOnly: true });
      try {
        const value = db.prepare("SELECT value FROM meta WHERE key IN ('0', 'lastUsedModel') LIMIT 1").get()?.value;
        if (typeof value !== "string") return;
        const meta = JSON.parse(/^(?:[a-f0-9]{2})+$/i.test(value) ? Buffer.from(value, "hex").toString("utf8") : value);
        const model = typeof meta === "string" ? meta : meta?.lastUsedModel;
        return typeof model === "string" && model ? model : undefined;
      } finally { db.close(); }
    } catch { return; }
  }
  for (const line of readTail(session.path, 1024 * 1024).trimEnd().split("\n").reverse()) {
    try {
      const entry = JSON.parse(line);
      const model = session.provider === "codex"
        ? entry.type === "turn_context" && entry.payload?.model
        : entry.type === "model_change" ? entry.modelId : entry.type === "message" && entry.message?.role === "assistant" && entry.message.model;
      if (typeof model === "string" && model) return model;
    } catch { /* The bounded tail can begin inside a record. */ }
  }
}

export function readSessionPreview(session: HistorySession, limit = 120, home = homedir()): PreviewItem[] {
  if (session.provider === "codex") return previewCodex(session, limit);
  if (session.provider === "pi") return previewPi(session, limit);
  return previewCursor(session, limit, home);
}
