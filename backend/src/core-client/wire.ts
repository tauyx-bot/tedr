// Framed-mode wire format of herdr-core, protocol generation 1.
// Every frame: [channel u32 LE][kind u8][len u32 LE][payload].

export const FRAME_HEADER = 9;
export const MAX_FRAME_PAYLOAD = 16 * 1024 * 1024;

export const Kind = {
  DATA: 0,
  CREDIT: 1,
  CLOSE: 2,
  RESIZE: 3,
  FOCUS: 4,
  FACTS: 5,
  AUTOMATIC_INPUT: 6,
  SIZE_CONTROL: 7,
} as const;

export type FrameKind = (typeof Kind)[keyof typeof Kind];

export interface Frame {
  channel: number;
  kind: number;
  payload: Buffer;
}

export function encodeFrame(channel: number, kind: number, payload: Uint8Array = Buffer.alloc(0)): Buffer {
  if (!Number.isInteger(channel) || channel < 0 || channel > 0xffffffff) {
    throw new RangeError(`invalid channel: ${channel}`);
  }
  if (payload.byteLength > MAX_FRAME_PAYLOAD) {
    throw new RangeError(`frame payload of ${payload.byteLength} bytes exceeds ${MAX_FRAME_PAYLOAD}`);
  }
  const out = Buffer.allocUnsafe(FRAME_HEADER + payload.byteLength);
  out.writeUInt32LE(channel, 0);
  out.writeUInt8(kind, 4);
  out.writeUInt32LE(payload.byteLength, 5);
  Buffer.from(payload.buffer, payload.byteOffset, payload.byteLength).copy(out, FRAME_HEADER);
  return out;
}

export class FrameParser {
  private pending: Buffer<ArrayBufferLike> = Buffer.alloc(0);

  push(chunk: Buffer): Frame[] {
    if (chunk.length === 0) return [];
    this.pending = this.pending.length === 0 ? chunk : Buffer.concat([this.pending, chunk]);
    const frames: Frame[] = [];
    let offset = 0;
    while (this.pending.length - offset >= FRAME_HEADER) {
      const channel = this.pending.readUInt32LE(offset);
      const kind = this.pending.readUInt8(offset + 4);
      const length = this.pending.readUInt32LE(offset + 5);
      if (length > MAX_FRAME_PAYLOAD) {
        throw new RangeError(`frame of ${length} bytes exceeds ${MAX_FRAME_PAYLOAD}`);
      }
      const end = offset + FRAME_HEADER + length;
      if (end > this.pending.length) break;
      frames.push({
        channel,
        kind,
        payload: Buffer.from(this.pending.subarray(offset + FRAME_HEADER, end)),
      });
      offset = end;
    }
    this.pending = offset === this.pending.length ? Buffer.alloc(0) : this.pending.subarray(offset);
    return frames;
  }

  get bufferedBytes(): number {
    return this.pending.length;
  }
}

export function creditPayload(bytes: number): Buffer {
  if (!Number.isInteger(bytes) || bytes < 0 || bytes > 0xffffffff) {
    throw new RangeError(`invalid credit: ${bytes}`);
  }
  const out = Buffer.allocUnsafe(4);
  out.writeUInt32LE(bytes, 0);
  return out;
}

export function resizePayload(cols: number, rows: number): Buffer {
  const out = Buffer.allocUnsafe(4);
  out.writeUInt16LE(Math.max(0, Math.min(0xffff, Math.trunc(cols))), 0);
  out.writeUInt16LE(Math.max(0, Math.min(0xffff, Math.trunc(rows))), 2);
  return out;
}
