import { test } from 'node:test';
import assert from 'node:assert/strict';
import { connect } from 'node:net';
import { createInterface } from 'node:readline';
import { once } from 'node:events';
import { gateway } from '../backend/src/server.ts';
import demo from './demo.json' with { type: 'json' };
import { drafts } from '../backend/src/drafts.ts';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { mkdtempDisposableSync } from 'node:fs';
import { writeFile, readFile } from 'node:fs/promises';

test('v2 demo: reconnect preserves same-id sessions on different hosts', { timeout: 5000 }, async t => {
  const { server } = gateway('test-only', demo);
  server.listen(0, '127.0.0.1');
  t.after(() => server.close());
  await once(server, 'listening');
  for (let attempt = 0; attempt < 2; ++attempt) {
    const socket = connect(server.address().port, '127.0.0.1');
    t.after(() => socket.destroy());
    const lines = createInterface({ input: socket })[Symbol.asyncIterator]();
    socket.write('{"type":"hello","version":2,"token":"test-only"}\n');
    assert.deepEqual(JSON.parse((await lines.next()).value), { type: 'ready', version: 2 });
    const data = JSON.parse((await lines.next()).value);
    assert.deepEqual(data, demo);
    assert.equal(new Set(data.sessions.filter(s => s.id === 't1').map(s => s.machineId)).size, 2);
    socket.destroy();
  }
});

test('drafts: TCP, concurrent writes, restart, clearing and corrupt data', { timeout: 5000 }, async t => {
  const dir = mkdtempDisposableSync(join(tmpdir(), 'tedr-drafts-'));
  t.after(() => dir.remove());
  const file = join(dir.path, 'drafts.json');
  const { server } = gateway('test-only', demo, drafts(file));
  server.listen(0, '127.0.0.1');
  t.after(() => server.close());
  await once(server, 'listening');
  async function send(row) {
    const socket = connect(server.address().port, '127.0.0.1');
    t.after(() => socket.destroy());
    const lines = createInterface({ input: socket })[Symbol.asyncIterator]();
    socket.write('{"type":"hello","version":2,"token":"test-only","channel":"drafts"}\n');
    assert.equal(JSON.parse((await lines.next()).value).type, 'ready');
    socket.write(JSON.stringify(row ? {type:'save', row} : {type:'load'}) + '\n');
    return JSON.parse((await lines.next()).value);
  }
  const a = ['linux','t1','第一行\n第二行'];
  const b = ['local','t1','独立草稿'];
  await Promise.all([send(a),send(b)]);
  assert.deepEqual((await send()).rows.sort(), [a,b]);
  await send(['local','t1','']);
  assert.deepEqual(await drafts(file)(), [a]);
  await writeFile(file, 'broken');
  assert.equal((await send(b)).error, 'draft_io');
  assert.equal(await readFile(file,'utf8'), 'broken');
});
