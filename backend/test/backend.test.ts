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
const empty:Snapshot={type:'snapshot',machines:[],sessions:[]};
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
    const changed:Snapshot={...empty,machines:[{id:'local',name:'local',online:true}]};
    publish(changed);
    assert.deepEqual(await next(), changed);
});
