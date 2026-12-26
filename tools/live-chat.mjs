import { Driver } from './driver.mjs';
import { gateway } from '../backend/src/server.ts';
import { transport,monitor } from '../backend/src/herdr.ts';
import { watchTimeline } from '../backend/src/timeline.ts';
import { drafts } from '../backend/src/drafts.ts';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { mkdtempSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { once } from 'node:events';
import { setTimeout as delay } from 'node:timers/promises';
const agent=process.argv[2];
if(!['pi','codex'].includes(agent))throw Error('Specify pi or codex');
const root=mkdtempSync(join(import.meta.dirname,'../.test-artifacts/live-'));
const driver=new Driver(root,'');
const session=driver.env.HC_SESSION;
const cli=(...args)=>execFileSync('hc',args,{env:driver.env,cwd:root,windowsHide:true,encoding:'utf8',timeout:10000});
const rpc=transport(session,driver.env);
let stop, server, started=false;
const click=async id=>{await driver.wait(t=>t.nodes.some(n=>n.id===id));await driver.call('click',[id]);};
try {
  cli('server','start');started=true;
  const gw=gateway(driver.env.TEDR_TOKEN,{type:'snapshot',machines:[],sessions:[]},drafts(join(root,'drafts.json')),session,undefined,
    opts=>watchTimeline({...opts,request:rpc,root,home:homedir()}),drafts(join(root,'preferences.json')),join(root,'outbox.json'));
  server=gw.server;server.listen(0,'127.0.0.1');await once(server,'listening');
  driver.env.TEDR_PORT=String(server.address().port);
  stop=monitor(rpc,gw.publish);
  await driver.window();
  await click('add-project');await driver.call('type',['nav-input',root]);await click('edit-accept');
  const project=await driver.wait(t=>t.nodes.some(n=>n.id.startsWith('new:project:')));
  await click(project.nodes.find(n=>n.id.startsWith('new:project:')).id);
  await click('agent-trigger');await click('agent-'+agent);
  if(agent==='pi') {
    await click('model-trigger');await driver.call('type',['model-input','magpie/bailian-token-plan/deepseek-v4.1-flash-1214']);await click('model-apply');
  }
  const prompt='你好，请只回复“收到”加上 23+19 的结果，不要使用工具。';
  await driver.call('type',['composer',prompt]);await driver.call('key',['Enter']);
  let last='';
  for(let i=0;i<90;i++) {
    await delay(1000);
    const {nodes}=await driver.call('tree');
    const text=nodes.filter(n=>['session-status','terminal-reason','action-status'].includes(n.id)||/^(user|assistant):/.test(n.id)).map(n=>n.text).join('|');
    if(i===1){const {terminals}=await rpc('terminal.list',AbortSignal.timeout(5000));console.log(agent,root,terminals.map(t=>[t.argv,t.state,t.status,Object.keys(t)]));}
    if(last!==text){console.log(agent,text);last=text;}
    if(nodes.some(n=>n.id.startsWith('assistant:')&&n.text.includes('42'))&&nodes.some(n=>n.id.startsWith('user:')&&n.text.includes('23+19')))break;
    if(i===89||i>3&&!nodes.some(n=>n.id.startsWith('session:')))throw Error('No verified reply');
  }
} finally {
  await driver.close();stop?.();server?.close();if(started)cli('server','stop');
}
