import { lstat, open, opendir, realpath } from 'node:fs/promises';
import { isAbsolute, join, posix } from 'node:path';
import type { Exec } from '../src/herdr.ts';
import type { Snapshot } from '../src/server.ts';
import { associate, type Evidence, type Records } from './records.ts';
import { probe } from './binding-probe.ts';

type Target = Pick<Evidence, 'machineId' | 'terminal'>;
type Agent = 'pi' | 'codex';
export type Claim = Target & { agent: Agent; sessionId: string; source: 'launch' | 'reported' };
export type Lookup = (claim: Claim, signal: AbortSignal) => Promise<Evidence | null>;
type Machine = Snapshot['machines'][number];
type Request = (method: 'machine.exec', signal: AbortSignal,
    params: { on: string; timeout: number; argv: string[] }) => Promise<Exec>;

const validId = /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,127}$/;
const roots = { codex: '.codex/sessions', pi: '.pi/agent/sessions' };
const headerLimit = 256 * 1024;

function valid(c: Claim) {
    return c.machineId.trim() && c.terminal.trim() && (c.agent === 'codex' || c.agent === 'pi')
        && (c.source === 'launch' || c.source === 'reported') && validId.test(c.sessionId);
}

function matches(agent: Agent, id: string, name: string) {
    if (!name.endsWith('.jsonl')) return false;
    if (agent === 'pi') return name.endsWith(`_${id}.jsonl`);
    return name.startsWith('rollout-') && (name.endsWith(`-${id}.jsonl`)
        || name.endsWith(`_${id}.jsonl`) || name.includes(`-${id}_`));
}

async function header(path: string, agent: Agent) {
    const before = await lstat(path, { bigint: true });
    if (!before.isFile()) return null;
    const file = await open(path, 'r');
    try {
        const stat = await file.stat({ bigint: true });
        if (!stat.isFile() || before.dev !== stat.dev || before.ino !== stat.ino) return null;
        const bytes = Buffer.alloc(headerLimit);
        let used = 0;
        while (used < bytes.length) {
            const { bytesRead } = await file.read(bytes, used, Math.min(8192, bytes.length - used), used);
            if (!bytesRead) return null;
            const end = bytes.subarray(0, used + bytesRead).indexOf(10, used);
            if (end >= 0) {
                const row = JSON.parse(bytes.toString('utf8', 0, end));
                if (agent === 'pi') return row?.type === 'session' ? row.id : null;
                return row?.type === 'session_meta' ? row.payload?.id : null;
            }
            used += bytesRead;
        }
        return null;
    } finally { await file.close(); }
}

// The caller supplies the machine's trusted home, never a terminal's cwd.
export function localBinding(machineId: string, home: string, override: Partial<Record<Agent, string>> = {}): Lookup {
    return async (claim, signal) => {
        const c = { ...claim };
        if (!valid(c) || c.machineId !== machineId || !isAbsolute(home)) return null;
        const root = override[c.agent] ?? join(home, roots[c.agent]);
        if (!isAbsolute(root)) return null;
        let found: string | undefined;
        let budget = 100_000;
        async function scan(dir: string, depth: number): Promise<boolean> {
            signal.throwIfAborted();
            for await (const entry of await opendir(dir)) {
                signal.throwIfAborted();
                if (--budget < 0) return false;
                const path = join(dir, entry.name);
                if (entry.isDirectory() && depth > 0) {
                    if (!await scan(path, depth - 1)) return false;
                } else if (matches(c.agent, c.sessionId, entry.name)) {
                    if (found || !entry.isFile()) return false;
                    found = path;
                }
            }
            return true;
        }
        try {
            if (!await scan(await realpath(root), c.agent === 'pi' ? 1 : 3) || !found) return null;
            if (await header(found, c.agent) !== c.sessionId || signal.aborted) return null;
            return { ...c, path: found };
        } catch { return null; }
    };
}

export function remoteBinding(request: Request, machines: () => readonly Machine[]): Lookup {
    return async (claim, signal) => {
        const c = { ...claim };
        if (!valid(c) || signal.aborted) return null;
        const resolve = () => {
            const snapshot = machines();
            const matches = snapshot.filter(m => m.id === c.machineId);
            const m = matches[0];
            return matches.length === 1 && m.online && snapshot.filter(x => x.name === m.name).length === 1
                ? m.name : undefined;
        };
        const on = resolve();
        if (!on) return null;
        try {
            const result = await request('machine.exec', signal, { on, timeout: 6,
                argv: ['python3', '-I', '-c', probe, c.agent, c.sessionId, String(headerLimit)] });
            if (signal.aborted || resolve() !== on || result.code !== 0 || result.truncated || result.timed_out
                || result.stdout.length > 65536) return null;
            const row = JSON.parse(Buffer.from(result.stdout, 'base64').toString('utf8'));
            const path = row?.path;
            if (row?.id !== c.sessionId || row.agent !== c.agent || typeof path !== 'string'
                || !posix.isAbsolute(path) || posix.normalize(path) !== path || /[\x00-\x1f]/.test(path)
                || !matches(c.agent, c.sessionId, posix.basename(path))) return null;
            return { ...c, path };
        } catch { return null; }
    };
}

// Only the terminal owner can establish that these are the current process's files.
// Never pass the shared daemon's handles or a machine-wide list here.
export type OpenFiles = Target & {
    platform: NodeJS.Platform; noDaemon: boolean; paths: readonly string[];
};

export async function openCodex(target: Target, observe: () => Promise<OpenFiles>, lookup: Lookup,
    signal: AbortSignal): Promise<Evidence | null> {
    const { machineId, terminal } = target;
    async function current() {
        const f = await observe();
        if (signal.aborted || f.machineId !== machineId || f.terminal !== terminal || !f.noDaemon
            || !['linux', 'darwin'].includes(f.platform)) return null;
        const paths = new Set(f.paths.filter(p => /^rollout-.*\.jsonl$/.test(posix.basename(p))));
        const [path] = paths;
        if (paths.size !== 1 || !posix.isAbsolute(path)) return null;
        return path;
    }
    try {
        const path = await current();
        if (!path) return null;
        const sessionId = /-([a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12})\.jsonl$/i.exec(posix.basename(path))?.[1];
        if (!sessionId) return null;
        const match = await lookup({ machineId, terminal, agent: 'codex', sessionId, source: 'reported' }, signal);
        if (match?.path !== path || await current() !== path) return null;
        return { ...match, source: 'open-file' };
    } catch { return null; }
}

// One instance per selection. A slow result cannot replace a newer terminal's selection.
export class Binding {
    #active?: AbortController;
    cancel() { this.#active?.abort(); }

    async apply(records: Records, claims: readonly Claim[], lookup: Lookup) {
        records.select(null);
        const pending = this.select(claims, lookup);
        const current = this.#active;
        const evidence = await pending;
        if (current !== this.#active || current?.signal.aborted) return;
        records.select(evidence);
    }

    async select(claims: readonly Claim[], lookup: Lookup): Promise<Evidence | null> {
        this.cancel();
        const { signal } = this.#active = new AbortController();
        const first = claims[0];
        if (!first || claims.some(c => !valid(c) || c.machineId !== first.machineId || c.terminal !== first.terminal
            || c.agent !== first.agent || c.sessionId !== first.sessionId)) return null;
        const expected = { ...first };
        const result = await lookup({ ...expected }, signal);
        if (signal.aborted || !result || result.machineId !== expected.machineId || result.terminal !== expected.terminal
            || result.agent !== expected.agent || result.sessionId !== expected.sessionId) return null;
        return associate(expected.machineId, expected.terminal, [result]);
    }
}
