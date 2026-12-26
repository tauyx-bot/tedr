import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempDisposableSync, mkdirSync, writeFileSync, renameSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Binding, localBinding } from '../providers/binding.ts';
import { Records, local as verifiedLocal } from '../providers/records.ts';

for (const agent of ['codex','pi'] as const) {
    test(`${agent}: replacement between lookup and read does not disclose another transcript`,async t=>{
        const dir=mkdtempDisposableSync(join(tmpdir(),'tedr-bound-'));
        t.after(()=>dir.remove());
        const root=join(dir.path,agent==='pi'?'.pi/agent/sessions/project':'.codex/sessions/2026/12/26');
        mkdirSync(root,{recursive:true});
        const path=join(root,agent==='pi'?'2026-12-26_sid.jsonl':'rollout-2026-12-26-sid.jsonl');
        const put=(id:string)=>writeFileSync(path, JSON.stringify(agent==='pi'?{type:'session',id}:{type:'session_meta',payload:{id}})+'\n'+JSON.stringify({body:id})+'\n');
        put('sid');
        const lookup=new Binding();
        const match=await lookup.select([{agent,sessionId:'sid',machineId:'a',terminal:'t1',source:'launch'}],localBinding('a',dir.path));
        assert.ok(match);
        const reader=new Records();
        reader.select(match);
        assert.deepEqual((await reader.next(verifiedLocal))?.rows.at(-1),{body:'sid'});
        const saved=reader.checkpoint();
        renameSync(path,path+'.old');
        put('other');
        await assert.rejects(reader.next(verifiedLocal),/identity/);
        assert.deepEqual(reader.checkpoint(),saved);
        put('sid');
        assert.equal((await reader.next(verifiedLocal))?.reset,true);
    });
}
