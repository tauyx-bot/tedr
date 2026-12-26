import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempDisposableSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { monitor, transport } from '../src/herdr.ts';
import type { Snapshot } from '../src/server.ts';

const program = String.raw`
const fs = require('node:fs');
fs.writeFileSync('mock.pid', String(process.pid));
let last;
setInterval(() => {
    if (fs.existsSync('exit')) process.exit();
    const state = fs.existsSync('idle') ? 'idle' : 'working';
    if (state !== last) process.stdout.write('\x1b]7501;state=' + state + ':app=fixture\x1b\\');
    last = state;
}, 50);
setTimeout(() => process.exit(), 45000);
`;

async function checkExited(pid: number) {
    assert.ok(Number.isSafeInteger(pid) && pid > 0);
    for (let attempt = 0; attempt < 60; attempt++) {
        try { process.kill(pid, 0); }
        catch (error) {
            if ((error as NodeJS.ErrnoException).code === 'ESRCH') return;
            throw error;
        }
        await sleep(50);
    }
    assert.fail('Test process still running');
}

test('real hc: list, subscribe, reconnect and observe terminal exit', async () => {
    const session = 'tedr' + crypto.randomUUID().replaceAll('-', '').slice(0, 20);
    const temp = mkdtempDisposableSync(join(import.meta.dirname, '.hc-'));
    const cwd = temp.path;
    const env = {
        PATH: process.env.PATH, SystemRoot: process.env.SystemRoot, ComSpec: process.env.ComSpec,
        HOME: cwd, USERPROFILE: cwd, LOCALAPPDATA: cwd, APPDATA: cwd, TMPDIR: cwd, TMP: cwd, TEMP: cwd,
        XDG_STATE_HOME: cwd, XDG_CONFIG_HOME: cwd, XDG_DATA_HOME: cwd, XDG_CACHE_HOME: cwd,
        XDG_RUNTIME_DIR: cwd, HC_SESSION: session,
    };
    const cli = (...args: string[]) => execFileSync('hc', args, {
        cwd, env, windowsHide: true, timeout: 8000, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'],
    });
    const rpc = transport(session, env);
    const cut = new AbortController();
    let subscriptions = 0;
    const request: typeof rpc = (method, signal, params, changed) => {
        if (method === 'events.subscribe' && ++subscriptions === 1)
            signal = AbortSignal.any([signal, cut.signal]);
        return rpc(method, signal, params, changed);
    };
    let current: Snapshot | undefined;
    async function wait(label: string, check: (s: Snapshot) => boolean) {
        const until = Date.now() + 6000;
        while (Date.now() < until) {
            if (current && check(current)) return current;
            await sleep(25);
        }
        assert.fail(`${label}: subscriptions=${subscriptions}, states=${current?.sessions.map(s => s.status)}`);
    }
    let stop: (() => void) | undefined;
    let started = false;
    let corePid: number | undefined;
    try {
        writeFileSync(join(cwd, 'mock.cjs'), program);
        cli('server', 'start');
        started = true;
        corePid = JSON.parse(cli('server', 'status', '--json')).pid;
        assert.ok(corePid);
        const signal = AbortSignal.timeout(8000);
        const { core } = await rpc('hello', signal);
        assert.ok(core.id);
        assert.equal((await rpc('machine.list', signal)).machines.length, 0);
        assert.equal((await rpc('terminal.list', signal)).terminals.length, 0);
        stop = monitor(request, s => { current = s; }, 300);
        await wait('initial', s => s.machines[0]?.id === core.id && !s.sessions.length);
        cli('run', '--bg', '--no-parent', '--no-notify', '--rm', '--cwd', cwd, '--', process.execPath, 'mock.cjs');
        const running = await wait('report', s => s.sessions[0]?.status === 'working');
        const id = running.sessions[0].id;
        assert.equal(running.sessions[0].machineId, core.id);
        cut.abort();
        await wait('offline', s => !s.machines[0].online && s.sessions[0]?.status === 'unknown');
        await wait('reconnected', s => s.machines[0].online && s.sessions[0]?.status === 'working');
        assert.equal(subscriptions, 2);
        writeFileSync(join(cwd, 'idle'), '');
        const idle = await wait('new report', s => s.sessions[0]?.status === 'idle');
        assert.equal(idle.sessions[0].id, id);
        writeFileSync(join(cwd, 'exit'), '');
        await wait('finished', s => s.machines[0].online && !s.sessions.length);
        await checkExited(Number(readFileSync(join(cwd, 'mock.pid'), 'utf8')));
    } finally {
        stop?.();
        try {
            if (started) {
                writeFileSync(join(cwd, 'exit'), '');
                await sleep(250);
                cli('server', 'stop');
                if (corePid) await checkExited(corePid);
            }
        } finally { temp.remove(); }
    }
});
