import { open } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import type { transport } from '../src/herdr.ts';
import type { Snapshot } from '../src/server.ts';

// Reference: Alma 719f797a core-machine.ts. Never infer identity from cwd or mtime.
export type Evidence = {
    machineId: string; terminal: string; agent: string; sessionId: string; path: string;
    source: 'launch' | 'reported' | 'open-file';
};
export function associate(machineId: string, terminal: string, evidence: Evidence[]) {
    const candidates = evidence.filter(e => e.machineId === machineId && e.terminal === terminal
        && ['launch', 'reported', 'open-file'].includes(e.source));
    const first = candidates[0];
    if (!first?.agent || !first.sessionId || !first.path || candidates.some(e =>
        e.agent !== first.agent || e.sessionId !== first.sessionId || e.path !== first.path)) return null;
    return { ...first };
}

const limit = 4 * 1024 ** 2;
type Anchor = { end: number; length: number; digest: string };
type Cursor = { file: string; offset: number; anchor?: Anchor; cap?: number };
const digest = (bytes: Buffer) => createHash('sha256').update(bytes).digest('hex');
type Chunk = { file: string; start: number; size: number; bytes: Buffer; aligned?: boolean };
export type Checkpoint = Cursor & { key: string; skip: boolean };
function identity(e: Evidence) {
    return JSON.stringify([e.machineId, e.terminal, e.agent, e.sessionId, e.path]);
}
type Read = (binding: Evidence, cursor?: Cursor) => Promise<Chunk>;

export const local: Read = async ({ path, agent, sessionId }, cursor) => {
    const handle = await open(path, 'r');
    try {
        const stat = await handle.stat({ bigint: true });
        if (!stat.isFile()) throw new Error('Not a regular record');
        const head = Buffer.allocUnsafe(Math.min(Number(stat.size), 256 * 1024));
        let used = 0, end = -1;
        while (used < head.length && end < 0) {
            const { bytesRead } = await handle.read(head, used, Math.min(4096, head.length - used), used);
            if (!bytesRead) break;
            end = head.subarray(0, used + bytesRead).indexOf(10, used);
            used += bytesRead;
        }
        if (end < 0) throw new Error('Missing record identity');
        const row = JSON.parse(head.toString('utf8',0,end));
        const id = agent === 'pi' && row?.type === 'session' ? row.id
            : agent === 'codex' && row?.type === 'session_meta' ? row.payload?.id : null;
        if (!id || id !== sessionId) throw new Error('Unexpected record identity');
        const file = `${stat.dev}:${stat.ino}`;
        const size = Number(stat.size);
        let valid = cursor?.file === file && cursor.offset <= size;
        const anchor = cursor?.anchor;
        if (valid && anchor) {
            const check = Buffer.alloc(anchor.length);
            const { bytesRead } = await handle.read(check, 0, check.length, anchor.end - anchor.length);
            valid = bytesRead === check.length && digest(check) === anchor.digest;
        }
        const start = valid && cursor ? cursor.offset
            : cursor ? 0 : Math.max(0, size - limit);
        if (cursor?.cap && !valid) throw new Error('History changed');
        const previous = Buffer.alloc(1);
        if (start && (!cursor || cursor.cap)) await handle.read(previous, 0, 1, start - 1);
        const bytes = Buffer.alloc(Math.min(size - start, cursor?.cap ?? limit, limit));
        const { bytesRead } = await handle.read(bytes, 0, bytes.length, start);
        return { file, start, size, aligned: previous[0] === 10, bytes: bytes.subarray(0, bytesRead) };
    } finally { await handle.close(); }
};

// Raw bytes after the header: machine.exec already base64-encodes stdout.
const script = `import os,sys,stat,json,hashlib
agent,session,path,guard,old,pos,cap=sys.argv[1:]
with open(path,'rb') as f:
 s=os.fstat(f.fileno())
 if not stat.S_ISREG(s.st_mode): raise ValueError()
 head=f.readline(262144)
 if not head.endswith(bytes([10])): raise ValueError()
 row=json.loads(head)
 actual=row.get('id') if agent=='pi' and row.get('type')=='session' else row.get('payload',{}).get('id') if agent=='codex' and row.get('type')=='session_meta' else None
 if not actual or actual!=session: raise ValueError()
 key=str(s.st_dev)+':'+str(s.st_ino)
 n=s.st_size
 valid=old==key and int(pos)<=n
 anchor,back=json.loads(guard)
 if valid and anchor:
  f.seek(anchor['end']-anchor['length'])
  valid=hashlib.sha256(f.read(anchor['length'])).hexdigest()==anchor['digest']
 if back and not valid: raise ValueError()
 start=int(pos) if valid else (0 if old else max(0,n-int(cap)))
 aligned=0
 if start and (not old or back):
  f.seek(start-1)
  aligned=int(f.read(1)==bytes([10]))
 f.seek(start)
 sys.stdout.buffer.write(('%s %d %d %d\\n'%(key,start,n,aligned)).encode()+f.read(min(int(cap),n-start)))`;

