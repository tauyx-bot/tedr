import test from 'node:test';
import assert from 'node:assert/strict';
import { fork } from 'node:child_process';
import { once } from 'node:events';
import { mkdtempDisposable, readFile } from 'node:fs/promises';
import { connect } from 'node:net';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as sleep } from 'node:timers/promises';

const demo = JSON.parse(await readFile(new URL('../../protocol/demo.json', import.meta.url)));
for (const session of demo.sessions) {
    session.capabilities.push('setting');
    session.writeState = 'writable';
    session.settings = { model: 'fixture', reasoning: ['low', 'medium', 'high'], thinking: 'medium',
        permission: 'read-only', usage: { used: 2000, limit: 128000 } };
}
async function start(t, fixture = 'multi-machine') {
    const home = await mkdtempDisposable(join(import.meta.dirname, '.test-'));
    const token = crypto.randomUUID();
    const child = fork(new URL('./server.mjs', import.meta.url), [], {
        windowsHide: true, env: { TEDR_HOME: home.path, TEDR_FIXTURE: fixture, TEDR_TOKEN: token, TEDR_PORT: '0' },
    });
    t.after(async () => {
        if (child.connected) {
            const exit = once(child, 'exit');
            child.disconnect();
            assert.equal((await exit)[0], 0);
        }
        await home.remove();
    });
    const [{ port }] = await once(child, 'message');
    assert.ok(port > 0);
    async function send(cmd, ...args) {
        const response = once(child, 'message');
        child.send({ cmd, args });
        const [reply] = await response;
        if (!reply.ok) throw new Error(reply.error);
        return reply.data;
    }
    async function open(channel, target = {}) {
        const socket = connect(port, '127.0.0.1');
        const lines = createInterface({ input: socket })[Symbol.asyncIterator]();
        const next = async () => JSON.parse((await lines.next()).value);
        const write = obj => socket.write(JSON.stringify(obj) + '\n');
        write({ type: 'hello', token, version: 2, channel, ...target });
        assert.deepEqual(await next(), { type: 'ready', version: 2 });
        return { next, write, socket };
    }
    return { open, send };
}

test('timeline uses a separate channel and scopes deltas to the selected terminal', {timeout:5000}, async t=>{
    const {open,send}=await start(t,'rich-chat');
    const {next}=await open('timeline',{machineId:'local',sessionId:'t1'});
    const first=await next();
    assert.equal(first.reset,true);
    assert.deepEqual(first.entries.map(e=>e.kind),['user','thinking','tool','result','diff','assistant']);
    await send('inject','message','linux','t1','other');
    await send('inject','stream','local','t1','partial');
    const part=await next();
    assert.equal(part.entries[0].text,'partial');
    await send('inject','stream','local','t1','complete');
    const end=await next();
    assert.equal(part.entries[0].id,end.entries[0].id);
    assert.equal(end.entries[0].text,'complete');
});

test('older pages are bounded and ordered; the client cannot supply offsets', {timeout:5000}, async t=>{
    const {open}=await start(t,'paged-chat');
    const {next,write}=await open('timeline',{machineId:'local',sessionId:'t1'});
    for(const start of [201,101,1]) {
        if(start!==201) write({type:'history'});
        const batch=await next();
        assert.equal(batch.entries.length,100);
        assert.equal(batch.entries[0].id,`row-${start}`);
        assert.equal(batch.entries.at(-1).id,`row-${start+99}`);
        assert.equal(batch.hasMore,start!==1);
        assert.equal(Boolean(batch.prepend),start!==201);
    }
});

test('delay, cancellation, real duplicate and reordered TCP frames', { timeout: 5000 }, async t => {
    const { open, send } = await start(t);
    const { next } = await open();
    assert.deepEqual(await next(), demo);
    await send('fault', 'delay', '80');
    const queued = await send('inject', 'status', 'linux', 't1', 'done');
    assert.equal(queued.pending, 1);
    assert.deepEqual(queued.snapshot, demo);
    assert.equal((await next()).sessions[1].status, 'done');
    await send('inject', 'status', 'idle');
    await send('reset');
    assert.deepEqual(await next(), demo);
    await sleep(120);
    assert.deepEqual((await send('state')).snapshot, demo);
    await send('fault', 'duplicate');
    await send('fault', 'out-of-order');
    const { snapshot } = await send('inject', 'status', 'error');
    for (const expected of [snapshot, demo, snapshot, snapshot]) assert.deepEqual(await next(), expected);
});

test('offline overlay, recovery, invalid command and reconnect', { timeout: 5000 }, async t => {
    const { open, send } = await start(t);
    const { socket, next } = await open();
    await next();
    await send('fault', 'offline', 'linux');
    const stale = await next();
    assert.deepEqual(stale.sessions[0], demo.sessions[0]);
    assert.equal(stale.sessions[1].status, 'unknown');
    assert.equal(stale.machines[1].online, false);
    await send('inject', 'status', 'linux', 't1', 'done');
    await send('fault', 'online', 'linux');
    const live = await next();
    assert.equal(live.sessions[1].status, 'done');
    await assert.rejects(send('fixture', 'missing'), /Unknown fixture/);
    const closed = once(socket, 'close');
    await send('fault', 'disconnect');
    await closed;
    assert.deepEqual(await (await open()).next(), live);
});

test('backend-only data never enters TCP snapshots; drafts persist separately', { timeout: 5000 }, async t => {
    const { open, send } = await start(t, 'same-cwd');
    const { next } = await open();
    const initial = await next();
    assert.equal(initial.sessions.at(-1).cwd, initial.sessions[0].cwd);
    const row = ['local', 't1', '草稿'];
    const save = await open('drafts');
    save.write({ type: 'save', row });
    assert.deepEqual(await save.next(), { rows: [] });
    const prefs=await open('preferences');
    const settings=['desktop','settings',JSON.stringify({font:15,recent:[['local','t1']]})];
    prefs.write({type:'save',row:settings});
    assert.deepEqual(await prefs.next(),{rows:[]});
    const saved=await open('preferences');
    saved.write({type:'load'});
    assert.deepEqual(await saved.next(),{rows:[settings]});
    await send('fixture', 'approval');
    const state = await send('inject', 'message', 'hello');
    assert.equal(state.backendOnly.length, 2);
    assert.deepEqual(await next(), state.snapshot);
    assert.ok(!('backendOnly' in state.snapshot));
    await send('reset');
    const load = await open('drafts');
    load.write({ type: 'load' });
    assert.deepEqual(await load.next(), { rows: [row] });
});
