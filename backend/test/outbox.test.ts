import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempDisposable, readFile, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test, { type TestContext } from 'node:test';
import { setTimeout as sleep } from 'node:timers/promises';
import { controls, type ControlResult } from '../src/controls.ts';
import { snapshot } from '../src/herdr.ts';
import { outbox, type OutboxItem } from '../src/outbox.ts';

const send = (requestId: string, machineId = 'a') => ({ type: 'send' as const, machineId,
    sessionId: `${machineId}/t1`, requestId, text: 'identical input' });
const submitted = { ok: true, type: 'send', delivery: 'submitted', turn: 7, started: true } as const;
const state = () => snapshot({ id: 'a', name: 'fixture' }, [{ id: 'b', name: 'other', state: 'connected' }],
    ['t1', 'other/t1'].map(address => ({ address, state: 'live', status: { state: 'idle' } })));

async function fixture(t: TestContext) {
    const dir = await mkdtempDisposable(join(tmpdir(), 'tedr-outbox-'));
    t.after(() => dir.remove());
    const current = state();
    const changes: OutboxItem[] = [];
    const file = join(dir.path, 'queue.json');
    const open = async (control: Parameters<typeof outbox>[0]['control']) => {
        const box = await outbox({ file, latest: () => current, control, onChange: e => changes.push(e) });
        t.after(() => box.close());
        return box;
    };
    return { current, changes, file, open };
}

async function until(done: () => boolean) {
    for (let i = 0; i < 300; i++) {
        if (done()) return;
        await sleep(10);
    }
    assert.fail('Expected queue transition');
}

test('controls recheck a proven refusal without running hc', async () => {
    const current = state();
    const execute = controls('test-' + crypto.randomUUID(), () => current, { PATH: '' });
    current.sessions[0].status = 'blocked';
    assert.deepEqual(await execute(send('id')), { ok: false, error: 'blocked' });
    current.sessions[0].status = 'working';
    assert.deepEqual(await execute(send('id')), { ok: false, error: 'busy' });
});

test('FIFO per target, independent machines, duplicate ID and conflicting payload', async t => {
    const { open, changes } = await fixture(t);
    const first = Promise.withResolvers<ControlResult>();
    const calls: string[] = [];
    const box = await open(async r => {
        calls.push(r.requestId);
        return r.requestId === 'one' ? first.promise : submitted;
    });
    const a = send('one');
    const [x, y] = await Promise.all([box.enqueue(a), box.enqueue(a)]);
    assert.deepEqual(x, y);
    assert.equal(x.delivery, 'queued');
    await assert.rejects(box.enqueue({ ...a, text: 'different' }), /request_conflict/);
    await assert.rejects(box.enqueue(send('one', 'b')), /request_conflict/);
    await box.enqueue(send('two'));
    await box.enqueue(send('parallel', 'b'));
    await until(() => box.list(send('', 'b'))[0]?.delivery === 'submitted');
    assert.deepEqual(calls, ['one', 'parallel']);
    first.resolve(submitted);
    await until(() => box.list().every(r => r.delivery === 'submitted'));
    assert.deepEqual(calls, ['one', 'parallel', 'two']);
    assert.deepEqual(changes.filter(e => e.requestId === 'one').map(e => e.delivery), ['queued', 'submitted']);
    assert.equal((await box.enqueue(a)).delivery, 'submitted');
    assert.equal(calls.length, 3);
});

test('blocked, offline, working, unknown or missing send capability pause FIFO; live refusal waits for refresh', async t => {
    const { open, current, file } = await fixture(t);
    current.sessions[0].status = 'blocked';
    let calls = 0;
    const box = await open(async () => ++calls === 1 ? { ok: false, error: 'blocked' } : submitted);
    await box.enqueue(send('a'));
    for (const status of ['working', 'unknown', 'blocked']) {
        current.sessions[0].status = status;
        box.refresh();
    }
    current.sessions[0].status = 'idle';
    current.machines[0].online = false;
    box.refresh();
    current.machines[0].online = true;
    current.sessions[0].capabilities = [];
    box.refresh();
    assert.equal(calls, 0);
    current.sessions[0].capabilities = ['send'];
    box.refresh();
    await until(() => calls === 1);
    await sleep(60);
    assert.equal(calls, 1);
    assert.equal(JSON.parse(await readFile(file, 'utf8'))[0].inFlight, undefined);
    box.refresh();
    await until(() => box.list()[0].delivery === 'submitted');
    assert.equal(calls, 2);
});

