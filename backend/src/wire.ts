import type { Readable } from 'node:stream';

export const DATA = 0, CLOSE = 2;
const max = 16 << 20;

export function frame(channel: number, kind: number, bytes: Uint8Array) {
    if (bytes.length > max) throw new RangeError('Frame too large');
    const out = Buffer.allocUnsafe(9 + bytes.length);
    out.writeUInt32LE(channel);
    out.writeUInt8(kind, 4);
    out.writeUInt32LE(bytes.length, 5);
    out.set(bytes, 9);
    return out;
}

// Consume exactly the handshake line, retaining any coalesced binary frames.
export async function line(input: Readable) {
    let pending: Buffer = Buffer.alloc(0);
    for await (const chunk of input.iterator({ destroyOnReturn: false })) {
        const end = chunk.indexOf(10);
        pending = Buffer.concat([pending, end < 0 ? chunk : chunk.subarray(0, end)]);
        if (pending.length > 65536) throw new RangeError('Oversized handshake');
        if (end >= 0) {
            if (end + 1 < chunk.length) input.unshift(chunk.subarray(end + 1));
            return JSON.parse(pending.toString());
        }
    }
    throw new Error('Missing handshake');
}

export async function* frames(input: Readable) {
    const header = Buffer.alloc(9);
    let used = 0;
    let body: Buffer | undefined;
    for await (const chunk of input) {
        let i = 0;
        while (i < chunk.length) {
            const target = body ?? header;
            const count = Math.min(chunk.length - i, target.length - used);
            chunk.copy(target, used, i, i + count);
            i += count;
            used += count;
            if (used !== target.length) continue;
            used = 0;
            if (!body) {
                const length = header.readUInt32LE(5);
                if (length > max) throw new RangeError('Oversized frame');
                body = Buffer.allocUnsafe(length);
                if (length) continue;
            }
            yield { channel: header.readUInt32LE(), kind: header[4], bytes: body };
            body = undefined;
        }
    }
    if (used || body) throw new Error('Incomplete frame');
}
