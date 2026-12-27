import assert from 'node:assert/strict';
import test from 'node:test';
import {CodexAdapter} from '../src/providers/codex.ts';

test('Codex: browse without changing access; rejected full access prevents turn; retry once per connection',async()=>{
    const calls:any[]=[];
    let reject=true;
    const adapter=Object.create(CodexAdapter.prototype) as CodexAdapter;
    Object.assign(adapter,{rpc:{async request(method:string,params:any){
        calls.push({method,params});
        if(method==='thread/settings/update'&&reject)throw Error('policy rejected');
        return {thread:{id:'test'},model:'fixture',turn:{id:'turn'}};
    }}});
    await adapter.openSession('test');
    assert.deepEqual(calls.map(c=>c.method),['thread/resume']);
    await assert.rejects(adapter.send('未发送'),/policy rejected/);
    assert.equal(calls.length,2);
    assert.deepEqual(calls[1].params,{threadId:'test',approvalPolicy:'never',sandboxPolicy:{type:'dangerFullAccess'}});
    reject=false;
    await adapter.send('发送');await adapter.send('继续');
    assert.deepEqual(calls.slice(2).map(c=>c.method),['thread/settings/update','turn/start','turn/start']);
    await adapter.setPermissionMode('plan');
    assert.equal(calls.at(-1).params.collaborationMode.mode,'plan');
    assert(!('sandboxPolicy' in calls.at(-1).params));
    await adapter.openSession();
    assert.equal(calls.at(-1).params.sandbox,'danger-full-access');
    assert.equal(calls.at(-1).params.approvalPolicy,'never');
});
