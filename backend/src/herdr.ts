import { spawn } from 'node:child_process';
import { coreEnvironment } from './environment.ts';
import type { Snapshot } from './server.ts';

type Core = { id: string; name: string };
type Machine = Core & { state: string; session?: string | null; why?: string | null };
type Terminal = { address: string; title?: string; name?: string; cwd?: string; argv?: string[]; pid?:number;
    created_ms?:number; status_ms?:number; first_message?:string;
    state: string; status?: { state: string; title?: string } | null };
export type Exec = { stdout: string; code: number; truncated: boolean; timed_out: boolean };
type Results = {
    hello: { core: Core };
    'machine.list': { machines: Machine[] };
    'machine.add': Machine;
    'machine.rm': { removed: string };
    'machine.connect': Machine;
    'machine.rename': Machine;
    'terminal.list': { terminals: Terminal[] };
    'terminal.get': Terminal;
    'events.subscribe': { terminals: Terminal[] };
    'machine.exec': Exec;
};

// Separate streams: a slow machine.exec cannot hold up state or heartbeats.
export function transport(session: string, environment: NodeJS.ProcessEnv = process.env) {
    const env = coreEnvironment(session, environment);
    return function request<K extends keyof Results>(method: K, signal: AbortSignal,
        params: object = {}, changed?: () => void): Promise<Results[K]> {
        return new Promise((resolve, reject) => {
            signal.throwIfAborted();
            const child = spawn('hc', ['connect'], { env, windowsHide: true, stdio: ['pipe', 'pipe', 'ignore'] });
            let buffer = '';
            let closed = false;
            let subscribed = false;
            let timer = setTimeout(fail, 10000);
            function close() {
                closed = true;
                clearTimeout(timer);
                signal.removeEventListener('abort', fail);
                child.kill();
            }
            function fail() {
                if (closed) return;
                close();
                reject(new Error(`hc ${method} unavailable`));
            }
            signal.addEventListener('abort', fail, { once: true });
            child.once('error', fail).once('close', fail);
            child.stdin.on('error', fail);
            child.stdout.on('error', fail).setEncoding('utf8').on('data', chunk => {
                if (closed) return;
                buffer += chunk;
                if (buffer.length > 16 * 1024 ** 2) return fail();
                let end;
                while ((end = buffer.indexOf('\n')) >= 0) {
                    let msg;
                    try { msg = JSON.parse(buffer.slice(0, end)); } catch { return fail(); }
                    buffer = buffer.slice(end + 1);
                    if (!msg || msg.error) return fail();
                    if (!subscribed) {
                        if (msg.id !== 1 || !msg.result) return fail();
                        if (!changed) {
                            close();
                            resolve(msg.result);
                            return;
                        }
                        subscribed = true;
                        clearTimeout(timer);
                        timer = setTimeout(fail, 40000);
                    }
                    timer.refresh();
                    if (msg.method !== 'heartbeat' && msg.params?.type !== 'heartbeat') changed?.();
                }
            });
            child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }) + '\n');
        });
    };
}

export async function reconnectMachine(request: ReturnType<typeof transport>, id: string, signal: AbortSignal) {
    const { machines } = await request('machine.list', signal);
    const matches = machines.filter(m => m.id === id);
    if (!id || matches.length !== 1) throw new Error('Unknown or ambiguous machine');
    const machine = matches[0].name;
    const current = await request('machine.connect', signal, { machine });
    if (current.id !== id) throw new Error('Machine changed during connection');
    return current;
}

