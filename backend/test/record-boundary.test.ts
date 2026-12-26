import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Records, type Evidence } from '../providers/records.ts';

const binding: Evidence = { machineId:'host',terminal:'t1',agent:'pi',sessionId:'sid',source:'launch',path:'fixture' };
const chunk = (start:number,text:string) => ({file:'dev:1',start,bytes:Buffer.from(text),size:start+Buffer.byteLength(text)});

test('aligned tail includes the first complete line; equal messages have different positions',async()=>{
    const r = new Records();
    r.select(binding);
    const page = await r.next(async()=>({...chunk(300,'"好"\n"好"\n'),aligned:true}));
    assert.deepEqual(page?.rows,['好','好']);
    assert.deepEqual(r.positions,[300,306]);
});

test('restart rereads unfinished UTF-8 from last complete record, rejects another machine',async()=>{
    const r = new Records();
    r.select(binding);
    const bytes = Buffer.from('1\n"好"\n');
    await r.next(async()=>({file:'dev:1',start:0,size:4,bytes:bytes.subarray(0,4)}));
    const saved = JSON.parse(JSON.stringify(r.checkpoint()));
    assert.equal(saved.offset,2);
    const restored = new Records();
    restored.select(binding,saved);
    const page=await restored.next(async(_,cursor)=>{
        assert.equal(cursor?.offset,2);
        return chunk(2,'"好"\n');
    });
    assert.deepEqual(page?.rows,['好']);
    assert.deepEqual(restored.positions,[2]);
    restored.select({...binding,machineId:'other'},saved);
    await restored.next(async(_,cursor)=>{assert.equal(cursor,undefined);return chunk(0,'2\n');});
});
