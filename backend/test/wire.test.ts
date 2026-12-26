import test from 'node:test';
import assert from 'node:assert/strict';
import { Readable } from 'node:stream';
import { CLOSE, DATA, frame, frames } from '../src/wire.ts';

test('fragmented binary headers, raw bytes, close and limits', async () => {
    const raw = Buffer.from([0, 255, 128, 10, 27]);
    const input = Buffer.concat([frame(256, DATA, raw), frame(256, CLOSE, Buffer.alloc(0))]);
    const chunks = Array.from(input, byte => Buffer.from([byte]));
    const result = await Array.fromAsync(frames(Readable.from(chunks)));
    assert.deepEqual(result, [{ channel: 256, kind: DATA, bytes: raw },
        { channel: 256, kind: CLOSE, bytes: Buffer.alloc(0) }]);
    await assert.rejects(Array.fromAsync(frames(Readable.from([input.subarray(0, 10)]))), /Incomplete/);
    input.writeUInt32LE(0xffffffff, 5);
    await assert.rejects(Array.fromAsync(frames(Readable.from([input]))), /Oversized/);
});