export function snapshot(core: Core, remote: Machine[], terminals: Terminal[], previous?: Snapshot): Snapshot {
    if (!core.id) throw new Error('Missing core identity');
    const machines = [{ id: core.id, name: core.name, online: true },
        ...remote.filter(m => m.id).map(m => ({ id: m.id, name: m.name, online: m.state === 'connected' }))];
    const byName = new Map(machines.slice(1).map(m => [m.name, m]));
    const offline = new Set(machines.filter(m => !m.online).map(m => m.id));
    const sessions = previous?.sessions.filter(s => offline.has(s.machineId))
        .map(s => ({ ...s, status: 'unknown', capabilities: [] as string[] })) ?? [];
    for (const t of terminals) {
        const split = t.address.lastIndexOf('/');
        const machine = split < 0 ? machines[0] : byName.get(t.address.slice(0, split));
        if (!machine?.online) continue;
        const terminal = t.address.slice(split + 1);
        const capabilities = t.state==='finished' ? [] : t.status?.state==='blocked' ? ['terminal']
            : ['idle','working','done','error'].includes(t.status?.state ?? '') ? ['terminal','send','interrupt','put']
            : ['terminal','interrupt','put'];
        if (t.state==='live' && /(?:^|[\\/])(?:pi|codex)(?:\.exe|\.cmd|\.ps1)?$/i.test(t.argv?.[0] ?? '')) capabilities.push('timeline');
        const exe=t.argv?.[0]?.split(/[\\/]/).pop()?.replace(/\.(cmd|exe|ps1|bat)$/i,'').toLowerCase();
        const agent=exe==='cursor-agent' || exe==='agent'?'cursor':exe==='codex'||exe==='pi'?exe:'terminal';
        const at=t.status_ms || t.created_ms;
        const time=!at?'':Date.now()-at<60000?'刚刚':new Date(at).toLocaleTimeString('zh-CN',{hour:'2-digit',minute:'2-digit',hour12:false});
        sessions.push({ id: `${machine.id}/${terminal}`, machineId: machine.id,agent,time,
            title: t.status?.title || t.title || t.first_message?.slice(0,100) || t.name || terminal, cwd: t.cwd ?? '',
            status: t.state === 'finished' ? 'finished' : t.status?.state || 'unknown',
            capabilities });
    }
    return { type: 'snapshot', machines, sessions };
}

export function monitor(request: ReturnType<typeof transport>, publish: (value: Snapshot) => void, delay = 500) {
    let last: Snapshot | undefined;
    let active: AbortController;
    let retry: NodeJS.Timeout;
    let backoff = delay;
    function connect() {
        active = new AbortController();
        const { signal } = active;
        let busy = false;
        let dirty = false;
        let pending: NodeJS.Timeout | undefined;
        const poll = setInterval(refresh, 15000);
        function disconnect() {
            if (signal.aborted) return;
            active.abort();
            if (last) {
                last = { type: 'snapshot', machines: last.machines.map(m => ({ ...m, online: false })),
                    sessions: last.sessions.map(s => ({ ...s, status: 'unknown', capabilities: [] })) };
                publish(last);
            }
            retry = setTimeout(connect, backoff);
            backoff = Math.min(backoff * 2, 10000);
        }
        // Re-list serially so duplicate or reordered notifications cannot roll back state.
        async function refresh() {
            if (signal.aborted) return;
            if (busy) { dirty = true; return; }
            busy = true;
            dirty = false;
            try {
                const [{ core }, { machines }, { terminals }] = await Promise.all([
                    request('hello', signal), request('machine.list', signal), request('terminal.list', signal),
                ]);
                if (signal.aborted) return;
                last = snapshot(core, machines, terminals, last);
                publish(last);
                backoff = delay;
            } catch { disconnect(); }
            finally {
                busy = false;
                if (dirty && !signal.aborted) schedule();
            }
        }
        function schedule() {
            if (!pending && !signal.aborted) pending = setTimeout(() => {
                pending = undefined;
                void refresh();
            }, 40);
        }
        signal.addEventListener('abort', () => { clearInterval(poll); clearTimeout(pending); });
        void request('events.subscribe', signal, {}, schedule).then(disconnect, disconnect);
    }
    connect();
    return () => { clearTimeout(retry); active.abort(); };
}
