import { test } from 'node:test';
import { strict as assert } from 'node:assert';
import { mkdtempDisposableSync, readFileSync, writeFileSync, existsSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { execFileSync } from 'node:child_process';
import { setTimeout as sleep } from 'node:timers/promises';
import { ensureBackend } from '../launch.mjs';
import { connect } from 'node:net';
import { createInterface } from 'node:readline';
import { transport } from '../src/herdr.ts';

test('parallel launch and reuse; restart only the dedicated backend',async()=>{
    const temp=mkdtempDisposableSync(join(tmpdir(),'tedr-launch-'));
    const cwd=temp.path;
    const session='tedr'+crypto.randomUUID().replaceAll('-','').slice(0,20);
    const env={PATH:process.env.PATH, SystemRoot:process.env.SystemRoot, ComSpec:process.env.ComSpec,
        HC_SESSION:session, HOME:cwd,USERPROFILE:cwd,APPDATA:cwd,LOCALAPPDATA:cwd,TEMP:cwd,TMP:cwd,
        XDG_STATE_HOME:cwd,XDG_DATA_HOME:cwd,XDG_CONFIG_HOME:cwd,XDG_RUNTIME_DIR:cwd};
    const cli=(action:string)=>execFileSync('hc',['server',action],{cwd,env,timeout:8000,windowsHide:true});
    const live=new Set<number>();
    async function start(release='v1'){
        const endpoint=await ensureBackend(session,cwd,env,release);
        live.add(endpoint.pid);
        return endpoint;
    }
    async function stop(pid:number){
        process.kill(pid);
        for(let i=0;i<40;i++){
            await sleep(50);
            try { process.kill(pid,0); } catch(e){
                if((e as NodeJS.ErrnoException).code==='ESRCH'){live.delete(pid);return;}
                throw e;
            }
        }
        assert.fail('backend shutdown timed out');
    }
    cli('start');
    try {
        const rpc=transport(session,env);
        writeFileSync(join(cwd,'worker.cjs'),`
            const fs=require('node:fs');
            let n=0;
            setInterval(()=>{
                if(fs.existsSync('exit')) process.exit();
                fs.writeFileSync('tick',String(++n));
            },100);
            setTimeout(()=>process.exit(),30000);`);
        execFileSync('hc',['run','--bg','--no-notify','--no-parent','--rm','--cwd',cwd,'--',process.execPath,'worker.cjs'],
            {cwd,env,windowsHide:true,timeout:5000});
        const [terminal]=(await rpc('terminal.list',AbortSignal.timeout(5000))).terminals;
        assert.ok(terminal.pid);
        async function progress(after:number){
            for(let i=0;i<40;i++){
                if(existsSync(join(cwd,'tick'))){
                    const tick=Number(readFileSync(join(cwd,'tick'),'utf8'));
                    if(tick>after) return tick;
                }
                await sleep(50);
            }
            assert.fail('worker stopped making progress');
        }
        const before=await progress(0);
        const [a,b]=await Promise.all([start(),start()]);
        assert.equal(a.pid,b.pid);
        assert.equal(a.port,b.port);
        assert.ok(a.token===b.token);
        const window=connect(a.port,'127.0.0.1');
        const frames=createInterface({input:window})[Symbol.asyncIterator]();
        window.write(JSON.stringify({type:'hello',version:2,token:a.token})+'\n');
        assert.equal(JSON.parse((await frames.next()).value).type,'ready');
        const updated=await start('v2');
        assert.notEqual(updated.pid,a.pid);
        assert.ok(updated.token!==a.token);
        let restart=false;
        for await(const frame of frames) if(JSON.parse(frame).type==='restart') restart=true;
        assert.ok(restart);
        window.destroy();
        await sleep(500);
        assert.throws(()=>process.kill(a.pid,0),{code:'ESRCH'});
        live.delete(a.pid);
        const mid=await progress(before);
        await stop(updated.pid);
        const next=await start();
        assert.notEqual(next.pid,a.pid);
        assert.ok(next.token!==a.token);
        await progress(mid);
        const [after]=(await rpc('terminal.list',AbortSignal.timeout(5000))).terminals;
        assert.equal(after.address,terminal.address);
        assert.equal(after.pid,terminal.pid);
        const peer=connect(next.port,'127.0.0.1');
        try {
            peer.setTimeout(5000,()=>peer.destroy());
            const lines=createInterface({input:peer});
            peer.write(JSON.stringify({type:'hello',version:2,token:next.token})+'\n');
            let seen=false;
            for await(const line of lines){
                const frame=JSON.parse(line);
                if(frame.type==='snapshot' && frame.sessions.some(s=>s.id===`${frame.machines[0].id}/${terminal.address}`)){
                    seen=true;break;
                }
            }
            assert.ok(seen,'new backend did not reattach');
        } finally {peer.destroy();}
    } finally {
        writeFileSync(join(cwd,'exit'),'1');
        for(const pid of live) await stop(pid);
        cli('stop');
        await sleep(250);
        temp.remove();
    }
});
