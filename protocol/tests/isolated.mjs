import { spawnSync } from 'node:child_process';
import { once } from 'node:events';
import { mkdtempDisposableSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { randomUUID } from 'node:crypto';
import { gateway } from '../../backend/src/server.ts';
import { monitor, transport } from '../../backend/src/herdr.ts';
import batches from '../fixtures/timeline.json' with {type:'json'};

const dir = mkdtempDisposableSync(join(tmpdir(),'tedr-protocol-'));
const cwd = dir.path;
const session = 'tedr'+randomUUID().replaceAll('-','').slice(0,20);
const token = randomUUID();
for (const key of Object.keys(process.env)) if (/^(HC_|TEDR_)/i.test(key)) delete process.env[key];
Object.assign(process.env,{HOME:cwd, USERPROFILE:cwd, APPDATA:cwd, LOCALAPPDATA:cwd, TEMP:cwd, TMP:cwd,
  XDG_CONFIG_HOME:cwd, XDG_DATA_HOME:cwd, XDG_STATE_HOME:cwd, XDG_RUNTIME_DIR:cwd, HC_SESSION:session});
const cli=action=>spawnSync('hc',['server',action],{cwd,windowsHide:true,timeout:8000,stdio:'ignore'}).status;
const fixture=String.raw`
const fs = require('node:fs');
process.stdin.setRawMode(true);
const state = value=>process.stdout.write('\x1b]7501;state='+value+':app=fixture\x1b\\');
process.stdin.on('data', chunk=>{
  fs.appendFileSync('keys',chunk);
  if (chunk.includes(13)) state('working');
  if (chunk.includes(27)) state('idle');
  if (chunk.includes(33)) process.stdout.write('PROBE_ACK\r\n');
});
state('idle');
setTimeout(()=>process.exit(),30000);`;
try {
  writeFileSync(join(cwd,'mock.cjs'),fixture);
  if (cli('start')!==0) throw Error('isolated hc start failed');
  const {server,publish}=gateway(token,{type:'snapshot',machines:[],sessions:[]},undefined,session,undefined,
    async ({emit})=>{for(const batch of batches) await emit(batch);},undefined,join(cwd,'outbox.json'));
  server.listen(0,'127.0.0.1');
  await once(server,'listening');
  const stop=monitor(transport(session),snapshot=>{
    for (const s of snapshot.sessions) s.capabilities.push('timeline');
    publish(snapshot);
  });
  console.log(JSON.stringify({port:server.address().port,token,cwd,node:process.execPath}));
  await Promise.race([once(process.stdin.resume(),'end'),new Promise(resolve=>setTimeout(resolve,30000).unref())]);
  stop();
  server.close();
} finally {
  if(cli('stop')!==0) process.exitCode=1;
  dir.remove();
}
