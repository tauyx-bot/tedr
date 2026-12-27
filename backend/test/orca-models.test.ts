import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempDisposableSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {HistoryStore} from '../src/storage/history-store.ts';
import {ModelCatalog} from '../src/runtime/model-catalog.ts';
import {readPiRpcModelOptions} from '../src/orca/pi/rpc-model-options.ts';
import {resumeThread} from '../src/orca/codex/codex-structured-thread-open.ts';
import {RpcError} from '../src/providers/jsonrpc.ts';
import {composeModelValue} from '../src/orca/acp/agent-session-option-catalog-gemini-cursor.ts';
import {CURSOR_ACP_DIALECT} from '../src/orca/acp/cursor-dialect.ts';

test('Pi: scoped picks, duplicate names, restart, refresh coalescing and backoff',async()=>{
    const temp=mkdtempDisposableSync(join(tmpdir(),'tedr-catalog-'));
    let store=new HistoryStore(temp.path),now=1,calls=0;
    const create=()=>new ModelCatalog(store,()=>{},()=>now);
    const models=await readPiRpcModelOptions({async request(){return {models:['a','b'].map(provider=>({provider,id:'deepseek',name:'DeepSeek',reasoning:true,thinkingLevelMap:{low:null,max:'max'}}))};}});
    const rows=models.map(m=>({id:m.id,name:m.label,provider:m.id.split('/')[0],reasoning:m.efforts.map(e=>e.value)}));
    assert(!rows[0].reasoning.includes('low'));assert(rows[0].reasoning.includes('max'));
    try{
        let catalog=create();
        catalog.accept('local','pi',rows);
        catalog.pick('local','pi','a/deepseek','high');
        catalog.remember('local','pi','b/deepseek','medium',false);
        catalog.close();store.close();store=new HistoryStore(temp.path);catalog=create();
        const view=()=>catalog.view('local','pi');
        assert.equal(view().model,'a/deepseek');assert.equal(view().thinking,'high');
        assert.equal(view().models[1].name,'DeepSeek (b)');
        assert.equal(catalog.view('other','pi').model,undefined);
        assert.equal(catalog.view('local','cursor').model,undefined);
        const fail=async()=>{calls++;throw Error('offline');};
        await catalog.refresh('local','pi',fail);assert.equal(calls,0);
        now+=6*3600_000;
        await Promise.all([catalog.refresh('local','pi',fail),catalog.refresh('local','pi',fail)]);
        await catalog.refresh('local','pi',fail);assert.equal(calls,1);
        assert(view().failed);assert.equal(view().thinking,'high');
        now+=30_001;await catalog.refresh('local','pi',async()=>rows.slice(1),true);
        assert.equal(view().model,undefined);assert(!view().failed);
        catalog.pick('local','pi','b/deepseek');assert.equal(view().thinking,'medium');
    }finally{store.close();temp.remove();}
});

test('Orca Codex: retry only the same writer once, never replay turns',async()=>{
    let calls=0;
    await assert.rejects(resumeThread({request:async(method,params)=>{
        calls++;assert.equal(method,'thread/resume');assert.deepEqual(params,{threadId:'one',excludeTurns:true});
        throw new RpcError('thread one already has an active writer',-32600);
    }} as any,'one'),/active writer/);
    assert.equal(calls,2);
});

test('Orca Cursor CLI variant mapping and error notices',()=>{
    assert.equal(composeModelValue('gpt-5.3-codex',{effort:'extra-high'}),'gpt-5.3-codex-xhigh');
    assert.equal(composeModelValue('default',{}),'auto');
    const notice=(text:string)=>CURSOR_ACP_DIALECT.notification('session/update',{update:{sessionUpdate:'agent_message_chunk',content:{type:'text',text}}});
    const error='Error: RetriableError: [unavailable] upstream connect error';
    assert.equal(notice('\n\n'+error).failure.failureDetail,error);
    assert.equal(notice('Example: '+error),undefined);
});
