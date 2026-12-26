import test from 'node:test';
import assert from 'node:assert/strict';
import { controls, launchArgs } from '../src/controls.ts';
import { snapshot } from '../src/herdr.ts';

test('new Pi sessions get distinct launch IDs; resume, forks, shell text and other CLIs stay untouched',()=>{
    const a=launchArgs(['pi']);
    const b=launchArgs(['C:\\Tools\\pi.cmd','--model','sample']);
    assert.equal(a[1],'--session-id');
    assert.match(a[2],/^[0-9a-f-]{36}$/);
    assert.notEqual(a[2],b[2]);
    assert.deepEqual(b.slice(3),['--model','sample']);
    for(const argv of [['pi','--continue'],['pi','--session','old'],['pi','--fork=old'],['pi','--no-session'],a,
        ['pwsh','-c','pi'],['codex','resume','old'],['other-pi']]) assert.deepEqual(launchArgs(argv),argv);
});

test('snapshot guards reject before spawning hc', async () => {
    const state = snapshot({ id: 'm', name: 'here' }, [], [{ address: 't1', state: 'live' }]);
    const control = controls('tedr' + crypto.randomUUID().slice(0, 8), () => state, { PATH: '' });
    const base = { machineId: 'm', sessionId: 'm/t1' };
    const send = { ...base, type: 'send' as const, text: 'demo' };
    assert.deepEqual(await control({ ...send, requestId: 'a' }), { ok: false, error: 'unknown_status' });
    assert.deepEqual(await control({ ...base, type: 'interrupt', requestId: 'b' }),
        { ok: false, error: 'confirmation_required' });
    state.sessions[0].status = 'blocked';
    assert.deepEqual(await control({ ...send, requestId: 'c' }), { ok: false, error: 'blocked' });
    assert.deepEqual(await control({ ...base, type: 'interrupt', requestId: 'd', confirmUnknown: true }),
        { ok: false, error: 'blocked' });
    assert.deepEqual(await control({ ...send, requestId: 'e', sessionId: 'other/t1' }),
        { ok: false, error: 'unknown_session' });
    assert.deepEqual(await control({ ...send, requestId: 'f', machineId: 'other' }),
        { ok: false, error: 'unknown_machine' });
    state.machines[0].online = false;
    assert.deepEqual(await control({ ...send, requestId: 'g' }), { ok: false, error: 'offline' });
    assert.deepEqual(await control({ ...base, type: 'put', requestId: 'h', name: '../x', data: '' }),
        { ok: false, error: 'invalid_request' });
    assert.deepEqual(await control({ ...base, type: 'put', requestId: 'i', name: 'x', data: 'A'.repeat(12 << 20) }),
        { ok: false, error: 'too_large' });
});
