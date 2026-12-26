import test, { type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { appendFile, mkdir, mkdtempDisposable, readFile, readdir, rename, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { setTimeout as sleep } from 'node:timers/promises';
import { watchTimeline, type TimelineEvent, type TimelineOptions } from '../src/timeline.ts';
import { snapshot } from '../src/herdr.ts';

const core = { id: 'home', name: 'Local' };
const row = (v: unknown) => JSON.stringify(v) + '\n';
const header = row({ type: 'session', id: 'one' });
const message = (id: string) => row({ type: 'message', id, message: { role: 'user', content: `body-${id}` } });
const texts = (event: TimelineEvent) => event.entries.map(e => e.text);

async function fixture(t: TestContext) {
    const dir = await mkdtempDisposable(join(tmpdir(), 'tedr-timeline-'));
    t.after(() => dir.remove());
    const folder = join(dir.path, '.pi/agent/sessions/project');
    await mkdir(folder, { recursive: true });
    const path = join(folder, 'date_one.jsonl');
    const state = snapshot(core, [], [{ address: 't1', state: 'live' }]);
    const facts = { address: 't1', state: 'live', argv: ['C:\\bin\\pi.cmd', '--session-id', 'one'] };
    const calls: string[] = [];
    const request = (async (method: string) => {
        calls.push(method);
        if (method === 'hello') return { core };
        if (method === 'terminal.get') return facts;
        throw new Error('Unexpected method');
    }) as TimelineOptions['request'];
    const options = { request, root: dir.path, latest: () => state, machineId: 'home', sessionId: 'home/t1' };
    async function watch(receive: (e: TimelineEvent, stop: () => void) => Promise<void>, overrides: Partial<TimelineOptions> = {}) {
        const controller = new AbortController();
        const deadline = AbortSignal.timeout(6000);
        const events: TimelineEvent[] = [];
        await watchTimeline({ ...options, ...overrides, signal: AbortSignal.any([overrides.signal ?? controller.signal, deadline]),
            emit: async e => { events.push(e); await receive(e, () => controller.abort()); } });
        assert.ok(!deadline.aborted, `timeout: ${events.map(e => e.reason || e.entries.length)}`);
        return events;
    }
    return { root: dir.path, path, state, facts, calls, watch };
}

test('page 5,137 messages across the 4 MiB boundary, then complete a split UTF-8 line', async t => {
    const { path, watch } = await fixture(t);
    const count = 5137;
    const tail = Buffer.from(message('尾'));
    const split = tail.indexOf(Buffer.from('尾')) + 1;
    const rows = Array.from({ length: count }, (_, i) => message(`${i}`).trimEnd() + ' '.repeat(850) + '\n');
    await writeFile(path, header + rows.join(''));
    await appendFile(path, tail.subarray(0, split));
    let more!: () => void;
    const seen: string[] = [];
    const events = await watch(async (e, stop) => {
        assert.equal(e.stale, false);
        if (e.reset || e.prepend) {
            assert.equal(e.reset, seen.length === 0);
            assert.equal(e.entries.length, Math.min(100, count - seen.length));
            seen.unshift(...texts(e));
            assert.equal(e.hasMore, seen.length < count);
            if (e.hasMore) more();
            else await appendFile(path, tail.subarray(split));
        } else {
            assert.deepEqual(texts(e), ['body-尾']);
            stop();
        }
    }, { history: request => { more = request; } });
    assert.equal(events.length, 53);
    assert.deepEqual(seen, rows.map((_, i) => `body-${i}`));
});

for (const mode of ['truncate', 'rotate', 'rewrite', 'other-session']) {
    test(`history request rejects old offsets after ${mode}`, async t => {
        const { path, watch } = await fixture(t);
        const body = Array.from({ length: 150 }, (_, i) => message(String(i))).join('');
        await writeFile(path, header + body);
        let more!: () => void;
        const events = await watch(async (e, stop) => {
            if (e.stale) return stop();
            assert.equal(e.reset, true);
            assert.equal(e.hasMore, true);
            if (mode === 'rotate') await rename(path, path + '.backup');
            const newHeader = mode === 'other-session' ? header.replace('one', 'two') : header;
            await writeFile(path, newHeader + (mode === 'rewrite' ? body.replaceAll('body-', 'newx-') : message('replacement')));
            more();
        }, { history: request => { more = request; } });
        assert.equal(events.length, 2);
        assert.deepEqual(events[1].entries, []);
    });
}

test('separate home, delayed first record and no extra RPCs on idle local polls', async t => {
    const { path, root, watch, calls } = await fixture(t);
    const stateDir = join(root, 'app-state');
    const pending = watch(async (event, stop) => {
        assert.deepEqual(texts(event), ['body-delayed']);
        setTimeout(stop, 1150);
    }, { root: stateDir, home: root });
    await sleep(300);
    await writeFile(path, header + message('delayed'));
    const events = await pending;
    assert.equal(events.length, 1);
    assert.equal(events[0].stale, false);
    assert.equal(calls.filter(m => m === 'terminal.get').length, 1);
    assert.equal((await readdir(join(stateDir, 'timeline-cursors'))).length, 1);
    await assert.rejects(readdir(join(root, 'timeline-cursors')), { code: 'ENOENT' });
});

test('missing first record stops after bounded retries; cancellation interrupts backoff', async t => {
    const { watch, calls } = await fixture(t);
    const events = await watch(async () => {});
    assert.equal(events.length, 1);
    assert.equal(events[0].reason, 'record_not_found');
    assert.equal(calls.length, 2);
    const controller = new AbortController();
    const cancelled = watch(async () => {}, { signal: controller.signal });
    await sleep(60);
    controller.abort();
    assert.deepEqual(await cancelled, []);
});

test('no shell inference, conflicting flags, mismatched machine or terminal, or ambiguous binding', async t => {
    const { facts, watch, calls, path } = await fixture(t);
    const noop = async () => {};
    await writeFile(path, header + message('private'));
    assert.equal((await watch(noop, { machineId: 'other' }))[0].reason, 'unknown_session');
    assert.equal(calls.length, 0);
    for (const argv of [['sh', '-c', 'pi --session-id one'], ['pi', '--session-id', 'one', '--session-id=two'],
        ['codex', 'resume', '--last'], ['pi', '--', '--session-id', 'one'], ['pi', '--session-id=../one']]) {
        facts.argv = argv;
        assert.deepEqual(await watch(noop), [{ type: 'timeline', entries: [], reset: false, stale: true, reason: 'no_agent_session' }]);
    }
    facts.argv = ['pi', '--session-id=one'];
    await writeFile(join(path, '../other_one.jsonl'), header);
    assert.equal((await watch(noop))[0].reason, 'record_not_found');
    facts.address = 't2';
    assert.equal((await watch(noop))[0].reason, 'unknown_session');
});

test('tail page, offline recovery, split line, stable IDs, restart and metadata-only cursor', async t => {
    const { root, path, state, watch } = await fixture(t);
    const records = Array.from({ length: 140 }, (_, i) => message(String(i))).join('');
    await writeFile(path, header + records + message('partial').trimEnd());
    const events = await watch(async (event, stop) => {
        if (event.reset) {
            assert.equal(event.entries.length, 100);
            assert.equal(texts(event)[0], 'body-40');
            state.machines[0].online = false;
        } else if (event.stale) {
            assert.equal(event.reason, 'offline');
            await appendFile(path, '\n' + message('139') + message('new'));
            state.machines[0].online = true;
        } else stop();
    });
    assert.equal(events.length, 3);
    assert.deepEqual(texts(events[2]), ['body-partial', 'body-new']);
    const folder = join(root, 'timeline-cursors');
    const files = await readdir(folder);
    assert.equal(files.length, 1);
    const cursor = await readFile(join(folder, files[0]), 'utf8');
    assert.ok(!cursor.includes('body-'));
    assert.equal(JSON.parse(cursor).checkpoint.offset, (await readFile(path)).length);
    await appendFile(path, message('after'));
    const reopened = await watch(async (_, stop) => stop());
    assert.equal(reopened[0].reset, true);
    assert.deepEqual(texts(reopened[0]).slice(-3), ['body-partial', 'body-new', 'body-after']);
});

test('Codex resume reads the tail after an oversized prefix; never commit rejected emission', async t => {
    const { root, facts, watch } = await fixture(t);
    facts.argv = ['codex.exe', '--no-daemon', 'resume', 'abc'];
    const folder = join(root, '.codex/sessions/2026/01/01');
    await mkdir(folder, { recursive: true });
    const entry = (text: string) => row({ type: 'response_item', payload: { type: 'message', role: 'assistant',
        content: [{ type: 'output_text', text }] } });
    await writeFile(join(folder, 'rollout-date-abc.jsonl'), row({ type: 'session_meta', payload: { id: 'abc' } })
        + entry('old') + 'x'.repeat(4 * 1024 ** 2) + '\n' + entry('tail'));
    await assert.rejects(watch(async () => { throw new Error('socket closed'); }), /socket closed/);
    await assert.rejects(readdir(join(root, 'timeline-cursors')), { code: 'ENOENT' });
    const [event] = await watch(async (_, stop) => stop());
    assert.deepEqual(texts(event), ['tail']);
});

test('rotation marks stale before resetting; launch identity change stops without disclosing new content', async t => {
    const { path, facts, watch } = await fixture(t);
    await writeFile(path, header + message('first'));
    const events = await watch(async e => {
        if (texts(e)[0] === 'body-first') {
            await rename(path, path + '.old');
            await writeFile(path, header + message('second'));
        } else if (texts(e)[0] === 'body-second') {
            facts.argv = ['pi', '--session-id', 'other'];
            await appendFile(path, message('private'));
        }
    });
    assert.deepEqual(events.map(e => [e.reset, e.reason ?? texts(e)[0]]), [
        [true, 'body-first'], [false, 'record_replaced'], [true, 'body-second'], [false, 'association_changed'],
    ]);
});

test('remote simulation resumes after identity verification drops and pages older rows without moving live offset', async t => {
    const { watch } = await fixture(t);
    const peer = { id: 'peer', name: 'box', state: 'connected' };
    const state = snapshot(core, [peer], [{ address: 'box/t1', state: 'live' }]);
    const path = '/mock/date_one.jsonl';
    const initial = header + Array.from({ length: 105 }, (_, i) => message(String(i))).join('');
    let body = initial;
    let drop = false, dropped = false;
    const request = (async (method: string, _: AbortSignal, params: { argv: string[] }) => {
        if (method === 'hello') return { core };
        if (method === 'machine.list') {
            if (drop) {
                drop = false;
                dropped = true;
                throw new Error('Disconnected');
            }
            return { machines: [peer] };
        }
        if (method === 'terminal.get') return { address: 'box/t1', state: 'live', argv: ['pi', '--session-id=one'] };
        let output = JSON.stringify({ agent: 'pi', id: 'one', path });
        if (params.argv.includes(path)) {
            const start = Number(params.argv.at(-2));
            if (!dropped && start === initial.length && body !== initial) drop = true;
            const cap = Number(params.argv.at(-1));
            output = `3:4 ${start} ${body.length} 1\n${body.slice(start, start + cap)}`;
        }
        return { code: 0, stdout: Buffer.from(output).toString('base64') };
    }) as TimelineOptions['request'];
    let more!: () => void;
    const events = await watch(async (e, stop) => {
        if (e.reset) body += message('new');
        else if (e.prepend) stop();
        else if (!e.stale) more();
    }, { machineId: 'peer', sessionId: 'peer/t1', latest: () => state, request, history: cb => { more = cb; } });
    assert.equal(events[1].stale, true);
    assert.deepEqual(texts(events[2]), ['body-new']);
    assert.deepEqual(texts(events[3]), ['body-0', 'body-1', 'body-2', 'body-3', 'body-4']);
    assert.equal(events[3].hasMore, false);
});

test('synthetic remote: same terminal name, stable machine ID, incremental byte offset after network loss', async t => {
    const { watch } = await fixture(t);
    const machine = { id: 'peer', name: 'box', state: 'connected' };
    const state = snapshot(core, [machine], [{ address: 't1', state: 'live' }, { address: 'box/t1', state: 'live' }]);
    const path = '/mock/date_one.jsonl';
    const content = header + message('remote');
    const offsets: number[] = [];
    const addresses: string[] = [];
    const request = (async (method: string, _signal: AbortSignal, params: { on: string; argv: string[]; terminal: string }) => {
        if (method === 'hello') return { core };
        if (method === 'machine.list') return { machines: [machine] };
        if (method === 'terminal.get') {
            addresses.push(params.terminal);
            return { address: params.terminal, state: 'live', argv: ['pi', '--session-id=one'] };
        }
        if (params.on !== 'box' || method !== 'machine.exec') throw new Error('Unexpected target');
        let output = JSON.stringify({ agent: 'pi', id: 'one', path });
        if (params.argv.includes(path)) {
            const start = Number(params.argv.at(-2));
            offsets.push(start);
            if (offsets.length === 2) throw new Error('Simulated loss');
            const bytes = start ? message('later') : content;
            output = `1:1 ${start} ${start + bytes.length} 1\n${bytes}`;
        }
        return { code: 0, stdout: Buffer.from(output).toString('base64'), truncated: false, timed_out: false };
    }) as TimelineOptions['request'];
    const opts = { machineId: 'peer', sessionId: 'peer/t1', latest: () => state, request };
    const events = await watch(async (e, stop) => { if (texts(e)[0] === 'body-later') stop(); }, opts);
    assert.deepEqual(events.map(e => e.reason ?? texts(e)[0]), ['body-remote', 'record_unavailable', 'body-later']);
    assert.deepEqual(offsets, [0, content.length, content.length]);
    assert.deepEqual(addresses, ['box/t1', 'box/t1', 'box/t1']);
    machine.id = 'replacement';
    assert.equal((await watch(async () => {}, opts))[0].reason, 'machine_changed');
    assert.equal(addresses.length, 3);
});