export function remote(request: ReturnType<typeof transport>, machines: () => Snapshot['machines'],
    signal: AbortSignal): Read {
    return async ({ machineId, path, agent, sessionId }, cursor) => {
        const resolve = () => machines().find(m => m.id === machineId && m.online)?.name;
        const on = resolve();
        if (!on) throw new Error('Machine unavailable');
        const result = await request('machine.exec', signal, { on, timeout: 6,
            argv: ['python3', '-I', '-c', script, agent, sessionId, path, JSON.stringify([cursor?.anchor, !!cursor?.cap]),
                cursor?.file ?? '', String(cursor?.offset ?? 0), String(cursor?.cap ?? limit)] });
        if (result.code !== 0 || result.timed_out || result.truncated || resolve() !== on)
            throw new Error('Record unavailable');
        const raw = Buffer.from(result.stdout, 'base64');
        const end = raw.indexOf(10);
        const header = /^(\d+:\d+) (\d+) (\d+)(?: ([01]))?$/.exec(raw.toString('ascii', 0, end));
        if (!header || end < 0) throw new Error('Invalid record header');
        return { file: header[1], start: Number(header[2]), size: Number(header[3]), aligned: header[4] === '1', bytes: raw.subarray(end + 1) };
    };
}

export class Records {
    #binding: Evidence | null = null;
    #cursor?: Cursor;
    #partial: Buffer = Buffer.alloc(0);
    #skip = false;
    #generation = 0;
    #before = 0;
    get hasEarlier() { return this.#before > 0; }
    positions: number[] = [];
    checkpoint(): Checkpoint | undefined {
        if (!this.#cursor || !this.#binding) return;
        return { key: identity(this.#binding), file: this.#cursor.file,
            offset: this.#cursor.offset - this.#partial.length, skip: this.#skip };
    }
    select(binding: ReturnType<typeof associate>, saved?: Checkpoint) {
        this.#generation++;
        this.#binding = binding && { ...binding };
        this.#cursor = undefined;
        this.#before = 0;
        this.#partial = Buffer.alloc(0);
        this.#skip = false;
        this.positions = [];
        if (binding && saved && saved.key === identity(binding) && Number.isSafeInteger(saved.offset)
            && saved.offset >= 0 && typeof saved.file === 'string' && typeof saved.skip === 'boolean') {
            this.#cursor = { file: saved.file, offset: saved.offset };
            this.#before = saved.offset;
            this.#skip = saved.skip;
        }
    }
    // Read backwards to a known line boundary. Never advance the live cursor or its partial line.
    async previous(read: Read) {
        const cursor = this.#cursor;
        const binding = this.#binding;
        if (!binding || !cursor || !this.#before) return null;
        const generation = this.#generation;
        const end = this.#before;
        for (let window = 128 * 1024; ; window = Math.min(limit, window * 2)) {
            const offset = Math.max(0, end - window);
            const chunk = await read(binding, { ...cursor, offset, cap: end - offset });
            if (this.#generation !== generation || end !== this.#before) return null;
            if (chunk.file !== cursor.file || chunk.size < cursor.offset || chunk.start !== offset
                || chunk.bytes.length !== end - offset) throw new Error('Invalid history range');
            const { bytes } = chunk;
            const edge = !offset || chunk.aligned ? 0 : bytes.indexOf(10) + 1;
            if (offset && !chunk.aligned && (!edge || edge === bytes.length)) {
                if (window < limit) continue;
                // A line longer than the reader limit is never parsed as a suffix.
                this.#before = offset;
                return { rows: [], positions: [] };
            }
            const rows: unknown[] = [], positions: number[] = [];
            for (let pos = edge; pos < bytes.length;) {
                const nl = bytes.indexOf(10, pos);
                if (nl === -1) break;
                try {
                    rows.push(JSON.parse(bytes.toString('utf8', pos, nl)));
                    positions.push(offset + pos);
                } catch { /* Ignore malformed complete lines. */ }
                pos = nl + 1;
            }
            this.#before = offset + edge;
            return { rows, positions };
        }
    }
    async next(read: Read) {
        if (!this.#binding) return null;
        const generation = ++this.#generation;
        const cursor = this.#cursor;
        const { file, start, size, bytes, aligned } = await read(this.#binding, cursor);
        if (generation !== this.#generation) return null;
        if (!Number.isSafeInteger(start) || !Number.isSafeInteger(size) || start < 0 || bytes.length > limit || start + bytes.length > size) throw new Error('Invalid record range');
        const reset = !cursor || cursor.file !== file || cursor.offset !== start;
        if (reset) this.#before = start && !aligned ? start + bytes.indexOf(10) + 1 : start;
        let skip = reset ? start > 0 && !aligned : this.#skip;
        this.positions = [];
        const base = start - (reset ? 0 : this.#partial.length);
        const data = reset ? bytes : Buffer.concat([this.#partial, bytes]);
        const rows: unknown[] = [];
        let pos = 0;
        let end;
        while ((end = data.indexOf(10, pos)) >= 0) {
            if (!skip && end > pos) {
                try {
                    rows.push(JSON.parse(data.toString('utf8', pos, end)));
                    this.positions.push(base + pos);
                }
                catch { /* Isolate corrupt lines. */ }
            }
            skip = false;
            pos = end + 1;
        }
        this.#skip = skip || data.length - pos > limit;
        this.#partial = this.#skip ? Buffer.alloc(0) : Buffer.from(data.subarray(pos));
        const offset = start + bytes.length;
        const tail = bytes.subarray(-128);
        const anchor = tail.length ? { end: offset, length: tail.length, digest: digest(tail) } : cursor?.anchor;
        this.#cursor = { file, offset, anchor };
        return { reset, rows, more: this.#cursor.offset < size };
    }
}
