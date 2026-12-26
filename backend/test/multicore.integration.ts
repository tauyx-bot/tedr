import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempDisposableSync, writeFileSync, unlinkSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { setTimeout as pause } from 'node:timers/promises';
import { snapshot, transport, reconnectMachine } from '../src/herdr.ts';
import type { Snapshot } from '../src/server.ts';
import { remoteBinding } from '../providers/binding.ts';
import { Records, remote } from '../providers/records.ts';
import { parseRows } from '../providers/alma_transcript.ts';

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
    const rpc=transport(session,env);
    return {temp,cli,via,flag,rpc,cwd,env,session};
}

test('authorized remote transport and records',{skip:process.env.TEDR_REMOTE_TEST!=='ubuntu26,180ubuntu'},async t=>{
    const hub=isolated();
    const peers=['ubuntu26','180ubuntu'].map(host=>({host,session:'tedr'+crypto.randomUUID().replaceAll('-','').slice(0,20),root:'',id:''}));
    const add=async(p:typeof peers[number])=>{
        await hub.rpc('machine.add',AbortSignal.timeout(15000),{name:p.host,target:p.host,session:p.session,temporary:true});
        let view=(await list()).find(m=>m.name===p.host);
        for(let i=0;i<40 && !view?.online;i++) {
            await pause(150);
            view=(await list()).find(m=>m.name===p.host);
        }
        assert.ok(view?.online && view.id,`${p.host}: ${view?.state} ${view?.why ?? ''}`);
        assert.equal(view.session,p.session);
        if(p.id) assert.equal(view.id,p.id);
        p.id=view.id;
    };
    const signal=AbortSignal.timeout(300000);
    const list=async()=> (await hub.rpc('machine.list',signal)).machines.map(m=>({...m,online:m.state==='connected'}));
    const checkPeer=async (host:string)=>{
        const peer=peers.find(p=>p.host===host)!;
        const result=await hub.rpc('machine.exec',signal,{on:host,argv:['cat',peer.root+'/.pi/agent/sessions/b/test_sid.jsonl']});
        assert.equal(result.code,0);
        assert.equal(JSON.parse(Buffer.from(result.stdout,'base64').toString().split('\n')[1]).host,host);
    };
    hub.cli('server','start');
    try {
        for(const p of peers){
            await add(p);
            const run=async(argv:string[])=>{
                const r=await hub.rpc('machine.exec',signal,{on:p.host,argv});
                assert.equal(r.code,0);
                return Buffer.from(r.stdout,'base64').toString().trim();
            };
            const root=await run(['mktemp','-d','/tmp/tedr-XXXXXXXXXX']);
            assert.match(root,/^\/tmp\/tedr-[a-zA-Z0-9]{10}$/);
            p.root=root;
            await run(['python3','-I','-c',`import pathlib,sys,json
root=pathlib.Path(sys.argv[1])
for path,header in [('a/rollout-test-sid.jsonl',{'type':'session_meta','payload':{'id':'sid'}}),('b/test_sid.jsonl',{'type':'session','id':'sid'})]:
 f=root/('.codex/sessions' if path.startswith('a') else '.pi/agent/sessions')/path
 f.parent.mkdir(parents=True)
 f.write_text(json.dumps(header)+'\\n'+json.dumps({'host':sys.argv[2]})+'\\n')`,root,p.host]);
        }
        const machines=await list();
        assert.equal(machines.length,2);
        const lookup=remoteBinding((method,abort,params)=>{
            const root=peers.find(p=>p.host===params.on)?.root;
            assert.ok(root);
            return hub.rpc(method,abort,{...params,env:{CODEX_HOME:root+'/.codex',PI_CODING_AGENT_DIR:root+'/.pi/agent'}});
        },()=>machines);
        for(const m of machines){
            await checkPeer(m.name);
            for(const agent of ['codex','pi'] as const){
                const e=await lookup({machineId:m.id,terminal:'t1',agent,sessionId:'sid',source:'launch'},signal);
                assert.ok(e);
                const reader=new Records(); reader.select(e);
                const read=remote(hub.rpc,()=>machines,signal);
                assert.deepEqual((await reader.next(read))?.rows.at(-1),{host:m.name});
                assert.deepEqual((await reader.next(read))?.rows,[]);
                t.diagnostic(`${m.name}: ${agent} matched`);
                if(agent==='pi' && process.env.TEDR_LARGE_RECORDS==='1') {
                    const file=peers.find(p=>p.id===m.id)!.root+'/.pi/agent/sessions/b/test_sid.jsonl';
                    assert.equal(e.path,file);
                    const append=async (count:number)=>{
                        const result=await hub.rpc('machine.exec',signal,{on:m.name,argv:['python3','-I','-c',`import sys,json
line=json.dumps({'type':'message','message':{'role':'assistant','content':[{'type':'text','text':'x'*950}]}}).encode()+bytes([10])
with open(sys.argv[1],'ab') as f:
 for _ in range(int(sys.argv[2])): f.write(line)
 print(f.tell())`,file,String(count)]});
                        assert.equal(result.code,0);
                        return Number(Buffer.from(result.stdout,'base64').toString());
                    };
                    const size=await append(114*1024);
                    assert.ok(size>100*1024**2);
                    const first=[],delta=[];
                    let offset=size;
                    for(let i=0;i<30;i++) {
                        reader.select(e);
                        let bytes=0;
                        const count:typeof read=async(...args)=>{
                            const result=await read(...args);
                            bytes=result.bytes.length;
                            return result;
                        };
                        const start=performance.now();
                        const tail=await reader.next(count);
                        assert.ok(tail && parseRows(agent,tail.rows,reader.positions).length>=100);
                        first.push(performance.now()-start);
                        assert.equal(bytes,4*1024**2);
                        const n=await append(1);
                        const tick=performance.now();
                        const update=await reader.next(count);
                        assert.ok(update && parseRows(agent,update.rows,reader.positions).length===1);
                        delta.push(performance.now()-tick);
                        assert.equal(bytes,n-offset);
                        offset=n;
                    }
                    const p95=(samples:number[])=>samples.sort((a,b)=>a-b)[28];
                    t.diagnostic(JSON.stringify({host:m.name,size,n:30,firstBytes:4*1024**2,deltaBytes:(offset-size)/30,
                        initialP95ms:p95(first),deltaP95ms:p95(delta)}));
                }
            }
        }
        if(process.env.TEDR_TEST_RELEASE==='1' && process.env.TEDR_WINDOW_RECORDS==='1') {
            const {measure}=await import('../../tools/record-window.mjs');
            await measure(hub,peers);
        }
        const left=machines.find(m=>m.name===peers[0].host)!;
        await hub.rpc('machine.rm',signal,{machine:left.name});
        assert.equal((await list()).some(m=>m.id===left.id),false);
        await checkPeer(peers[1].host);
        await add(peers[0]);
        await reconnectMachine(hub.rpc,left.id,signal);
        await checkPeer(left.name);
    } finally {
        try {
            const results=await Promise.allSettled(peers.filter(p=>p.id).map(async p=>{
                const view=(await list()).find(m=>m.name===p.host);
                if(!view) await add(p);
                else {
                    assert.equal(view.id,p.id);
                    assert.equal(view.session,p.session);
                    if(!view.online) await reconnectMachine(hub.rpc,p.id,AbortSignal.timeout(8000));
                }
                const on=p.host;
                if(p.root) {
                    const cleanup=await hub.rpc('machine.exec',AbortSignal.timeout(8000),{on,argv:['python3','-I','-c',
                        'import shutil,sys; shutil.rmtree(sys.argv[1])',p.root]});
                    assert.equal(cleanup.code,0);
                }
                // Only stop this test's randomly named session. The call may end with the connection.
                await hub.rpc('machine.exec',AbortSignal.timeout(8000),{on,argv:['/home/t/.local/bin/hc','--session',p.session,'server','stop']}).catch(()=>{});
                await hub.rpc('machine.rm',AbortSignal.timeout(5000),{machine:on});
            }));
            for(const result of results) if(result.status==='rejected') throw result.reason;
        } finally {
            hub.cli('server','stop');
            await pause(350);
            hub.temp.remove();
        }
    }
});

