import assert from 'node:assert/strict';
import {mkdtempSync} from 'node:fs';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {Driver} from './driver.mjs';
import {capture} from './suite.mjs';
const d=new Driver(mkdtempSync(join(import.meta.dirname,'../.test-artifacts/own-')),'own-turn');
const call=(op,...args)=>d.call(op,args);
const find=(t,id)=>t.nodes.find(n=>n.id===id&&n.visible);
const prompt=t=>find(t,'user:own-prompt');
console.log(d.dir);
try{
    await d.start();await d.wait(t=>find(t,'session:local:t1'));
    await call('click','session:local:t1');await d.wait(t=>find(t,'assistant:row-45'));
    await call('type','composer','请整理本轮修改');await call('key','Enter');
    await d.wait(prompt);await d.wait(t=>prompt(t)?.y<=find(t,'timeline').y+40);
    let previousY,stable=0;
    await d.wait(tree=>{
        const y=prompt(tree)?.y;
        stable=Number.isFinite(y)&&y===previousY?stable+1:0;
        previousY=y;
        return stable>=4;
    });
    const t=await call('tree');const y=prompt(t)?.y,top=find(t,'timeline').y;
    console.log('prompt',y,'viewport',top);await capture(d,'submitted');
    assert(y>=top-2&&y<top+65,'prompt did not rise');
    await call('inject','stream','local','t1','短回复');await delay(600);
    await capture(d,'short');assert(Math.abs(prompt(await call('tree')).y-y)<=2);
    await call('inject','status','local','t1','done');await delay(300);
    assert(Math.abs(prompt(await call('tree')).y-y)<=2);
    const long='完整回复。\n\n'.repeat(25)+'最后一段';
    await call('inject','stream','local','t1',long);
    await d.wait(t=>t.nodes.some(n=>n.visible&&n.text.includes('最后一段')));
    await delay(500);await call('scroll','timeline','360');await delay(300);
    const row=(await call('tree')).nodes.find(n=>n.visible&&!n.clipped&&n.id.startsWith('block:'));
    assert(row);await call('inject','stream','local','t1',long+'\n\n新内容');await delay(450);
    assert(Math.abs(find(await call('tree'),row.id).y-row.y)<=2);
    await capture(d,'detached');
}finally{await d.close();}