test('restart keeps queued sends and never retries the persisted in-flight claim or accepts a late completion', async t => {
    const { open, file } = await fixture(t);
    const pending = Promise.withResolvers<ControlResult>();
    const entered = Promise.withResolvers<void>();
    const box = await open(async () => {
        assert.equal(JSON.parse(await readFile(file, 'utf8'))[0].inFlight, true);
        entered.resolve();
        return pending.promise;
    });
    await box.enqueue(send('in-flight'));
    await entered.promise;
    await box.enqueue(send('waiting'));
    await box.close();
    const calls: string[] = [];
    const next = await open(async r => { calls.push(r.requestId); return submitted; });
    assert.deepEqual(next.list().map(r => r.delivery), ['unconfirmed', 'queued']);
    next.refresh();
    pending.resolve(submitted);
    await until(() => next.list()[1].delivery === 'submitted');
    assert.equal((await next.enqueue(send('in-flight'))).delivery, 'unconfirmed');
    await next.close();
    const again = await open(async r => { calls.push(r.requestId); return submitted; });
    again.refresh();
    assert.deepEqual(again.list().map(r => r.delivery), ['unconfirmed', 'submitted']);
    assert.deepEqual(calls, ['waiting']);
});

test('abrupt exit during mock dispatch leaves only the unsent tail eligible on restart', async t => {
    const { file, open } = await fixture(t);
    const module = new URL('../src/outbox.ts', import.meta.url).href;
    const program = `
        import { outbox } from ${JSON.stringify(module)};
        const state = ${JSON.stringify(state())};
        state.sessions[0].status = 'working';
        const queue = await outbox({ file: process.argv[1], latest: () => state,
            control: async r => process.exit(r.requestId === 'first' ? 73 : 74) });
        await queue.enqueue(${JSON.stringify(send('first'))});
        await queue.enqueue(${JSON.stringify(send('tail'))});
        state.sessions[0].status = 'idle';
        queue.refresh();
    `;
    const child = spawnSync(process.execPath, ['--input-type=module', '-e', program, file], {
        env: { SystemRoot: process.env.SystemRoot }, windowsHide: true, timeout: 5000, encoding: 'utf8',
    });
    assert.equal(child.status, 73, child.stderr);
    const calls: string[] = [];
    const box = await open(async r => { calls.push(r.requestId); return submitted; });
    assert.equal((await box.enqueue(send('first'))).delivery, 'unconfirmed');
    box.refresh();
    await until(() => box.list()[1].delivery === 'submitted');
    assert.deepEqual(calls, ['tail']);
});

test('unknown outcomes never replay; receipt must match both target and request and cannot be reused', async t => {
    const { open } = await fixture(t);
    let calls = 0;
    const box = await open(async r => {
        calls++;
        if (r.requestId === 'timeout') throw new Error('lost reply');
        if (r.requestId === 'failed') return { ok: false, error: 'rejected' };
        if (r.requestId === 'unknown') return { ok: false, error: 'unconfirmed' };
        return { ...submitted, delivery: 'unconfirmed', started: null };
    });
    for (const id of ['timeout', 'unknown', 'maybe', 'failed']) await box.enqueue(send(id));
    await until(() => box.list().every(r => r.delivery !== 'queued'));
    assert.deepEqual(box.list().map(r => r.delivery), ['unconfirmed', 'unconfirmed', 'unconfirmed', 'failed']);
    box.refresh();
    await box.enqueue(send('maybe'));
    assert.equal(calls, 4);
    const receipt = { ...send('maybe'), messageId: 'row-1' };
    await assert.rejects(box.confirm({ ...receipt, ...send('maybe', 'b') }), /invalid_receipt/);
    assert.equal((await box.confirm(receipt)).delivery, 'confirmed');
    assert.equal((await box.confirm(receipt)).delivery, 'confirmed');
    await assert.rejects(box.confirm({ ...receipt, requestId: 'timeout' }), /receipt_conflict/);
    assert.equal(box.list()[3].text, send('failed').text);
});

test('trusted receipt can arrive before control returns; corrupt state never triggers a send', async t => {
    const { open, file } = await fixture(t);
    const pending = Promise.withResolvers<ControlResult>();
    let called = false;
    const box = await open(async () => { called = true; return pending.promise; });
    await box.enqueue(send('early'));
    await until(() => called);
    await box.confirm({ ...send('early'), messageId: 'recorded' });
    pending.resolve(submitted);
    await sleep(20);
    assert.equal(box.list()[0].delivery, 'confirmed');
    await box.close();
    await writeFile(file, '[{"inFlight":false}]');
    await assert.rejects(open(async () => assert.fail('must not dispatch')), /invalid_request/);
    assert.equal(await readFile(file, 'utf8'), '[{"inFlight":false}]');
});