test('three isolated cores: same terminal IDs, peer loss and recovery',async()=>{
    const hub=isolated(), left=isolated(), right=isolated();
    const cores=[hub,left,right];
    const live: typeof cores=[];
    let previous: Snapshot|undefined;
    const sample=async()=>{
        const signal=AbortSignal.timeout(5000);
        const [{core},{machines},{terminals}]=await Promise.all([
            hub.rpc('hello',signal),hub.rpc('machine.list',signal),hub.rpc('terminal.list',signal)]);
        previous=snapshot(core,machines,terminals,previous);
        return previous;
    };
    async function until(check:(s:Snapshot)=>boolean){
        for(let i=0;i<30;i++) {
            const s=await sample();
            if(check(s)) return s;
            await pause(100);
        }
        throw Error(`unexpected isolated snapshot ${JSON.stringify(previous)}`);
    }
    try {
        for(const c of cores) {
            writeFileSync(c.flag,'1');
            c.cli('server','start');
            live.push(c);
            assert.equal((await c.rpc('machine.list',AbortSignal.timeout(3000))).machines.length,0);
            c.cli('run','--bg','--no-notify','--no-parent','--rm','--cwd',c.cwd,'--',process.execPath,'-e','setTimeout(()=>{},60000)');
        }
        for(const [name,peer] of [['left',left],['right',right]] as const) {
            hub.cli('machine','add','--name',name,'--via',peer.via,'--temp');
        }
        const initial=await until(s=>s.sessions.length===3 && s.machines.every(m=>m.online));
        assert.equal(new Set(initial.sessions.map(s=>s.machineId)).size,3);
        assert.deepEqual(initial.sessions.map(s=>s.id.split('/').at(-1)),['t1','t1','t1']);
        const id=initial.machines.find(m=>m.name==='left')!.id;
        await hub.rpc('machine.rename',AbortSignal.timeout(5000),{machine:'left',new_name:'renamed'});
        await until(s=>s.sessions.length===3 && s.machines.some(m=>m.name==='renamed' && m.id===id));
        unlinkSync(left.flag);
        const offline=await until(s=>s.machines.some(m=>m.id===id&&!m.online));
        assert.equal(offline.machines.filter(m=>m.online).length,2);
        assert.equal(offline.sessions.length,3);
        writeFileSync(left.flag,'1');
        await reconnectMachine(hub.rpc,id,AbortSignal.timeout(5000));
        const resumed=await until(s=>s.sessions.length===3 && s.machines.every(m=>m.online));
        assert.deepEqual(resumed.sessions.map(s=>s.id).sort(),initial.sessions.map(s=>s.id).sort());
    } finally {
        for(const c of live) c.cli('server','stop');
        await pause(300);
        for(const c of cores) c.temp.remove();
    }
});
