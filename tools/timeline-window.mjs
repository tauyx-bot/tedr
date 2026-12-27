import assert from 'node:assert/strict';
import {mkdirSync,mkdtempSync} from 'node:fs';
import {join} from 'node:path';
import {setTimeout as wait} from 'node:timers/promises';
import {Driver} from './driver.mjs';
import {capture} from './suite.mjs';
const root=join(import.meta.dirname,'../.test-artifacts');
mkdirSync(root,{recursive:true});
const d=new Driver(mkdtempSync(join(root,'timeline-')),'paged-chat');
const call=(op,...args)=>d.call(op,args);
const has=id=>t=>t.nodes.some(n=>n.id===id&&n.visible);
const click=async id=>{await d.wait(has(id));await call('click',id);};
const top=async()=>{
    await wait(150);
    const tree=await call('tree');
    const n=tree.nodes.find(n=>n.visible&&!n.clipped&&n.id.startsWith('assistant:'));
    assert(n,'missing visible message');
    return {id:Number(n.id.split('-').at(-1)),y:n.y,count:tree.timelineRows};
};
const stable=(a,b)=>{
    assert.equal(a.id,b.id,'reading row changed');
    assert(Math.abs(a.y-b.y)<=2,`anchor shifted ${a.y} -> ${b.y}`);
};
console.log(d.dir);
try{
    await d.start();await click('session:local:t1');await d.wait(has('assistant:row-300'));
    let last=await top();
    for(let i=0;i<45&&last.id>1;i++){
        await call('scroll','timeline','1200');
        const current=await top();
        console.log(current);
        assert(current.id<last.id,`upward scroll ${last.id} -> ${current.id}`);
        if(last.count<current.count){
            stable(current,await top());
            await click('new-session');await click('session:local:t1');
            await d.wait(has(`assistant:row-${current.id}`));
            stable(current,await top());
        }
        last=current;
    }
    assert.equal(last.id,1);
    for(const chunk of ['开始','开始更新','开始更新\n\n第二段']){
        await call('inject','stream','local','t1',chunk);stable(last,await top());
    }
    await capture(d,'history');
    await call('inject','photo-update');
    await d.wait(has('image:row-5'));stable(last,await top());
    await capture(d,'image-anchor');
    await call('hover','scrollbar:0.025');await wait(180);
    await call('drag','scrollbar:0.025','scrollbar:0.5');
    const moved=await top();
    assert(moved.id>1 && moved.id<280,`scrollbar drag: ${moved.id}`);
    await click('timeline-bottom');await d.wait(has('assistant:live-stream'));
    await capture(d,'bottom');
    let text='开始更新\n\n第二段';
    for(let i=1;i<=4;i++){
        text+=`\n\n第 ${i} 段内容`;
        await call('inject','stream','local','t1',text);
        await d.wait(t=>t.nodes.some(n=>n.visible&&n.text.includes(`第 ${i} 段内容`)));
    }
    const tail=async()=> (await call('tree')).nodes.find(n=>n.visible&&n.text.includes('第 4 段内容')).y;
    const positions=[];
    for(let i=0;i<15;i++) {await wait(100);positions.push(await tail());}
    console.log('following',positions);
    assert(positions.every((v,i)=>i===0||v<=positions[i-1]+2),'tail bounced backwards');
    assert(Math.abs(positions.at(-1)-positions.at(-3))<=2,'tail never settled');
    const before=positions.at(-1);
    await call('inject','status','local','t1','done');await wait(350);
    const after=await tail();console.log('completion',before,after);
    assert(Math.abs(before-after)<=2,'completion jump');
    for(const scene of ['selection','reading-review','error-review','fold-review']){
        await call('fixture','empty');await d.wait(t=>!has('timeline')(t));
        await call('fixture',scene);await click('session:local:'+(scene==='selection'?'selection':'t1'));
        await d.wait(has('timeline'));await wait(450);
        if(scene==='selection'){
            await call('drag','assistant:row-1','assistant:row-3');
            await d.wait(t=>t.selection?.includes('乙'.repeat(100)));
        }
        if(scene==='fold-review'){
            for(let i=0;i<10&&!has('user:row-1')(await call('tree'));i++){
                await call('scroll','timeline','1200');await wait(110);
            }
            const y=async id=>(await call('tree')).nodes.find(n=>n.id===id&&n.visible).y;
            const origin=await y('user:row-1');
            for(const id of ['process:row-2','toggle:row-2','process:row-2']){
                await click(id);await wait(200);
                assert(Math.abs(await y('user:row-1')-origin)<=2,'tool expansion moved prompt');
            }
            await click('process:row-2');await click('collapse:row-2');
            await d.wait(t=>has('process:row-2')(t)&&!has('collapse:row-2')(t));
            for(let i=0;i<8&&!has('cm:row-4:0')(await call('tree'));i++){
                await call('scroll','timeline','-160');await wait(120);
            }
            const code=await y('assistant:row-4');
            await click('cm:row-4:0');await wait(250);
            assert(Math.abs(await y('assistant:row-4')-code)<=2,'code expansion moved reading position');
        }
        await capture(d,scene);
        if(scene==='reading-review'){
            await call('scroll','timeline','1200');await wait(300);await capture(d,'conversation');
        }
    }
}finally{await d.close();}
