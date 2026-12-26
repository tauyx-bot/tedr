import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdir, mkdtemp, realpath, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test, type TestContext } from 'node:test';
import { Binding, localBinding, openCodex, remoteBinding, type Claim } from '../providers/binding.ts';
import { probe } from '../providers/binding-probe.ts';
import { Records, local } from '../providers/records.ts';

const a = '018f0000-0000-4000-8000-000000000001';
const b = '018f0000-0000-4000-8000-000000000002';
const claim: Claim = { machineId: 'm', terminal: 't1', agent: 'codex', sessionId: a, source: 'launch' };
const signal = new AbortController().signal;
const stamp = '2026-01-01T01-02-03';
const file = (id: string) => `rollout-${stamp}-${id}.jsonl`;
const line = (id: string) => JSON.stringify({ type: 'session_meta', payload: { id } }) + '\n';

async function fixture(t: TestContext) {
    const home = await realpath(await mkdtemp(join(tmpdir(), 'tedr binding-')));
    t.after(() => rm(home, { recursive: true, force: true }));
    const codex = join(home, '.codex/sessions/2026/01/01');
    const pi = join(home, '.pi/agent/sessions/--same-project--');
    await Promise.all([mkdir(codex, { recursive: true }), mkdir(pi, { recursive: true })]);
    for (const id of [a, b]) {
        await writeFile(join(codex, file(id)), line(id) + '{"private":"not for transport"}\n');
        await writeFile(join(pi, `${stamp}-000Z_${id}.jsonl`), JSON.stringify({ type: 'session', id }) + '\n');
    }
    return { home, codex, pi, lookup: localBinding('m', home) };
}

test('same directory: concurrent Codex and Pi IDs bind only to their own records', async t => {
    const { lookup } = await fixture(t);
    await Promise.all(([ 'codex', 'pi' ] as const).flatMap(agent => [a, b].map(async (sessionId, i) => {
        const c = { ...claim, agent, sessionId, terminal: agent + i };
        const evidence = await new Binding().select([c, { ...c, source: 'reported' }], lookup);
        assert.ok(evidence);
        assert.equal(evidence.terminal, c.terminal);
        const records = new Records();
        records.select(evidence);
        const first = (await records.next(local))?.rows[0] as { id?: string; payload?: { id: string } };
        assert.equal(first.id ?? first.payload?.id, sessionId);
    })));
    assert.equal(await lookup({ ...claim, machineId: 'other' }, signal), null);
    assert.equal(await lookup({ ...claim, sessionId: '../other' }, signal), null);
});

test('reject wrong, incomplete, oversized, and ambiguous headers without newest-file fallback', async t => {
    const { codex, lookup } = await fixture(t);
    const path = join(codex, file(a));
    for (const data of [line(b), line(a).trim(), ' '.repeat(262144) + line(a), '{bad}\n']) {
        await writeFile(path, data);
        assert.equal(await lookup(claim, signal), null);
    }
    await writeFile(path, line(a));
    await writeFile(join(codex, `rollout-other-${a}.jsonl`), line(a));
    assert.equal(await lookup(claim, signal), null);
});

test('conflicts skip IO and stale completion cannot replace later selection', async () => {
    const binding = new Binding();
    const other = { ...claim, sessionId: b };
    assert.equal(await binding.select([claim, other], async () => assert.fail('ambiguous')), null);
    const gate = Promise.withResolvers<void>();
    const stale = binding.select([claim], async c => { await gate.promise; return { ...c, path: '/old' }; });
    const current = await binding.select([other], async c => ({ ...c, path: '/new' }));
    gate.resolve();
    assert.equal(await stale, null);
    assert.equal(current?.sessionId, b);
});

