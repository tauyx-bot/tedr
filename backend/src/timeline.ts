import { createHash, randomUUID } from 'node:crypto';
import { lstat, mkdir, readFile, rename, unlink, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { Binding, localBinding, remoteBinding, type Claim } from '../providers/binding.ts';
import { Records, local, remote, type Checkpoint, type Evidence } from '../providers/records.ts';
import { parseRows, type Entry } from '../providers/alma_transcript.ts';
import type { transport } from './herdr.ts';
import type { Snapshot } from './server.ts';

export type TimelineEvent = {
    type: 'timeline'; reset: boolean; entries: Entry[]; stale: boolean; reason?: string;
    prepend?: boolean; hasMore?: boolean;
};
export type TimelineOptions = {
    request: ReturnType<typeof transport>; latest: () => Snapshot;
    machineId: string; sessionId: string; signal: AbortSignal; root: string; home?: string;
    emit: (event: TimelineEvent) => Promise<void>;
    history?: (onRequest: () => void) => void;
};

const page = 100;
const localPoll = 200;
const remotePoll = 1000;
const hash = (v: string) => createHash('sha256').update(v).digest('hex');
const retryDelays = [200, 500, 1000, 1500];

async function stamp(path: string) {
    const stat = await lstat(path, { bigint: true });
    if (!stat.isFile()) throw new Error('Invalid record');
    return `${stat.dev}:${stat.ino}:${stat.size}:${stat.mtimeNs}`;
}

function launch(machineId: string, terminal: string, argv: unknown): Claim | undefined {
    if (!Array.isArray(argv) || !argv.length || !argv.every(a => typeof a === 'string')) return;
    const [exe, ...args] = argv as string[];
    const agent = exe.split(/[\\/]/).pop()?.replace(/\.(exe|cmd|bat|ps1)$/i, '').toLowerCase();
    let sessionId: string | undefined;
    if (agent === 'pi') {
        const ids = args.filter(a => /^--session-id(?:=|$)/.test(a));
        if (ids.length !== 1 || args.some(a => /^(?:--(?:session|resume|continue|fork|no-session|session-dir)|-[cr])(?:=|$)/.test(a))) return;
        const index = args.indexOf(ids[0]);
        if (args.slice(0, index).some(a => !/^--[\w-]+=.+$/.test(a))) return;
        sessionId = ids[0] === '--session-id' ? args[index + 1] : ids[0].slice('--session-id='.length);
    } else if (agent === 'codex') {
        if (args[0] === '--no-daemon') args.shift();
        if (args[0] !== 'resume' || args.some(a => a === '--last' || a === '--fork')) return;
        sessionId = args[1];
    } else return;
    if (!sessionId || !/^[a-zA-Z0-9][a-zA-Z0-9_-]{0,127}$/.test(sessionId)) return;
    return { machineId, terminal, agent, sessionId, source: 'launch' };
}

function route(opts: TimelineOptions) {
    const { machineId, sessionId } = opts;
    const { machines, sessions } = opts.latest();
    const matches = machines.filter(m => m.id === machineId);
    const terminal = sessionId.slice(machineId.length + 1);
    if (!machineId || matches.length !== 1 || !/^t[a-z0-9]+$/.test(terminal)
        || sessionId !== `${machineId}/${terminal}`) return;
    const machine = matches[0];
    const isLocal = machines[0].id === machineId;
    if (!isLocal && (!machine.name || machine.name.includes('/') || machines.filter(m => m.name === machine.name).length !== 1)) return;
    const targets = sessions.filter(s => s.machineId === machineId && s.id === sessionId);
    if (targets.length !== 1 || targets[0].status === 'finished') return;
    return { core: machines[0].id, name: machine.name, online: machine.online && machines[0].online,
        terminal, isLocal, address: isLocal ? terminal : `${machine.name}/${terminal}` };
}

type Route = NonNullable<ReturnType<typeof route>>;
function current(opts: TimelineOptions, expected: Route) {
    const actual = route(opts);
    return !opts.signal.aborted && actual?.online && actual.core === expected.core && actual.address === expected.address;
}

async function verify(opts: TimelineOptions, target: Route) {
    const { request, signal, machineId } = opts;
    const { core } = await request('hello', signal);
    if (core.id !== target.core || !current(opts, target)) return false;
    if (target.isLocal) return true;
    const { machines } = await request('machine.list', signal);
    const matches = machines.filter(m => m.id === machineId || m.name === target.name);
    return matches.length === 1 && matches[0].id === machineId && matches[0].name === target.name
        && matches[0].state === 'connected' && current(opts, target);
}

async function lookup(opts: TimelineOptions, claim: Claim, target: Route) {
    const binding = new Binding();
    const cancel = () => binding.cancel();
    opts.signal.addEventListener('abort', cancel, { once: true });
    try {
        const source = target.isLocal ? localBinding(opts.machineId, opts.home ?? opts.root) :
            remoteBinding(opts.request, () => opts.latest().machines);
        return await binding.select([claim], source);
    } finally { opts.signal.removeEventListener('abort', cancel); }
}

// Persist offsets only. Replay a bounded window before the last committed line so a
// fresh UI gets a tail page, followed by any rows written while it was disconnected.
type Saved = { checkpoint: Checkpoint; start: number };
function journal(root: string, claim: Claim) {
    const dir = join(root, 'timeline-cursors');
    const file = join(dir, hash(JSON.stringify(claim)) + '.json');
    return {
        async load(): Promise<Saved | undefined> {
            try {
                const saved = JSON.parse(await readFile(file, 'utf8'));
                const end = saved.checkpoint.offset;
                if (Number.isSafeInteger(saved.start) && saved.start >= 0 && Number.isSafeInteger(end)
                    && saved.start <= end && end - saved.start <= 4 * 1024 ** 2) return saved;
            } catch { /* Missing or damaged cursor: open the verified tail. */ }
        },
        async save(saved: Saved) {
            await mkdir(dir, { recursive: true, mode: 0o700 });
            const temp = `${file}.${randomUUID()}.tmp`;
            try {
                await writeFile(temp, JSON.stringify(saved), { flag: 'wx', mode: 0o600 });
                await rename(temp, file);
            } finally { await unlink(temp).catch(() => {}); }
        },
    };
}

export async function watchTimeline(opts: TimelineOptions): Promise<void> {
    const { request, signal, machineId, root, emit } = opts;
    const records = new Records();
    const seen = new Map<string, string>();
    let claim: Claim | undefined;
    let bound: Evidence | null = null;
    let saved: Saved | undefined;
    let offsets: number[] = [];
    let stale: string | undefined;
    let first = true;
    let lastStamp: string | undefined;
    let verifiedAt = 0;
    let idleMs = localPoll;
    let historyPending = false;
    let wake: (() => void) | undefined;
    let earlier: Entry[] = [];
    opts.history?.(() => {
        if (signal.aborted || stale) return;
        historyPending = true;
        wake?.();
    });
    async function idle(ms: number) {
        if (historyPending || signal.aborted) return;
        const interrupt = new AbortController();
        wake = () => interrupt.abort();
        try { await sleep(ms, undefined, { signal: AbortSignal.any([signal, interrupt.signal]) }); }
        catch { /* Page request or disconnect. */ }
        finally { wake = undefined; }
    }
    async function warn(reason: string) {
        if (!signal.aborted && stale !== reason) {
            historyPending = false;
            stale = reason;
            await emit({ type: 'timeline', reset: false, entries: [], stale: true, reason });
        }
    }
    const pause = (ms: number) => sleep(ms, undefined, { signal }).catch(() => {});
    while (!signal.aborted) {
        const target = route(opts);
        if (!target) return warn('unknown_session');
        if (!target.online) {
            await warn('offline');
            await pause(500);
            continue;
        }
        // Check for local writes without spawning hc or re-reading the header on every tick.
        let before: string | undefined;
        if (target.isLocal && bound && !stale && !first) {
            before = await stamp(bound.path).catch(() => undefined);
            if (!historyPending && before && before === lastStamp && performance.now() - verifiedAt < 15000) {
                await idle(localPoll);
                continue;
            }
        }
        let next: Claim | undefined;
        let factsCreated: number | undefined;
        try {
            if (!await verify(opts, target)) {
                if (!current(opts, target)) continue;
                return warn('machine_changed');
            }
            const facts = await request('terminal.get', signal, { terminal: target.address });
            if (facts.address !== target.address || facts.state !== 'live') return warn('unknown_session');
            next = launch(machineId, target.terminal, facts.argv);
            factsCreated = facts.created_ms;
            verifiedAt = performance.now();
        } catch {
            await warn('unavailable');
            await pause(750);
            continue;
        }
        if (!current(opts, target)) continue;
        if (!next) return warn('no_agent_session');
        if (claim && (claim.agent !== next.agent || claim.sessionId !== next.sessionId)) return warn('association_changed');
        claim = next;
        const cursor = journal(root, claim);
        if (!bound || stale) {
            let match = await lookup(opts, claim, target);
            if (!bound) {
                for (const delay of retryDelays) {
                    if (match || !current(opts, target)) break;
                    await pause(delay);
                    if (!current(opts, target)) break;
                    match = await lookup(opts, claim, target);
                }
            }
            if (!current(opts, target)) continue;
            if (!match) {
                // Pi creates its JSONL only after the first model response.
                if (!bound && claim.agent === 'pi' && factsCreated && Date.now() - factsCreated < 120000) {
                    await pause(500);
                    continue;
                }
                if (!bound) return warn('record_not_found');
                await warn('record_unavailable');
                await pause(750);
                continue;
            }
            if (!bound || bound.path !== match.path) {
                saved = await cursor.load();
                const resume = saved && { ...saved.checkpoint, offset: saved.start, skip: false };
                records.select(match, resume);
                offsets = [];
                first = true;
            }
            bound = match;
        }
        if (!current(opts, target)) continue;
        const source = target.isLocal ? local : remote(request, () => opts.latest().machines, signal);
        const paging = historyPending && !first;
        const read: typeof local = async (binding, position) => {
            const chunk = await source(binding, position);
            // Verify before Records advances either cursor, including on RPC failure.
            if (!current(opts, target) || (!target.isLocal && (chunk.bytes.length || paging) && !await verify(opts, target)))
                throw new Error('Record source changed');
            return chunk;
        };
        let batch;
        try {
            if (target.isLocal) before ??= await stamp(bound.path);
            batch = await records.next(read);
            if (!batch) return;
        } catch {
            await warn('record_unavailable');
            await pause(750);
            continue;
        }
        if (!first && batch.reset) {
            await warn('record_replaced');
            records.select(bound);
            first = true;
            saved = undefined;
            offsets = [];
            continue;
        }
        const checkpoint = records.checkpoint()!;
        const reset = first || batch.reset;
        if (reset) {
            seen.clear();
            earlier = [];
            historyPending = false;
        }
        const parsed = parseRows(claim.agent, batch.rows, records.positions);
        if (reset && opts.history) earlier = parsed.slice(0, -page);
        const entries: Entry[] = [];
        for (const entry of reset ? parsed.slice(-page) : parsed) {
            const digest = hash(JSON.stringify(entry));
            if (seen.get(entry.id) === digest) continue;
            seen.set(entry.id, digest);
            if (seen.size > 8192) seen.delete(seen.keys().next().value!);
            entries.push(entry);
        }
        if (reset || entries.length || stale) {
            if (!current(opts, target)) return;
            stale = undefined;
            await emit({ type: 'timeline', reset, entries, stale: false,
                ...(reset && { hasMore: earlier.length > 0 || parsed.length > page || records.hasEarlier }) });
        }
        first = false;
        offsets = offsets.concat(records.positions).slice(-page);
        if (!saved || saved.checkpoint.offset !== checkpoint.offset || saved.checkpoint.file !== checkpoint.file) {
            saved = { checkpoint, start: offsets[0] ?? checkpoint.offset };
            await cursor.save(saved);
        }
        lastStamp = batch.more ? undefined : before;
        // Check the live cursor first, including for cached pages. A page callback can
        // replace the file, so every subsequent request goes through validation again.
        if (!reset && paging && !signal.aborted) {
            historyPending = false;
            try {
                while (earlier.length <= page && records.hasEarlier && current(opts, target)) {
                    const block = await records.previous(read);
                    if (!block) break;
                    const older = parseRows(claim.agent, block.rows, block.positions);
                    earlier = older.concat(earlier);
                }
                if (!current(opts, target)) {
                    await warn('unavailable');
                    continue;
                }
            } catch {
                await warn('record_unavailable');
                continue;
            }
            const previous = earlier.splice(-page).filter(entry => !seen.has(entry.id));
            for (const entry of previous) {
                seen.set(entry.id, hash(JSON.stringify(entry)));
                if (seen.size > 8192) seen.delete(seen.keys().next().value!);
            }
            await emit({ type: 'timeline', reset: false, stale: false, prepend: true,
                entries: previous, hasMore: earlier.length > 0 || records.hasEarlier });
        }
        idleMs = target.isLocal ? localPoll : reset || batch.rows.length ? 500 : Math.min(remotePoll, idleMs * 2);
        if (!batch.more) await idle(idleMs);
    }
}
