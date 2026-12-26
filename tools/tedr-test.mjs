import { createServer } from 'node:http';
import { mkdir, writeFile, readFile, unlink, appendFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { randomUUID } from 'node:crypto';
import { spawn, execFileSync } from 'node:child_process';
import { setTimeout as delay } from 'node:timers/promises';
import { Driver } from './driver.mjs';
import { inspect, layout, run } from './suite.mjs';

const root = resolve(import.meta.dirname,'../.test-artifacts');
const session = join(root,'session.json');
const [cmd,...args] = process.argv.slice(2);
const fixture = args[0] === '--fixture' ? args[1] : 'multi-machine';

async function create(name) {
  const dir = join(root,`${Date.now()}-${randomUUID().slice(0,8)}`);
  await mkdir(dir,{recursive:true});
  const driver = new Driver(dir,name);
  try { await driver.start(); return driver; }
  catch (e) { await driver.close(); throw Error(`${e.message}: ${dir}`); }
}

async function serve() {
  const driver = await create(fixture);
  const token = randomUUID();
  const streams = new Set();
  let closing = false, busy = false, count = 0;
  const log = entry => {
    const line = JSON.stringify({time:Date.now(),...entry});
    if (++count <= 10000) void appendFile(join(driver.dir,'events.jsonl'),line+'\n');
    for (const res of streams) if (!res.write(`data: ${line}\n\n`)) res.end();
  };
  async function stop() {
    if (closing) return;
    closing = true;
    server.close();
    for (const res of streams) res.end();
    await driver.close();
    if ((await current())?.token === token) await unlink(session);
  }
  const server = createServer(async (req,res)=>{
    const respond = (status,body) => {
      res.writeHead(status,{'content-type':'application/json','cache-control':'no-store'});
      res.end(JSON.stringify(body));
    };
    if (req.headers.authorization !== `Bearer ${token}` || req.headers.origin) return respond(403,{error:'unauthorized'});
    if (req.method === 'GET' && req.url === '/events') {
      res.writeHead(200,{'content-type':'text/event-stream'});
      res.write(': connected\n\n');
      streams.add(res);
      res.on('close',()=>streams.delete(res));
      return;
    }
    if (req.method !== 'POST' || req.url !== '/command') return respond(404,{error:'unknown route'});
    if (busy || closing) return respond(409,{error:'busy'});
    busy = true;
    try {
      let text = '';
      for await (const chunk of req.setEncoding('utf8')) {
        text += chunk;
        if (text.length > 262144) throw Error('request too large');
      }
      const {cmd,args=[]} = JSON.parse(text);
      if (typeof cmd !== 'string' || !Array.isArray(args) || !args.every(a=>typeof a==='string')) throw Error('invalid request');
      let data;
      switch (cmd) {
        case 'status': data={dir:driver.dir,port:server.address().port}; break;
        case 'stop': await stop(); data='stopped'; break;
        case 'inspect': data=inspect(await driver.call('tree'),args[0]); break;
        case 'assert-layout': data=layout(await driver.call('tree')); break;
        case 'run': data=await run(driver,args[0]??'smoke',log); break;
        default: data=await driver.call(cmd,args);
      }
      log({cmd,ok:true});
      respond(200,{ok:true,data});
    } catch(e) { log({error:e.message}); respond(400,{ok:false,error:e.message}); }
    finally { busy=false; }
  });
  server.maxConnections=16;
  server.requestTimeout=10000;
  await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
  try { await writeFile(session,JSON.stringify({port:server.address().port,token}),{mode:0o600,flag:'wx'}); }
  catch(e) { await stop(); throw e; }
  process.on('SIGTERM',stop);
  process.on('SIGINT',stop);
  process.send?.({ok:true,data:{dir:driver.dir,port:server.address().port}});
  process.disconnect?.();
}

async function current() {
  try { return JSON.parse(await readFile(session,'utf8')); }
  catch(e) { if (e.code!=='ENOENT') throw e; }
}

async function request(cmd,args) {
  const credentials = await current();
  if (!credentials) throw Error('start tedr-test first');
  const {port,token}=credentials;
  if (!Number.isInteger(port)) throw Error('bad session');
  const response=await fetch(`http://127.0.0.1:${port}/command`,{method:'POST',
    headers:{authorization:`Bearer ${token}`},body:JSON.stringify({cmd,args}),signal:AbortSignal.timeout(90000)});
  return response.json();
}

async function cli() {
  if (cmd === 'diff') {
    if (args.length !== 3) throw Error('diff EXPECTED ACTUAL OUTPUT');
    const binary=join(import.meta.dirname,'../app/target/debug/tedr.exe');
    const changed=Number(execFileSync(binary,['--compare-png',...args.map(a=>resolve(a))],{encoding:'utf8',windowsHide:true,timeout:15000}));
    return {ok:changed===0,changed,file:resolve(args[2])};
  }
  if (!cmd || cmd==='help') return {ok:true,data:'start [--fixture NAME], status, tree, inspect ID, click ID, type composer TEXT, key KEY, screenshot [ID] --out FILE, assert-layout, metrics, fixture NAME, fault NAME, restart, restart-backend, run smoke|all, stop'};
  if(cmd==='serve') return serve();
  if(cmd==='start') {
    if (await current()) {
      try { return await request('status',[]); }
      catch(e) { if (e.cause?.code!=='ECONNREFUSED') throw e; await unlink(session); }
    }
    return new Promise((resolve,reject)=>{
      const child=spawn(process.execPath,[import.meta.filename,'serve','--fixture',fixture],{
        detached:true,windowsHide:true,stdio:['ignore','ignore','ignore','ipc']});
      child.once('error',reject);
      child.once('exit',()=>reject(Error('test server exited')));
      child.once('message',result=>{child.unref();resolve(result);});
    });
  }
  if (cmd==='run' && !await current()) {
    const d=await create('multi-machine');
    try {return {ok:true,data:await run(d,args[0]??'smoke',entry=>appendFile(join(d.dir,'events.jsonl'),JSON.stringify(entry)+'\n'))};}
    finally {await d.close();}
  }
  if (cmd==='screenshot') {
    const i=args.indexOf('--out');
    const file=resolve(i<0?'tedr.png':args.splice(i,2)[1]);
    const result=await request(cmd,args);
    if(!result.ok) return result;
    await writeFile(file,Buffer.from(result.data.png,'base64'),{flag:'wx'});
    return {ok:true,data:{file}};
  }
  return request(cmd,args);
}

const result=await cli().catch(e=>({ok:false,error:e.message}));
if (result) {
  if(process.send) process.send(result); else console.log(JSON.stringify(result));
  if(!result.ok) process.exitCode=1;
}
