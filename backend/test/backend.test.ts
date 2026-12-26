import test from 'node:test';
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { connect, type AddressInfo } from 'node:net';
import { createInterface } from 'node:readline';
import { appendFile, writeFile, unlink } from 'node:fs/promises';
import { gateway, type Snapshot } from '../src/server.ts';
import { drafts } from '../src/drafts.ts';
import { mkdtempDisposable } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { monitor, snapshot, transport } from '../src/herdr.ts';
import { associate, local, remote, Records, type Evidence } from '../providers/records.ts';

const core = { id: 'a', name: 'local' };
const empty = snapshot(core, [], []);
const hello = { type: 'hello', version: 2, token: 'test' };
test('late failure restores the whole draft before newer edits, scoped by machine', async t=>{
    const dir=await mkdtempDisposable(join(tmpdir(),'tedr-recovery-'));
    t.after(()=>dir.remove());
    const file=join(dir.path,'drafts.json');
    const store=drafts(file);
    await store(['a','t1','new']);
    await store(['b','t1','other']);
    const original='原文'.repeat(1000);
    await store(['a','t1',original],true);
    assert.deepEqual(await drafts(file)(),[['b','t1','other'],['a','t1',original+'\nnew']]);
});
test('loopback NDJSON: rejection, fragmented hello, ready and deduplicated updates', { timeout: 3000 }, async t => {
    assert.throws(() => gateway('', empty));
    const { server, publish } = gateway('test', empty);
    server.listen(0, '127.0.0.1');
    await once(server, 'listening');
    t.after(() => { server.close(); });
    const client = () => {
        const peer = connect((server.address() as AddressInfo).port, '127.0.0.1');
        t.after(() => { peer.destroy(); });
        return peer;
    };
    for (const line of [JSON.stringify({ ...hello, version: 1 }), JSON.stringify({ ...hello, token: '-' }), 'x'.repeat(9000)]) {
        const peer = client();
        peer.write(line + '\n');
        let reply = '';
        for await (const part of peer) reply += part;
        assert.equal(reply, line.includes('"version":1') ? '{"type":"incompatible","version":2}\n' : '');
    }
    const peer = client();
    const lines = createInterface({ input: peer })[Symbol.asyncIterator]();
    const next = async () => JSON.parse((await lines.next()).value);
    peer.write('{');
    await new Promise(resolve => setTimeout(resolve, 10));
    peer.write(JSON.stringify(hello).slice(1) + '\n');
    assert.deepEqual(await next(), { type: 'ready', version: 2 });
    assert.deepEqual(await next(), empty);
    publish(empty);
    const changed = snapshot(core, [], [{ address: 't1', state: 'live' }]);
    publish(changed);
    assert.deepEqual(await next(), changed);
});

test('machine rename preserves identity; offline records stay stale', () => {
    const view = (name: string) => snapshot(core, [{ id: 'b', name, state: 'connected' }], [
        { address: 't1', state: 'live' },
        { address: name + '/t1', state: 'live', status: { state: 'working' } },
    ]);
    assert.deepEqual(view('old').sessions, view('new').sessions);
    assert.deepEqual(view('old').sessions.map(s => s.status), ['unknown', 'working']);
    const lost = snapshot(core, [{ id: 'b', name: 'new', state: 'unreachable' }], [], view('old'));
    assert.equal(lost.sessions[0].id, 'b/t1');
    assert.equal(lost.sessions[0].status, 'unknown');
    assert.throws(() => transport('default'));
});

test('duplicate events coalesce, subscription reconnects and stale calls are ignored', { timeout: 2000 }, async t => {
    let count = 0;
    let drop: () => void;
    const states: Snapshot[] = [];
    const done = Promise.withResolvers<void>();
    const fake = async (method: string, _: AbortSignal, params: object, notify: () => void) => {
        if (method === 'events.subscribe') {
            count++;
            notify(); notify();
            return new Promise<void>(resolve => { drop = resolve; });
        }
        if (method === 'hello') return { core };
        return method === 'machine.list' ? { machines: [] } : { terminals: [] };
    };
    const stop = monitor(fake as ReturnType<typeof transport>, value => {
        states.push(value);
        if (states.length === 1) drop();
        if (states.length === 3) done.resolve();
    }, 5);
    t.after(stop);
    await done.promise;
    assert.equal(count, 2);
    assert.deepEqual(states.map(s => s.machines[0].online), [true, false, true]);
});

const binding: Evidence = { machineId: 'a', terminal: 't1', agent: 'pi', sessionId: 's', source: 'reported', path: 'fixture' };
test('ambiguous evidence and stale reads never cross sessions', async () => {
    assert.equal(associate('a', 't1', [binding, { ...binding, sessionId: 'other' }]), null);
    assert.equal(associate('b', 't1', [binding]), null);
    const reader = new Records();
    reader.select(associate('a', 't1', [binding]));
    const late = reader.next(async () => ({ file: '1', start: 0, size: 2, bytes: Buffer.from('1\n') }));
    reader.select(null);
    assert.equal(await late, null);
});

test('local tail, partial line, corrupt row, retry, truncation', async t => {
    const file = new URL(`./${crypto.randomUUID()}.jsonl`, import.meta.url);
    const header = '{"type":"session","id":"s"}\n';
    await writeFile(file, header + 'x'.repeat(4194304) + '\n1\nbad\n{"n":', { flag: 'wx' });
    t.after(() => unlink(file));
    const reader = new Records();
    reader.select({ ...binding, path: file.pathname.replace(/^\/(?=[A-Z]:)/i, '') });
    assert.deepEqual((await reader.next(local))?.rows, [1]);
    await assert.rejects(reader.next(async () => { throw new Error(); }));
    await appendFile(file, '2}\n');
    assert.deepEqual((await reader.next(local))?.rows, [{ n: 2 }]);
    assert.deepEqual((await reader.next(local))?.rows, []);
    await writeFile(file, header + '3\n');
    assert.deepEqual(await reader.next(local), { reset: true, rows: [JSON.parse(header),3], more: false });
});

test('remote machine.exec uses byte offsets and resets on rotation', async () => {
    const reader = new Records();
    reader.select(binding);
    const replies = ['1:1 0 4\n1\n12', '1:2 0 2\n2\n'];
    const rpc = async (method: string, _: AbortSignal, params: { on: string; argv: string[] }) => {
        assert.equal(method, 'machine.exec');
        assert.equal(params.on, 'box');
        assert.equal(params.argv.at(-2), replies.length === 2 ? '0' : '4');
        assert.equal(params.argv.at(-1), '4194304');
        return { code: 0, timed_out: false, truncated: false, stdout: Buffer.from(replies.shift()!).toString('base64') };
    };
    const read = remote(rpc as ReturnType<typeof transport>, () => [{ ...core, name: 'box', online: true }], new AbortController().signal);
    assert.deepEqual((await reader.next(read))?.rows, [1]);
    assert.deepEqual(await reader.next(read), { reset: true, rows: [2], more: false });
});
