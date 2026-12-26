import { strict as assert } from 'node:assert';
import { once } from 'node:events';
import { mkdirSync, mkdtempSync, writeFileSync, appendFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { gateway } from '../backend/src/server.ts';
import { monitor } from '../backend/src/herdr.ts';
import { drafts } from '../backend/src/drafts.ts';
import { watchTimeline } from '../backend/src/timeline.ts';
import { Driver } from './driver.mjs';
import { capture } from './suite.mjs';

// Only launch against the test's existing, isolated machines. Never read an Agent's home.
export async function measure(hub,peers){
    const folder=join(import.meta.dirname,'../.test-artifacts');
    mkdirSync(folder,{recursive:true});
    const driver=new Driver(mkdtempSync(join(folder,'record-window-')),'single');
    const {rpc,cwd,session}=hub;
    const signal=AbortSignal.timeout(260000);
    const local=(await rpc('hello',signal)).core;
    const sources=[{host:null,id:local.id,root:cwd},...peers];
    const message=text=>JSON.stringify({type:'message',message:{role:'assistant',content:text}})+'\n';
    const worker=`setTimeout(()=>process.exit(),360000)`;
    hub.cli('run','--bg','--no-notify','--no-parent','--rm','--cwd',cwd,'--',process.execPath,'-e',worker);
    const request=async(method,abort,params={})=>{
        if(method==='machine.exec') {
            const peer=peers.find(m=>m.host===params.on);
            assert.ok(peer?.root);
            params={...params,env:{PI_CODING_AGENT_DIR:peer.root+'/.pi/agent'}};
        }
        const result=await rpc(method,abort,params);
        if(method==='terminal.get') result.argv=['pi','--session-id','sid'];
        return result;
    };
    async function write(peer,text,init=false){
        const payload=message(text);
        if(!peer.host){
            const dir=join(cwd,'.pi/agent/sessions/b');
            const file=join(dir,'test_sid.jsonl');
            if(init){
                mkdirSync(dir,{recursive:true});
                writeFileSync(file,'{"type":"session","id":"sid"}\n');
                const block=message('x'.repeat(1000)).repeat(1024);
                for(let i=0;i<105;i++) appendFileSync(file,block);
                assert.ok(statSync(file).size>=100*1024**2);
            }
            appendFileSync(file,payload);
        }else{
            const r=await rpc('machine.exec',signal,{on:peer.host,argv:['python3','-I','-c',`import sys
with open(sys.argv[1],'a') as f:
 if sys.argv[3]=='init':
  for _ in range(105): f.write(sys.argv[4]*1024)
  assert f.tell()>100*1024**2
 f.write(sys.argv[2])`,peer.root+'/.pi/agent/sessions/b/test_sid.jsonl',payload,init?'init':'add',message('x'.repeat(1000))]});
            assert.equal(r.code,0);
        }
    }
    const metrics=[];
    let subscription=0;
    const {server,publish}=gateway(driver.env.TEDR_TOKEN,{type:'snapshot',machines:[],sessions:[]},drafts(join(cwd,'drafts.json')),session,undefined,
        opts=>watchTimeline({...opts,request,root:join(cwd,'cold-'+(++subscription)),home:cwd}),drafts(join(cwd,'preferences.json')));
    let stop;
    try {
        for(const peer of sources) await write(peer,peer.id,true);
        server.listen(0,'127.0.0.1');
        await once(server,'listening');
        driver.env.TEDR_PORT=String(server.address().port);
        stop=monitor(rpc,s=>{for(const term of s.sessions) term.capabilities.push('timeline');publish(s);});
        await driver.window();
        const visible=text=>driver.wait(t=>t.nodes.some(n=>n.visible && n.text===text),9000);
        await visible(local.id);
        const select=async peer=>driver.call('click',['machine:'+peer.id]);
        for(let i=0;i<30;i++)for(const peer of [...peers,sources[0]]) {
            const start=performance.now();
            await select(peer);
            await visible(peer.id);
            metrics.push({host:peer.host??'local',first:performance.now()-start});
        }
        for(const peer of sources) {
            await select(peer);
            await visible(peer.id);
            const host=peer.host??'local';
            const samples=metrics.filter(m=>m.host===host);
            for(const [i,entry] of samples.entries()) {
                const text=`${host} ${i}`;
                const start=performance.now();
                await write(peer,text);
                await visible(text);
                entry.delta=performance.now()-start;
            }
            const p95=k=>samples.map(m=>m[k]).sort((a,b)=>a-b)[28];
            console.log({host,n:samples.length,firstMs:p95('first'),deltaMs:p95('delta')});
            await capture(driver,host);
        }
    } finally {
        writeFileSync(join(driver.dir,'metrics.json'),JSON.stringify(metrics,null,2));
        console.log(driver.dir);
        await driver.close();
        stop?.(); server.close();
    }
    for(const {host} of metrics.slice(0,3)) {
        const sorted=key=>metrics.filter(m=>m.host===host).map(m=>m[key]).sort((a,b)=>a-b)[28];
        assert.ok(sorted('first')<=(host==='local'?500:3000));
        assert.ok(sorted('delta')<=(host==='local'?500:2000));
    }
}
