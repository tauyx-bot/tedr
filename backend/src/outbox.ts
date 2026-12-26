import { randomUUID } from 'node:crypto';
import { mkdir, readFile, rename, stat, unlink, writeFile } from 'node:fs/promises';
import { dirname } from 'node:path';
import { deferredSend, type ControlRequest, type ControlResult } from './controls.ts';
import type { Snapshot } from './server.ts';

type Send = Extract<ControlRequest, { type: 'send' }>;
type Target = Pick<Send, 'machineId' | 'sessionId'>;
type Receipt = Target & { requestId: string; messageId: string };
export type Delivery = 'queued' | 'submitted' | 'unconfirmed' | 'confirmed' | 'failed';
export type OutboxItem = Send & {
    delivery: Delivery;
    error?: string;
    turn?: number;
    messageId?: string;
};
type Row = OutboxItem & { inFlight?: true };
type Options = {
    file: string;
    latest: () => Snapshot;
    control: (request: Send) => Promise<ControlResult>;
    onChange?: (item: OutboxItem) => void;
    onError?: (error: unknown) => void;
};

const maxRows = 1024;
const maxBytes = 16 * 1024 ** 2;
const parallel = 8;
const valid = (s: unknown, limit: number) => typeof s === 'string' && !!s.trim() && s.length <= limit && !s.includes('\0');
const same = (a: Target, b: Target) => a.machineId === b.machineId && a.sessionId === b.sessionId;
function requestOf(r: Send): Send {
    if (r?.type !== 'send' || !valid(r.requestId, 128) || !valid(r.machineId, 256) || !valid(r.sessionId, 512)
        || !r.sessionId.startsWith(r.machineId + '/') || !/^t[a-z0-9]+$/.test(r.sessionId.slice(r.machineId.length + 1))
        || !valid(r.text, 1024 ** 2)) throw new Error('invalid_request');
    const { requestId, machineId, sessionId, text } = r;
    return { type: 'send', requestId, machineId, sessionId, text };
}

function view(row: Row): OutboxItem {
    const { inFlight: _, ...item } = row;
    return item;
}

function ready(r: Target, state: Snapshot) {
    const machines = state.machines.filter(m => m.id === r.machineId);
    const targets = state.sessions.filter(s => s.id === r.sessionId && s.machineId === r.machineId);
    return machines.length === 1 && machines[0].online && targets.length === 1
        && ['idle', 'done', 'error'].includes(targets[0].status) && targets[0].capabilities.includes('send');
}

async function load(file: string): Promise<Row[]> {
    let rows: Row[];
    try {
        if ((await stat(file)).size > maxBytes) throw new Error('outbox_too_large');
        rows = JSON.parse(await readFile(file, 'utf8'));
    } catch (e) {
        if ((e as NodeJS.ErrnoException).code === 'ENOENT') return [];
        throw e;
    }
    if (!Array.isArray(rows) || rows.length > maxRows) throw new Error('invalid_outbox');
    const ids = new Set<string>();
    for (const row of rows) {
        requestOf(row);
        if (ids.has(row.requestId) || !['queued', 'submitted', 'unconfirmed', 'confirmed', 'failed'].includes(row.delivery)
            || (row.inFlight !== undefined && (row.inFlight !== true || row.delivery !== 'queued'))
            || (row.delivery === 'confirmed' && !valid(row.messageId, 512))) throw new Error('invalid_outbox');
        ids.add(row.requestId);
    }
    return rows;
}

async function save(file: string, rows: Row[]) {
    const temp = `${file}.${randomUUID()}.tmp`;
    const json = JSON.stringify(rows);
    if (Buffer.byteLength(json) > maxBytes) throw new Error('outbox_full');
    await mkdir(dirname(file), { recursive: true, mode: 0o700 });
    try {
        await writeFile(temp, json, { flag: 'wx', mode: 0o600, flush: true });
        await rename(temp, file);
    } finally { await unlink(temp).catch(() => {}); }
}

