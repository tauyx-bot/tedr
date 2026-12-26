import { spawn } from 'node:child_process';
import { coreEnvironment } from './environment.ts';
import { createHash, randomBytes, randomUUID } from 'node:crypto';
import type { Snapshot } from './server.ts';
import { DATA, frame, frames, line } from './wire.ts';

export type ControlRequest = { requestId: string; machineId: string } & (
    | { type: 'run'; argv: string[]; cwd?: string }
    | { type: 'send'; sessionId: string; text: string }
    | { type: 'interrupt'; sessionId: string; confirmUnknown?: boolean }
    | { type: 'put'; sessionId: string; name: string; data: string }
);

type Failure = 'invalid_request' | 'unknown_machine' | 'offline' | 'unknown_session' | 'blocked'
    | 'unknown_status' | 'confirmation_required' | 'busy' | 'request_conflict' | 'too_large'
    | 'unavailable' | 'rejected' | 'unconfirmed' | 'unsupported';
// These outcomes guarantee no input was submitted. A later snapshot can unblock them.
export function deferredSend(reason: Failure) {
    return ['busy', 'blocked', 'offline', 'unknown_status', 'unavailable', 'unknown_machine', 'unknown_session'].includes(reason);
}
export type ControlResult = { ok: false; error: Failure } | { ok: true } & (
    | { type: 'run'; sessionId: string }
    | { type: 'send'; delivery: 'submitted' | 'unconfirmed'; turn: number; started: boolean | null }
    | { type: 'interrupt'; key: string; outcome: string }
    | { type: 'put'; path: string; bytes: number }
);

const MiB = 1024 ** 2;
const terminalId = /^t[a-z0-9]+$/;

// Bind a new interactive Pi to one explicit ID. Existing session choices are never rewritten.
export function launchArgs(argv: string[]) {
    const [program, ...args] = argv;
    if (!/(?:^|[\\/])pi(?:\.exe|\.cmd|\.ps1|\.bat)?$/i.test(program)) return argv;
    if (args.some(a => /^(?:--(?:session(?:-id|-dir)?|resume|continue|fork|no-session|mode|print|help|version|list-models)|-[crphv])(?:=|$)/.test(a))) return argv;
    return [program, '--session-id', randomUUID(), ...args];
}
class Refusal extends Error {
    code: Failure;
    constructor(code: Failure) { super(code); this.code = code; }
}
function refuse(code: Failure): never { throw new Refusal(code); }
function validText(value: unknown, max: number): value is string {
    return typeof value === 'string' && value.length <= max && !!value.trim() && !value.includes('\0');
}

function validate(r: ControlRequest) {
    if (!validText(r?.requestId, 128) || !validText(r.machineId, 256)) refuse('invalid_request');
    if (r.type === 'run') {
        if (!Array.isArray(r.argv) || !r.argv.length || r.argv.length > 128 || !validText(r.argv[0], 8192)
            || !r.argv.every(a => typeof a === 'string' && a.length <= 8192 && !a.includes('\0'))
            || (r.cwd !== undefined && !validText(r.cwd, 8192))) refuse('invalid_request');
        return;
    }
    if (!validText(r.sessionId, 512)) refuse('invalid_request');
    if (r.type === 'send' && validText(r.text, MiB)) return;
    if (r.type === 'interrupt' && (r.confirmUnknown === undefined || typeof r.confirmUnknown === 'boolean')) return;
    if (r.type !== 'put' || !validText(r.name, 255) || /[\\/:\x00-\x1f]/.test(r.name)
        || /[. ]$/.test(r.name) || typeof r.data !== 'string') refuse('invalid_request');
    if (r.data.length > Math.ceil(8 * MiB / 3) * 4) refuse('too_large');
    const bytes = Buffer.from(r.data, 'base64');
    if (bytes.length > 8 * MiB) refuse('too_large');
    if (bytes.toString('base64') !== r.data) refuse('invalid_request');
}

