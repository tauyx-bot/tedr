import assert from 'node:assert/strict';
import {mkdtempSync,mkdirSync} from 'node:fs';
import {join} from 'node:path';
import {Driver} from './driver.mjs';
import {capture} from './suite.mjs';
const parent=join(import.meta.dirname,'../.test-artifacts');
mkdirSync(parent,{recursive:true});
const d=new Driver(mkdtempSync(join(parent,'projects-')),'recent-0');
const call=(op,...args)=>d.call(op,args);
const recent=t=>t.nodes.filter(n=>n.id.startsWith('session:local:'));
const more=t=>t.nodes.find(n=>n.id==='recent-more');
try{
    await d.start();
    for(const total of [0,19,20,21,45]){
        if(total)await call('fixture','recent-'+total);
        const deadline=Date.now()+5000;
        while((await call('metrics')).sessions!==total&&Date.now()<deadline)await new Promise(resolve=>setTimeout(resolve,40));
        const t=await d.wait(t=>recent(t).length===Math.min(20,total)&&Boolean(more(t))===(total>20));
        assert.equal((await call('metrics')).sessions,total);
        assert.equal(Boolean(more(t)),total>20);
        if(total<19)continue;
        assert.equal(t.nodes.filter(n=>n.id.startsWith('project-session:')).length,2);
        const row=recent(t)[3];
        await call('click',row.id);
        const after=await d.wait(t=>recent(t).some(n=>n.selected&&n.id===row.id));
        assert.deepEqual(recent(after).map(n=>n.id),recent(t).map(n=>n.id));
        assert(Math.abs(recent(after)[3].y-row.y)<=2);
        if(total===45){
            await capture(d,'mixed-project');
            for(const count of [40,45]){
                for(let i=0;i<10;i++){
                    const tree=await call('tree');if(more(tree)?.visible&&!more(tree).clipped)break;
                    const visible=recent(tree).filter(n=>n.visible&&!n.clipped);
                    await call('scroll',visible[2].id,'-450');
                }
                await call('click','recent-more');
                await d.wait(t=>recent(t).length===count);
            }
            assert(!more(await call('tree')));
        }
    }
    console.log('verified 0/19/20/21/45, stable selection, mixed-agent tree and pagination',d.dir);
}finally{await d.close();}
