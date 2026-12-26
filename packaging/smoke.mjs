// Run a built ZIP inside an isolated local Herdr session.
import { strict as assert } from 'node:assert';
import { execFileSync } from 'node:child_process';
import { createConnection } from 'node:net';
import { once } from 'node:events';
import { randomUUID, createHash } from 'node:crypto';
import { mkdtempDisposableSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { line } from '../backend/src/wire.ts';
import { sha256 } from './setup.mjs';

const zip=resolve(process.argv[2]);
assert.equal(await sha256(zip),readFileSync(zip+'.sha256','utf8').split(' ')[0]);
const temp=mkdtempDisposableSync(join(tmpdir(),'tedr-smoke-'));
const cwd=temp.path;
const system=join(process.env.SystemRoot,'System32');
const cli=execFileSync(join(system,'where.exe'),['hc.exe'],{encoding:'utf8'}).split(/\r?\n/)[0];
const session='tedr'+randomUUID().replaceAll('-','').slice(0,20);
const env={SystemRoot:process.env.SystemRoot,ComSpec:join(system,'cmd.exe'),PATH:system+';'+dirname(cli),
    HC_SESSION:session,HOME:cwd,USERPROFILE:cwd,LOCALAPPDATA:cwd,APPDATA:cwd,TEDR_HOME:join(cwd,'state'),TEMP:cwd,TMP:cwd};
const run=(exe,args,dir=cwd)=>execFileSync(exe,args,{cwd:dir,env,windowsHide:true,encoding:'utf8',timeout:20000});
const name=basename(zip,'.zip');
const installed=join(cwd,'Programs','tedr');
const backend=join(env.TEDR_HOME,createHash('sha256').update(session).digest('hex').slice(0,24),'endpoint.json');
const ps=join(system,'WindowsPowerShell','v1.0','powershell.exe');
function processes(){
    return run(ps,['-NoProfile','-NonInteractive','-Command',
        `Get-Process tedr,node -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path.StartsWith($env:LOCALAPPDATA+'\\Programs\\tedr\\') } | ForEach-Object { "$($_.Id) $($_.Name) $($_.MainWindowHandle)" }; exit 0`]);
}
let started=false;
try {
    run(join(system,'tar.exe'),['-xf',zip]);
    run(cli,['server','start']);
    started=true;
    run(env.ComSpec,['/d','/c','setup.cmd install'],join(cwd,name));
    const state=JSON.parse(readFileSync(backend,'utf8'));
    let active='';
    for(let i=0;i<10;i++) {
        active=processes();
        if(/tedr [1-9]/.test(active)) break;
        await sleep(200);
    }
    assert.match(active,/tedr [1-9]/);
    assert.ok(active.includes(`${state.pid} node `));
    const socket=createConnection({host:'127.0.0.1',port:state.port});
    await once(socket,'connect');
    socket.setTimeout(3000,()=>socket.destroy());
    socket.write(JSON.stringify({type:'hello',version:2,token:state.token,pid:state.pid,channel:'restart'})+'\n');
    assert.equal((await line(socket)).type,'restart');
    socket.destroy();
    for(let i=0;i<10 && processes().trim();i++) await sleep(200);
    assert.equal(processes().trim(),'');
    assert.match(run(cli,['server','status','--json']),/pid/);
    console.log(`${name}: verified archive, installed, opened native window and bundled backend, restarted cleanly.`);
} finally {
    for(const row of processes().trim().split(/\r?\n/).filter(Boolean)) {
        const pid=Number(row.split(' ')[0]);
        if(pid>0) process.kill(pid);
    }
    if(started) run(cli,['server','stop']);
    await sleep(400);
    temp.remove();
}