function locate(r: ControlRequest, snapshot: Snapshot) {
    const matches = snapshot.machines.filter(m => m.id === r.machineId);
    if (matches.length !== 1) refuse('unknown_machine');
    if (!matches[0].online) refuse('offline');
    if (r.type === 'run') return undefined;
    const sessions = snapshot.sessions.filter(s => s.machineId === r.machineId && s.id === r.sessionId);
    const id = r.sessionId.slice(r.machineId.length + 1);
    if (sessions.length !== 1 || !terminalId.test(id) || `${r.machineId}/${id}` !== r.sessionId
        || sessions[0].status === 'finished') refuse('unknown_session');
    protect(r, sessions[0].status);
    return id;
}

function protect(r: ControlRequest, status: string) {
    if (status === 'blocked') refuse('blocked');
    const known = ['idle', 'working', 'done', 'error'].includes(status);
    if (r.type === 'interrupt' && !known && !r.confirmUnknown) refuse('confirmation_required');
    if (r.type === 'send') {
        if (!known) refuse('unknown_status');
        if (status === 'working') refuse('busy');
    }
}

// One connection per operation. A transfer belongs to its initiating connection.
function connection(env: NodeJS.ProcessEnv) {
    const child = spawn('hc', ['connect'], { env, windowsHide: true, stdio: ['pipe', 'pipe', 'ignore'] });
    let sequence = 0;
    const reader = frames(child.stdout);
    let ended = false;
    function close() {
        if (ended) return;
        ended = true;
        child.stdout.destroy();
        child.stdin.destroy();
        child.kill();
    }
    child.once('error', close).once('close', close);
    child.stdin.on('error', close);
    child.stdout.on('error', close);
    async function call(method: string, params: object = {}) {
        if (ended) throw new Error('Connection unavailable');
        const timer = setTimeout(close, method === 'terminal.send' ? 75000 : 15000);
        try {
            const hello = method === 'hello';
            const json = JSON.stringify({ jsonrpc: '2.0', id: ++sequence, method,
                params: hello ? { generation: 1, framed: true } : params });
            child.stdin.write(hello ? json + '\n' : frame(0, DATA, Buffer.from(json)));
            let msg;
            if (hello) msg = await line(child.stdout);
            else {
                const next = await reader.next();
                if (next.done || next.value.channel !== 0 || next.value.kind !== DATA) throw new Error('Invalid RPC frame');
                msg = JSON.parse(next.value.bytes.toString());
            }
            if (msg?.id !== sequence) throw new Error('Invalid RPC id');
            if (msg.error) {
                const kind = msg.error.data?.kind;
                if (method === 'terminal.send' && msg.error.code !== -32601 && msg.error.code !== -32602
                    && !['blocked', 'status_mismatch', 'not_found', 'finished', 'machine_unknown', 'config'].includes(kind))
                    refuse('unconfirmed');
                refuse(kind === 'blocked' ? 'blocked' : kind === 'status_mismatch' ? 'busy'
                    : msg.error.code === -32601 ? 'unsupported' : 'rejected');
            }
            if (!msg.result || (hello && !msg.result.framed)) throw new Error('Invalid RPC result');
            return msg.result;
        } finally { clearTimeout(timer); }
    }
    return { call, close };
}

async function upload(call: ReturnType<typeof connection>['call'], terminal: string, name: string, data: string) {
    const content = Buffer.from(data, 'base64');
    if (content.length <= MiB || terminal.includes('/')) return call('terminal.put', { terminal, name, data });
    const transfer = randomBytes(16).toString('hex');
    const begin = await call('terminal.put_begin', { terminal, name, transfer, bytes: content.length });
    try {
        if (begin.transfer !== transfer) refuse('rejected');
        for (let offset = 0; offset < content.length; offset += MiB) {
            const piece = content.subarray(offset, offset + MiB);
            const result = await call('terminal.put_chunk', { transfer, offset, data: piece.toString('base64') });
            if (result.bytes !== offset + piece.length) refuse('rejected');
        }
        return await call('terminal.put_finish', { transfer });
    } catch (error) {
        await call('terminal.put_abort', { transfer }).catch(() => {});
        throw error;
    }
}

