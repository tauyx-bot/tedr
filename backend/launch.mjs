import { fork, spawn } from 'node:child_process';
import { randomUUID, createHash } from 'node:crypto';
import { once } from 'node:events';
import { mkdir, readFile, writeFile, rename, unlink, stat, access } from 'node:fs/promises';
import { createConnection } from 'node:net';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { line } from './src/wire.ts';
import { diagnostic } from './src/diagnostics.ts';

async function running(file,release) {
    let state;
    try { state=JSON.parse(await readFile(file,'utf8')); }
    catch(error) { if(error.code==='ENOENT') return; throw error; }
    if(!Number.isInteger(state.port) || state.port<1 || state.port>65535 || !state.token || !(state.pid>0))
        throw Error('Invalid tedr backend descriptor');
    try { process.kill(state.pid,0); } catch(e) { if(e.code==='ESRCH') return; throw e; }
    const socket=createConnection({host:'127.0.0.1',port:state.port});
    socket.setTimeout(3000,()=>socket.destroy());
    try {
        await once(socket,'connect');
        const restart=state.release!==release;
        socket.write(JSON.stringify({type:'hello',version:2,token:state.token,channel:restart?'restart':undefined,pid:state.pid})+'\n');
        const reply=await line(socket);
        if(restart && reply.type==='restart') return;
        if(reply.type!=='ready'||reply.version!==2 || restart) throw Error('请关闭旧版 tedr 后重新启动');
        return state;
    } finally { socket.destroy(); }
}

async function launch(root,session,env,release) {
    const token=randomUUID();
    const child=fork(join(import.meta.dirname,'src/main.ts'),[],{
        env:{...env,TEDR_PORT:'0',TEDR_TOKEN:token,TEDR_HOME:root,HC_SESSION:session},
        cwd:root,detached:true,windowsHide:true,stdio:['ignore','ignore','ignore','ipc'],execArgv:[],
    });
    try {
        const ready=await new Promise((ok,fail)=>{
            const timer=setTimeout(()=>fail(Error('后端启动超时')),10000);
            function done(callback,value){clearTimeout(timer); callback(value);}
            child.once('error',e=>done(fail,e));
            child.once('exit',code=>done(fail,Error(`后端退出: ${code}`)));
            child.once('message',msg=>done(ok,msg));
        });
        if (!ready.port || ready.version!==2) throw Error('Invalid backend response');
        const state={port:ready.port,pid:child.pid,token,release};
        const temp=join(root,`endpoint-${randomUUID()}.tmp`);
        await writeFile(temp,JSON.stringify(state),{flag:'wx',mode:0o600});
        await rename(temp,join(root,'endpoint.json'));
        child.disconnect();
        child.unref();
        return state;
    } catch(e) { diagnostic(root,'launcher',e); child.kill(); throw e; }
}

export async function ensureBackend(session,base,env=process.env,release='dev') {
    if(!session?.trim() || (session==='default' && env.TEDR_DESKTOP_CORE!=='default')) throw Error('Expected named Herdr session');
    const root=join(base,createHash('sha256').update(session).digest('hex').slice(0,24));
    await mkdir(root,{recursive:true,mode:0o700});
    const file=join(root,'endpoint.json');
    const lock=join(root,'launch.lock');
    for(let i=0;i<160;i++){
        try { await writeFile(lock,String(process.pid),{flag:'wx',mode:0o600}); }
        catch(e){
            if(e.code!=='EEXIST') throw e;
            const info=await stat(lock).catch(()=>null);
            if(info && Date.now()-info.mtimeMs>30000) {
                const pid=Number(await readFile(lock,'utf8').catch(()=>''));
                if(pid>0) try {process.kill(pid,0);} catch(err){if(err.code==='ESRCH') await unlink(lock).catch(()=>{});}
            }
            await sleep(80);
            continue;
        }
        try {
            return await running(file,release) ?? await launch(root,session,env,release);
        }
        finally {await unlink(lock);}
    }
    throw Error('等待后端启动超时');
}

async function main(){
    const root=join(import.meta.dirname,'..');
    // Windows may still have the previous release mapped in the running desktop.
    const releases=['app/target/release/tedr.exe','app/target/stage/release/tedr.exe'];
    const [normal,staged]=await Promise.all(releases.map(name=>stat(join(root,name)).then(s=>s.mtimeMs,()=>0)));
    const candidates=['tedr.exe',staged>normal?releases[1]:releases[0],'app/target/debug/tedr.exe'];
    let binary;
    for(const name of candidates){
        const path=join(root,name);
        if(await access(path).then(()=>true,()=>false)){binary=path;break;}
    }
    if(!binary) throw Error('找不到 tedr.exe，请先构建桌面应用');
    const session=process.env.HC_SESSION || 'default';
    const base=process.env.TEDR_HOME || join(process.env.LOCALAPPDATA || homedir(),'.tedr');
    const release=await readFile(join(root,'release.json'),'utf8').then(data=>JSON.parse(data).version,
        async err=>{if(err.code==='ENOENT') return `dev-${(await stat(binary)).mtimeMs}`; throw err;});
    const {port,token}=await ensureBackend(session,base,{...process.env,TEDR_DESKTOP_CORE:session},release);
    const window=spawn(binary,[],{env:{...process.env,TEDR_HOME:base,TEDR_PORT:String(port),TEDR_TOKEN:token},stdio:'ignore',detached:true});
    await once(window,'spawn');
    window.unref();
}
if(process.argv[1] && resolve(process.argv[1])===import.meta.filename) {
    main().catch(error=>{console.error(error.message);process.exitCode=1;});
}
