import { Driver } from './driver.mjs';
import { gateway } from '../backend/src/server.ts';
import { desktop } from '../backend/src/desktop.ts';
import { drafts } from '../backend/src/drafts.ts';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { mkdtempSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { once } from 'node:events';
import { randomInt } from 'node:crypto';
const agent=process.argv[2];
const live=process.argv[3]==='--live';
if(!['pi','codex'].includes(agent))throw Error('Specify pi or codex');
const root=mkdtempSync(join(import.meta.dirname,'../.test-artifacts/live-'));
const driver=new Driver(root,'');
const session=driver.env.HC_SESSION;
const cli=(...args)=>execFileSync('hc',args,{env:driver.env,cwd:root,windowsHide:true,encoding:'utf8',timeout:10000});
let app, server, started=false;
const click=async id=>{await driver.wait(t=>t.nodes.some(n=>n.id===id));await driver.call('click',[id]);};
try {
  cli('server','start');started=true;
  app=desktop(root,session,{env:driver.env,home:homedir()});
  const gw=gateway(driver.env.TEDR_TOKEN,{type:'snapshot',machines:[],sessions:[]},drafts(join(root,'drafts.json')),session,app.dispatch,app.watch,drafts(join(root,'preferences.json')));
  server=gw.server;server.listen(0,'127.0.0.1');await once(server,'listening');
  driver.env.TEDR_PORT=String(server.address().port);
  await app.start(gw);
  await driver.window();
  await click('add-project');await driver.call('type',['nav-input',root]);await click('edit-accept');
  const project=await driver.wait(t=>t.nodes.some(n=>n.id.startsWith('new:project:')));
  await click(project.nodes.find(n=>n.id.startsWith('new:project:')).id);
  await click('agent-trigger');await click('agent-'+agent);
  if(agent==='pi') {
    await click('model-trigger');
    const deepseek=n=>n.id.startsWith('model-option:')&&n.text.toLowerCase().includes('deepseek');
    const list=await driver.wait(t=>t.nodes.some(deepseek),16000);
    const choice=list.nodes.find(deepseek);
    await click(choice.id);
    const model=choice.text.split('/').at(-1);
    const selected=t=>t.nodes.some(n=>n.id==='model-trigger'&&n.text.includes(model));
    await driver.wait(selected);
    await driver.call('restart');
    await driver.wait(selected);
    console.log('Pi model selection and restart passed',model);
  }
  if(live){
    const number=randomInt(1000,9000);
    const prompts=[`请记住数字 ${number}，只回复收到。不要使用工具。`,'刚才的数字是什么？只回复数字，不要使用工具。','把刚才的数字加一，只回复结果，不要使用工具。'];
    const expected=['收到',String(number),String(number+1)];
    for(const [i,prompt] of prompts.entries()){
      if(i===2)await driver.call('restart');
      if(i)await driver.wait(t=>t.nodes.some(n=>n.id==='send')&&t.nodes.some(n=>n.id==='session-status'&&['idle','done'].includes(n.text)),15000);
      await driver.call('type',['composer',prompt]);await driver.call('key',['Enter']);
      await driver.wait(t=>{
        const turns=t.nodes.filter(n=>n.id.startsWith('user:'));
        const answers=t.nodes.filter(n=>n.id.startsWith('assistant:'));
        return turns.length===i+1&&turns.at(-1).text.includes(prompt)&&answers.length>=i+1&&answers.at(-1).text.includes(expected[i]);
      },90000);
      console.log(agent,'verified turn',i+1);
    }
  }
} finally {
  await driver.close();server?.close();await app?.close();if(started)cli('server','stop');
}
