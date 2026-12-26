import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempDisposableSync, writeFileSync, unlinkSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { setTimeout as pause } from 'node:timers/promises';
import { CoreConnection } from '../src/core-client/index.ts';

function isolated() {
    const temp=mkdtempDisposableSync(join(tmpdir(),'tedr-peer-'));
    const cwd=temp.path;
    const session='tedr'+crypto.randomUUID().replaceAll('-','').slice(0,20);
    const env={ PATH:process.env.PATH, SystemRoot:process.env.SystemRoot, ComSpec:process.env.ComSpec, ProgramData:process.env.ProgramData,
        HOME:cwd, USERPROFILE:cwd, APPDATA:cwd, LOCALAPPDATA:cwd, TEMP:cwd, TMP:cwd, TMPDIR:cwd,
        XDG_STATE_HOME:cwd, XDG_DATA_HOME:cwd, XDG_CONFIG_HOME:cwd, XDG_RUNTIME_DIR:cwd,
        XDG_CACHE_HOME:cwd, HC_SESSION:session };
    const cli=(...args:string[])=>execFileSync('hc',args,{cwd,env,encoding:'utf8',windowsHide:true,timeout:12000});
    const via=`"${process.execPath}" "${join(import.meta.dirname,'loopback-peer.mjs')}" ${session} "${cwd}"`;
    const flag=join(cwd,'enabled');
    return {temp,cli,via,flag,cwd,env,session};
}

test('three isolated cores: peer rename, loss and recovery',async()=>{
    const hub=isolated(),left=isolated(),right=isolated();
    const cores=[hub,left,right];
    const live:typeof cores=[];
    let conn:CoreConnection|undefined;
    try {
        for(const c of cores){
            writeFileSync(c.flag,'1');c.cli('server','start');live.push(c);
        }
        for(const [name,peer] of [['left',left],['right',right]] as const){
            hub.cli('machine','add','--name',name,'--via',peer.via,'--temp');
        }
        const core=conn=await CoreConnection.open({env:hub.env});
        async function until(check:(machines:any[])=>boolean){
            for(let i=0;i<40;i++){
                const {machines}=await core.request<any>('machine.list',{});
                if(check(machines))return machines;
                await pause(100);
            }
            throw Error('Peer recovery timed out');
        }
        const initial=await until(m=>m.length===2&&m.every(p=>p.state==='connected'));
        const id=initial.find((m:any)=>m.name==='left').id;
        await core.request('machine.rename',{machine:'left',new_name:'renamed'});
        await until(m=>m.some(p=>p.name==='renamed'&&p.id===id));
        unlinkSync(left.flag);
        await until(m=>m.some(p=>p.name==='right'&&p.state==='connected')&&m.some(p=>p.id===id&&p.state!=='connected'));
        writeFileSync(left.flag,'1');
        await core.request('machine.connect',{machine:'renamed'});
        await until(m=>m.some(p=>p.id===id&&p.state==='connected'));
    }finally{
        conn?.close();for(const c of live)c.cli('server','stop');
        await pause(300);for(const c of cores)c.temp.remove();
    }
});
