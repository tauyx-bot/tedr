import { test } from 'node:test';
import assert from 'node:assert/strict';
import { appendFile, mkdir, mkdtempDisposable, writeFile } from 'node:fs/promises';
import { cpus, release, tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { snapshot } from '../src/herdr.ts';
import { watchTimeline, type TimelineOptions } from '../src/timeline.ts';

// Concurrent independent subscriptions, each with an isolated directory. Simulated RPC only.
async function sample(root: string, remote: boolean) {
    const core = { id: 'local', name: 'host' };
    const peer = { id: 'other', name: 'box', state: 'connected' };
    const machineId = remote ? peer.id : core.id;
    const address = remote ? 'box/t1' : 't1';
    const state = snapshot(core, [peer], [{ address, state: 'live' }]);
    const controller = new AbortController();
    const dir = join(root, '.pi/agent/sessions');
    const file = join(dir, 'date_test.jsonl');
    const header = '{"type":"session","id":"test"}\n';
    const row = '{"type":"message","id":"one","message":{"role":"user","content":"ping"}}\n';
    await mkdir(dir, { recursive: true });
    if (!remote) await writeFile(file, header);
    let reads = 0;
    let start = 0;
    let elapsed = 0;
    const request = (async (method: string, _: AbortSignal, params: { argv: string[] }) => {
        if (method === 'hello') return { core };
        if (method === 'machine.list') return { machines: [peer] };
        if (method === 'terminal.get') return { address, state: 'live', argv: ['pi', '--session-id=test'] };
        const path = '/mock/date_test.jsonl';
        let output = JSON.stringify({ path, id: 'test', agent: 'pi' });
        if (params.argv.includes(path)) {
            const pos = Number(params.argv.at(-2));
            const content = header + (start ? row : '');
            output = `1:1 ${pos} ${content.length} 1\n${content.slice(pos)}`;
            // Write just after the third idle check, when backoff is saturated.
            if (++reads === 4) start = performance.now();
        }
        return { code: 0, stdout: Buffer.from(output).toString('base64') };
    }) as TimelineOptions['request'];
    await watchTimeline({ root, request, latest: () => state, machineId, sessionId: `${machineId}/t1`,
        signal: AbortSignal.any([controller.signal, AbortSignal.timeout(15000)]),
        async emit(event) {
            if (event.reset && !remote) {
                start = performance.now();
                await appendFile(file, row);
            } else if (event.entries[0]?.text === 'ping') {
                elapsed = performance.now() - start;
                controller.abort();
            }
        } });
    assert.ok(elapsed > 0);
    return elapsed;
}

test('write-to-emit P95, simulated RPC and temporary local files', async t => {
    const temp = await mkdtempDisposable(join(tmpdir(), 'tedr-latency-'));
    t.after(() => temp.remove());
    t.diagnostic(`${cpus()[0].model}, ${release()}, Node ${process.version}`);
    for (const remote of [false, true]) {
        const samples = await Promise.all(Array.from({ length: 30 }, (_, i) => sample(join(temp.path, `${remote}-${i}`), remote)));
        t.diagnostic(`${remote ? 'mock remote' : 'local'} n=30 P95=${samples.sort((a,b) => a-b)[28].toFixed(1)}ms`);
        await sleep(1);
    }
});
