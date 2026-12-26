import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempDisposableSync, writeFileSync, readFileSync, existsSync } from 'node:fs';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { controls } from '../src/controls.ts';
import { snapshot, transport } from '../src/herdr.ts';

const mock = String.raw`
const fs = require('node:fs');
process.stdin.setRawMode(true);
const report = state => process.stdout.write('\x1b]7501;state=' + state + ':app=fixture\x1b\\');
process.stdin.on('data', chunk => {
    fs.appendFileSync('keys', chunk);
    if (chunk.includes(13)) report('working');
    if (chunk.includes(27)) report('idle');
});
fs.writeFileSync('mock.pid', String(process.pid));
let state;
setInterval(() => {
    if (fs.existsSync('exit')) process.exit();
    if (fs.existsSync('state')) {
        const next = fs.readFileSync('state', 'utf8');
        if (next && next !== state) report(state = next);
    }
}, 40);
setTimeout(() => process.exit(), 45000);
`;

async function wait(check: () => boolean | Promise<boolean>) {
    for (let i = 0; i < 60; i++) {
        if (await check()) return;
        await sleep(50);
    }
    assert.fail('Fixture timeout');
}

async function exited(pid: number) {
    assert.ok(Number.isSafeInteger(pid) && pid > 0);
    await wait(() => {
        try { process.kill(pid, 0); return false; }
        catch (e) { return (e as NodeJS.ErrnoException).code === 'ESRCH'; }
    });
}

test('isolated hc: run, put, live guards, exactly one paste and interrupt', async () => {
    const temp = mkdtempDisposableSync(join(import.meta.dirname, '.controls-'));
    const cwd = temp.path;
    const session = 'tedr' + crypto.randomUUID().replaceAll('-', '').slice(0, 20);
    const env = { PATH: process.env.PATH, SystemRoot: process.env.SystemRoot, ComSpec: process.env.ComSpec,
        HOME: cwd, USERPROFILE: cwd, APPDATA: cwd, LOCALAPPDATA: cwd, TEMP: cwd, TMP: cwd, TMPDIR: cwd,
        XDG_STATE_HOME: cwd, XDG_DATA_HOME: cwd, XDG_RUNTIME_DIR: cwd, XDG_CACHE_HOME: cwd, XDG_CONFIG_HOME: cwd,
        HC_SESSION: session };
    const cli = (...args: string[]) => execFileSync('hc', args, { env, cwd, timeout: 8000, windowsHide: true,
        encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
    const rpc = transport(session, env);
    let started = false;
    let corePid, mockPid;
    try {
        writeFileSync(join(cwd, 'mock.cjs'), mock);
        cli('server', 'start');
        started = true;
        corePid = JSON.parse(cli('server', 'status', '--json')).pid;
        const { core } = await rpc('hello', AbortSignal.timeout(5000));
        const list = async () => (await rpc('terminal.list', AbortSignal.timeout(5000))).terminals;
        assert.deepEqual(await list(), []);
        let state = snapshot(core, [], []);
        const control = controls(session, () => state, env);
        const run = { type: 'run' as const, machineId: core.id, requestId: 'run', argv: [process.execPath, 'mock.cjs'], cwd };
        const created = await control(run);
        assert.ok(created.ok && created.type === 'run', JSON.stringify(created));
        assert.deepEqual(await control(run), created);
        await wait(() => existsSync(join(cwd, 'mock.pid')));
        mockPid = Number(readFileSync(join(cwd, 'mock.pid'), 'utf8'));
        state = snapshot(core, [], await list());
        assert.equal(state.sessions.length, 1);
        assert.equal(state.sessions[0].id, created.sessionId);
        const base = { machineId: core.id, sessionId: created.sessionId };
        const send = { ...base, type: 'send' as const, text: 'fixture-input' };
        state.sessions[0].status = 'idle';
        assert.deepEqual(await control({ ...base, type: 'interrupt', requestId: 'unknown' }),
            { ok: false, error: 'confirmation_required' });
        for (const size of [53, 2 * 1024 ** 2 + 7]) {
            const bytes = Buffer.alloc(size, 0xab);
            bytes[size - 1] = 0;
            const put = await control({ ...base, type: 'put', requestId: `put${size}`,
                name: 'test.bin', data: bytes.toString('base64') });
            assert.ok(put.ok && put.type === 'put', JSON.stringify(put));
            assert.equal(put.bytes, size);
            assert.ok(readFileSync(put.path).equals(bytes));
        }
        async function report(status: string) {
            writeFileSync(join(cwd, 'state'), status);
            await wait(async () => (await list())[0]?.status?.state === status);
        }
        await report('blocked');
        assert.deepEqual(await control({ ...send, requestId: 'blocked' }), { ok: false, error: 'blocked' });
        assert.ok(!existsSync(join(cwd, 'keys')));
        await report('idle');
        const request = { ...send, requestId: 'send' };
        const pending = control(request);
        for (let i = 0; i < 1025; i++) {
            await control({ ...send, sessionId: 'missing', requestId: `miss-${i}` });
        }
        const [a, b] = await Promise.all([pending, control(request)]);
        assert.deepEqual(a, b);
        assert.ok(a.ok && a.type === 'send' && a.delivery === 'submitted', JSON.stringify(a));
        assert.deepEqual(await control(request), a);
        assert.deepEqual(await control({ ...request, text: 'other' }), { ok: false, error: 'request_conflict' });
        assert.equal(readFileSync(join(cwd, 'keys'), 'utf8').split(send.text).length, 2);
        const stop = await control({ ...base, type: 'interrupt', requestId: 'stop' });
        assert.ok(stop.ok && stop.type === 'interrupt' && stop.key === 'esc', JSON.stringify(stop));
        await wait(async () => (await list())[0]?.status?.state === 'idle');
    } finally {
        try {
            if (started) {
                try {
                    writeFileSync(join(cwd, 'exit'), '');
                    if (mockPid) await exited(mockPid);
                } finally {
                    cli('server', 'stop');
                    if (corePid) await exited(corePid);
                }
            }
        } finally { temp.remove(); }
    }
});