export function controls(session: string, machines: () => Snapshot, env: NodeJS.ProcessEnv = process.env) {
    const environment = coreEnvironment(session, env);
    type Entry = { digest: string; result: Promise<ControlResult> };
    const recent = new Map<string, Entry>();
    const pending = new Map<string, Entry>();
    const active = new Set<string>();
    async function execute(r: ControlRequest): Promise<ControlResult> {
        const id = locate(r, machines());
        const { call, close } = connection(environment);
        let dispatched = false;
        try {
            const { core } = await call('hello');
            if (!core?.id || core.id !== machines().machines[0]?.id) refuse('unknown_machine');
            let on: string | undefined;
            if (core.id !== r.machineId) {
                const list: { id: string; state: string; name: string }[] = (await call('machine.list')).machines;
                const found = list.filter(m => m.id === r.machineId);
                if (found.length !== 1 || found[0].state !== 'connected') refuse('offline');
                on = found[0].name;
                if (!on || on.includes('/') || list.filter(m => m.name === on).length !== 1) refuse('unknown_machine');
            }
            const prefix = on ? `${on}/` : '';
            if (r.type === 'run') {
                locate(r, machines());
                dispatched = true;
                const result = await call('terminal.run', { argv: launchArgs(r.argv), cwd: r.cwd, on, no_parent: true, no_notify: true });
                const address = result.address;
                const local = address.startsWith(prefix) ? address.slice(prefix.length) : address;
                if (!terminalId.test(local)) refuse('unconfirmed');
                return { ok: true, type: r.type, sessionId: `${r.machineId}/${local}` };
            }
            const terminal = prefix + id;
            const facts = await call('terminal.get', { terminal });
            if (facts.address !== terminal || facts.state !== 'live') refuse('unknown_session');
            locate(r, machines());
            const status = facts.status?.state ?? 'unknown';
            protect(r, status);
            dispatched = true;
            if (r.type === 'send') {
                const result = await call('terminal.send', { terminal, text: r.text, if: status === 'idle' ? 'idle' : undefined });
                return { ok: true, type: r.type, delivery: result.started === true ? 'submitted' : 'unconfirmed',
                    turn: result.turn, started: result.started ?? null };
            }
            if (r.type === 'interrupt') {
                const result = await call('terminal.interrupt', { terminal, timeout: 3 });
                return { ok: true, type: r.type, key: result.key, outcome: result.outcome };
            }
            const result = await upload(call, terminal, r.name, r.data);
            if (result.bytes !== Buffer.byteLength(r.data, 'base64') || !result.path) refuse('unconfirmed');
            return { ok: true, type: r.type, path: result.path, bytes: result.bytes };
        } catch (error) {
            if (error instanceof Refusal) throw error;
            refuse(dispatched ? 'unconfirmed' : 'unavailable');
        } finally { close(); }
    }

    return async (request: ControlRequest): Promise<ControlResult> => {
        try {
            validate(request);
            const digest = createHash('sha256').update(JSON.stringify(request, Object.keys(request).sort())).digest('hex');
            const old = pending.get(request.requestId) ?? recent.get(request.requestId);
            if (old) return old.digest === digest ? old.result : { ok: false, error: 'request_conflict' };
            if (active.size >= 16) refuse('busy');
            const r = structuredClone(request);
            const key = r.type === 'run' ? `run:${r.requestId}` : `session:${r.sessionId}`;
            if (active.has(key)) refuse('busy');
            active.add(key);
            const result = execute(r).catch((e): ControlResult => ({ ok: false,
                error: e instanceof Refusal ? e.code : 'unavailable' })).then(value => {
                    active.delete(key);
                    if (r.type !== 'send' || value.ok || !deferredSend(value.error))
                        recent.set(r.requestId, pending.get(r.requestId)!);
                    pending.delete(r.requestId);
                    if (recent.size > 1024) recent.delete(recent.keys().next().value!);
                    return value;
                });
            pending.set(r.requestId, { digest, result });
            return result;
        } catch (error) {
            return { ok: false, error: error instanceof Refusal ? error.code : 'invalid_request' };
        }
    };
}