test('late cancellation cannot clear an already active Records selection', async () => {
    const binding = new Binding();
    const records = new Records();
    const gate = Promise.withResolvers<void>();
    const slow = binding.apply(records, [claim], async c => { await gate.promise; return { ...c, path: '/old' }; });
    await binding.apply(records, [{ ...claim, sessionId: b }], async c => ({ ...c, path: '/new' }));
    gate.resolve();
    await slow;
    const result = await records.next(async evidence => {
        assert.equal(evidence.sessionId, b);
        return { file: '1:2', start: 0, size: 0, bytes: Buffer.alloc(0) };
    });
    assert.ok(result);
});

test('machine.exec uses current machine name; reject disconnect, rename, timeout, malformed or stale response', async () => {
    const machine = { id: 'm', name: 'host', online: true };
    const path = `/Users/test/.codex/sessions/2026/01/01/${file(a)}`;
    const stdout = Buffer.from(JSON.stringify({ id: a, agent: 'codex', path })).toString('base64');
    const ok = { code: 0, truncated: false, timed_out: false, stdout };
    for (const fault of ['none', 'disconnect', 'rename', 'timeout', 'truncated', 'invalid', 'throw']) {
        machine.online = true;
        machine.name = 'host';
        const lookup = remoteBinding(async (method, _, { on, argv }) => {
            assert.equal(method, 'machine.exec');
            assert.equal(on, 'host');
            assert.deepEqual(argv.slice(4, 6), ['codex', a]);
            if (fault === 'disconnect') machine.online = false;
            if (fault === 'rename') machine.name = 'new';
            if (fault === 'throw') throw Error('lost');
            return { ...ok, timed_out: fault === 'timeout', truncated: fault === 'truncated',
                stdout: fault === 'invalid' ? 'invalid' : stdout };
        }, () => [machine]);
        assert.deepEqual(await lookup(claim, signal), fault === 'none' ? { ...claim, path } : null);
    }
});

test('isolated probe runs against temp data only, returns no transcript', async t => {
    const { home, codex } = await fixture(t);
    for (const agent of ['pi', 'codex']) {
        const res = spawnSync(process.platform === 'win32' ? 'python' : 'python3',
            ['-I', '-c', probe, agent, a, '262144'], { windowsHide: true, encoding: 'utf8', cwd: home,
                env: { PATH: process.env.PATH, SystemRoot: process.env.SystemRoot,
                    CODEX_HOME: join(home, '.codex'), PI_CODING_AGENT_DIR: join(home, '.pi/agent') } });
        if ((res.error as NodeJS.ErrnoException)?.code === 'ENOENT') return t.skip('Python not installed');
        assert.equal(res.status, 0, res.stderr);
        const path = agent === 'pi' ? join(home, `.pi/agent/sessions/--same-project--/${stamp}-000Z_${a}.jsonl`)
            : join(codex, file(a));
        assert.deepEqual(JSON.parse(res.stdout), { agent, id: a, path });
    }
});

test('new Codex: only one stable terminal-owned rollout on Linux/macOS; Windows stays terminal', async () => {
    const path = `/tmp/sessions/${file(a)}`;
    const observed = { ...claim, platform: 'linux' as const, noDaemon: true, paths: [path] };
    for (const platform of ['linux', 'darwin'] as const) {
        const evidence = await openCodex(claim, async () => ({ ...observed, platform }), async c => ({ ...c, path }), signal);
        assert.equal(evidence?.source, 'open-file');
        assert.equal(evidence?.sessionId, a);
    }
    for (const bad of [{ platform: 'win32' as const }, { noDaemon: false }, { terminal: 'other' },
        { paths: [path, '/tmp/' + file(b)] }]) {
        let reads = 0;
        assert.equal(await openCodex(claim, async () => ({ ...observed, ...bad }), async () => { reads++; return null; }, signal), null);
        assert.equal(reads, 0);
    }
    let calls = 0;
    assert.equal(await openCodex(claim, async () => ({ ...observed, paths: calls++ ? [] : [path] }),
        async c => ({ ...c, path }), signal), null);
});
