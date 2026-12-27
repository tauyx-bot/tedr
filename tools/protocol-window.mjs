import {Driver} from './driver.mjs';
import assert from 'node:assert/strict';
import {desktop} from '../backend/src/desktop.ts';
import {gateway} from '../backend/src/server.ts';
import {drafts} from '../backend/src/drafts.ts';
import {LOCAL_COMMANDS} from '../backend/src/providers/launch.ts';
import {execFileSync} from 'node:child_process';
import {mkdirSync,mkdtempSync} from 'node:fs';
import {join} from 'node:path';
import {once} from 'node:events';
import {capture} from './suite.mjs';
const dir=join(import.meta.dirname,'../.test-artifacts');
mkdirSync(dir,{recursive:true});
const root=mkdtempSync(join(dir,'rpc-window-'));
const driver=new Driver(root,'');
const session=driver.env.HC_SESSION;
const env={...driver.env,HOME:root,USERPROFILE:root};
const cli=op=>execFileSync('hc',['server',op],{env,cwd:root,windowsHide:true,timeout:10000});
const click=async id=>{await driver.wait(t=>t.nodes.some(n=>n.id===id));await driver.call('click',[id]);};
const command=`"${process.execPath}" "${join(import.meta.dirname,'fixtures/agent.mjs')}"`;
LOCAL_COMMANDS.codex=command;LOCAL_COMMANDS.pi=command;
let app,gw;
cli('start');
try{
    app=desktop(root,session,{env,home:root});
    const dispatch=app.dispatch;
    gw=gateway(driver.env.TEDR_TOKEN,{type:'snapshot',machines:[],sessions:[]},drafts(join(root,'drafts.json')),session,dispatch,app.watch,drafts(join(root,'preferences.json')));
    gw.server.listen(0,'127.0.0.1');await once(gw.server,'listening');
    driver.env.TEDR_PORT=String(gw.server.address().port);
    await app.start(gw);await driver.window();
    await click('add-project');await driver.call('type',['nav-input',root]);await click('edit-accept');
    await driver.wait(t=>!t.nodes.some(n=>n.id==='nav-input')&&t.nodes.some(n=>n.id==='workspace-picker'&&n.text===root.split('\\').at(-1)));
    for(const provider of ['codex','pi']){
        await click('new-session');await click('agent-trigger');await click('agent-'+provider);
        await click('model-trigger');await click('model-option:0');
        await click('effort-trigger');await click(provider==='pi'?'effort:4':'effort:1');
        await driver.wait(t=>t.nodes.some(n=>n.id==='effort-trigger'&&n.text==='high'));
        await driver.call('type',['composer',provider+' 中文任务']);await driver.call('key',['Enter']);
        const answered=t=>t.nodes.some(n=>n.id.startsWith('user:')&&n.text.includes(provider))&&t.nodes.some(n=>n.id.startsWith('assistant:')&&n.text.includes('42'));
        await driver.wait(answered,16000);
        await capture(driver,provider);
        await driver.call('restart');await driver.wait(answered);
        await driver.wait(t=>t.nodes.some(n=>n.id==='effort-trigger'&&n.text==='high'));
        console.log(provider,'protocol and restart passed');
    }
    await driver.close();gw.server.close();await app.close();
    app=desktop(root,session,{env,home:root});
    for(const [provider,model] of [['codex','fixture'],['pi','fixture/deepseek-test']]){
        const saved=app.catalogs.view('local',provider);
        assert.equal(saved.model,model);assert.equal(saved.thinking,'high');assert(!saved.stale);
    }
    console.log('SQLite restart: both selections restored',root);
}catch(error){console.error((await driver.call('tree')).nodes.filter(n=>['action-status','session-status'].includes(n.id)).map(n=>n.text));throw error;}
finally{await driver.close();gw?.server.close();await app?.close();cli('stop');}