// One owner per backend state directory. Only disk transactions serialize globally;
// no controller promise holds the writer or blocks another terminal.
export async function outbox({ file, latest, control, onChange, onError }: Options) {
    let rows = await load(file);
    if (rows.some(r => r.inFlight)) {
        rows = rows.map(r => r.inFlight ? { ...view(r), delivery: 'unconfirmed', error: 'interrupted' } : r);
        await save(file, rows);
    }
    let closed = false;
    let writer = Promise.resolve();
    const active = new Set<string>();
    const paused = new Set<string>();
    const report = (error: unknown) => onError?.(error);
    function serial<T>(task: () => Promise<T>) {
        const result = writer.then(task);
        writer = result.then(() => {}, () => {});
        return result;
    }
    async function commit(next: Row[], changed: Row, notify = true) {
        await save(file, next);
        rows = next;
        if (notify && !closed) {
            try { onChange?.(view(changed)); } catch (error) { report(error); }
        }
        return view(changed);
    }
    function replace(row: Row, notify = true) {
        return commit(rows.map(old => old.requestId === row.requestId ? row : old), row, notify);
    }

    async function run(r: Row) {
        const request = requestOf(r);
        const claimed = await serial(async () => {
            if (closed || !ready(r, latest())) return false;
            // A crash after this durable boundary must never cause another paste.
            await replace({ ...r, inFlight: true }, false);
            return true;
        });
        if (!claimed || closed) return;
        let result: ControlResult;
        try {
            result = ready(r, latest()) ? await control(request) : { ok: false, error: 'busy' };
        } catch { result = { ok: false, error: 'unconfirmed' }; }
        if (closed) return;
        await serial(async () => {
            if (closed || !rows.find(item => item.requestId === r.requestId)?.inFlight) return;
            if (!result.ok && deferredSend(result.error)) {
                // Proven pre-dispatch refusal. Wait for the next snapshot, not a retry loop.
                paused.add(r.sessionId);
                await replace(r, false);
            } else if (!result.ok) {
                await replace({ ...r, delivery: result.error === 'unconfirmed' ? 'unconfirmed' : 'failed', error: result.error });
            } else if (result.type === 'send') {
                await replace({ ...r, delivery: result.delivery, turn: result.turn });
            } else await replace({ ...r, delivery: 'unconfirmed' });
        });
    }

    function pump() {
        if (closed || active.size >= parallel) return;
        const state = latest();
        for (const row of rows) {
            if (row.delivery !== 'queued' || active.has(row.sessionId) || paused.has(row.sessionId)) continue;
            if (row.inFlight || !ready(row, state)) continue;
            active.add(row.sessionId);
            void run(row).catch(error => {
                // Keep any persisted claim intact on I/O failure. Fail closed until reopened.
                closed = true;
                report(error);
            }).finally(() => {
                active.delete(row.sessionId);
                pump();
            });
            if (active.size === parallel) break;
        }
    }
    function refresh() {
        paused.clear();
        pump();
    }

    async function enqueue(input: Send) {
        const r = requestOf(input);
        return serial(async () => {
            if (closed) throw new Error('outbox_closed');
            const old = rows.find(item => item.requestId === r.requestId);
            if (old) {
                if (!same(old, r) || r.text !== old.text) throw new Error('request_conflict');
                return view(old);
            }
            const row: Row = { ...r, delivery: 'queued' };
            const next = [...rows, row];
            // Reserve space for completion metadata. Never evict pending or unresolved sends.
            let bytes = Buffer.byteLength(JSON.stringify(next));
            while (next.length > maxRows || bytes > maxBytes - 256 * 1024) {
                const index = next.findIndex(item => item.delivery === 'confirmed');
                if (index < 0) throw new Error('outbox_full');
                bytes -= Buffer.byteLength(JSON.stringify(next.splice(index, 1)[0])) + 1;
            }
            const accepted = await commit(next, row);
            pump();
            return accepted;
        });
    }

    // Internal trusted receipts only: the caller must already have correlated this
    // exact request with a recorded user message. Never infer it from text or started.
    function confirm(input: Receipt) {
        const receipt = { ...input };
        return serial(async () => {
            if (closed) throw new Error('outbox_closed');
            const row = rows.find(item => item.requestId === receipt.requestId && same(item, receipt));
            if (!row || !valid(receipt.messageId, 512) || row.delivery === 'failed'
                || (row.delivery === 'queued' && !row.inFlight)) throw new Error('invalid_receipt');
            if (row.messageId === receipt.messageId) return view(row);
            if (row.messageId || rows.some(item => same(item, row) && item.messageId === receipt.messageId))
                throw new Error('receipt_conflict');
            return replace({ ...requestOf(row), delivery: 'confirmed', messageId: receipt.messageId, turn: row.turn });
        });
    }

    return {
        enqueue, refresh, confirm,
        list: (target?: Target) => rows.filter(r => !target || same(r, target)).map(view),
        close() { closed = true; return writer; },
    };
}
