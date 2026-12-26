import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { once } from 'node:events';
import { mkdirSync, mkdtempDisposableSync, mkdtempSync, readFileSync, writeFileSync, appendFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { Driver } from './driver.mjs';
import { capture } from './suite.mjs';
import { gateway } from '../backend/src/server.ts';
import { transport, monitor } from '../backend/src/herdr.ts';
import { watchTimeline } from '../backend/src/timeline.ts';
import { drafts } from '../backend/src/drafts.ts';

const temp=mkdtempDisposableSync(join(tmpdir(),'tedr-window-'));
const cwd=temp.path;
const directory=join(import.meta.dirname,'../.test-artifacts');
mkdirSync(directory,{recursive:true});
const driver=new Driver(mkdtempSync(join(directory,'hc-window-')),'single');
const session='tedr'+crypto.randomUUID().replaceAll('-','').slice(0,20);
const env={PATH:process.env.PATH,SystemRoot:process.env.SystemRoot,ComSpec:process.env.ComSpec,
    HC_SESSION:session,HOME:cwd,USERPROFILE:cwd,APPDATA:cwd,LOCALAPPDATA:cwd,TEMP:cwd,TMP:cwd,
    XDG_STATE_HOME:cwd,XDG_DATA_HOME:cwd,XDG_CONFIG_HOME:cwd,XDG_RUNTIME_DIR:cwd};
const cli=(...args)=>execFileSync('hc',args,{env,cwd,windowsHide:true,timeout:10000,encoding:'utf8'});
const rpc=transport(session,env);
const worker=String.raw`
const fs=require('node:fs');
process.stdin.setRawMode(true);
const report=s=>process.stdout.write('\x1b]7501;state='+s+':app=fixture\x1b\\');
report('idle');
console.log('TEDR TEST TERMINAL');
process.stdin.on('data',b=>{
    fs.appendFileSync('keys',b);
    if(b.includes(13)){report('working');console.log('RECEIVED');}
    if(b.includes(27))report('idle');
});
setTimeout(()=>process.exit(),120000);`;
const folder=join(cwd,'.pi/agent/sessions/project');
mkdirSync(folder,{recursive:true});
const path=join(folder,'mock_sid.jsonl');
const row=v=>JSON.stringify(v)+'\n';
writeFileSync(path,row({type:'session',id:'sid'})+row({type:'message',id:'first',message:{role:'assistant',content:'测试会话已就绪'}}));
writeFileSync(join(cwd,'worker.cjs'),worker);
const has=id=>t=>t.nodes.some(n=>n.id===id);
const click=id=>driver.call('click',[id]);
const status=s=>driver.wait(t=>t.nodes.some(n=>n.id==='session-status'&&n.text===s));
let stop,server,started=false;
try {
    cli('server','start'); started=true;
    for(let i=0;i<2;i++) cli('run','--bg','--no-parent','--no-notify','--rm','--cwd',cwd,'--',process.execPath,'worker.cjs');
    const signal=AbortSignal.timeout(60000);
    const list=async()=> (await rpc('terminal.list',signal)).terminals;
    const before=await list();
    const identity=before[0].address;
    const request=async(method,abort,params)=>{
        const result=await rpc(method,abort,params);
        if(method==='terminal.get')result.argv=result.address===identity?['pi','--session-id','sid']:['codex'];
        return result;
    };
    const gw=gateway(driver.env.TEDR_TOKEN,{type:'snapshot',machines:[],sessions:[]},drafts(join(cwd,'drafts.json')),session,undefined,
        opts=>watchTimeline({...opts,request,root:cwd}),drafts(join(cwd,'preferences.json')),join(cwd,'outbox.json'));
    server=gw.server;
    server.listen(0,'127.0.0.1');
    await once(server,'listening');
    driver.env.TEDR_PORT=String(server.address().port);
    stop=monitor(rpc,s=>{for(const t of s.sessions)t.capabilities.push('timeline');gw.publish(s);});
    await driver.window();
    const tree=await driver.wait(t=>t.nodes.filter(n=>n.id.startsWith('session:')).length===2);
    const idFor=term=>tree.nodes.find(n=>n.id.startsWith('session:')&&n.id.endsWith('/'+term)).id;
    await click(idFor(identity));
    await driver.wait(t=>t.nodes.some(n=>n.text==='测试会话已就绪'));
    const chatOnly=t=>assert.ok(!t.nodes.some(n=>n.id.includes('terminal')));
    chatOnly(await driver.call('tree'));
    await driver.wait(has('timeline'));
    if(process.env.TEDR_TEST_RELEASE==='1') {
        const elapsed=[];
        for(let n=0;n<30;n++) {
            const text=`window-sample-${n}`;
            const start=performance.now();
            appendFileSync(path,row({type:'message',id:`sample-${n}`,message:{role:'assistant',content:text}}));
            await driver.wait(t=>t.nodes.some(item=>item.visible && item.text===text));
            elapsed.push(performance.now()-start);
        }
        const p95=elapsed.toSorted((a,b)=>a-b)[28];
        writeFileSync(join(driver.dir,'record-to-window.json'),JSON.stringify({elapsed,p95}));
        console.log(`Record to visible row P95: ${p95.toFixed(2)} ms`);
        assert.ok(p95<=500);
    }
    await status('idle');
    await driver.call('type',['composer','中文发送检查']);
    await click('send');
    await status('working');
    await driver.call('type',['composer','第二条']);
    await click('send');
    await driver.wait(t=>t.nodes.some(n=>n.id.startsWith('queue:') && n.text.includes('第二条')));
    await capture(driver,'queue');
    await click('interrupt');
    await status('idle');
    await status('working');
    for(const text of ['中文发送检查','第二条']) assert.equal(readFileSync(join(cwd,'keys'),'utf8').split(text).length,2);
    appendFileSync(path,row({type:'message',id:'ask',message:{role:'assistant',content:[{type:'toolCall',id:'q',name:'ask_user_question',arguments:{questions:[{question:'选择分支'}]}}]}}));
    chatOnly(await driver.wait(t=>t.nodes.some(n=>n.text.includes('选择分支'))));
    await click(idFor(before[1].address));
    chatOnly(await driver.wait(has('timeline-retry')));
    await click('timeline-retry');
    chatOnly(await driver.wait(has('timeline-stale')));
    await capture(driver,'fallback');
    assert.deepEqual((await list()).map(t=>t.pid),before.map(t=>t.pid));
    console.log('passed',driver.dir);
} catch(error) {
    console.error(driver.dir);
    await capture(driver,'failure').catch(()=>{});
    throw error;
} finally {
    await driver.close();
    stop?.(); server?.close();
    if(started) cli('server','stop');
    await delay(350);
    temp.remove();
}
