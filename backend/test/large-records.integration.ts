import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempDisposableSync, writeFileSync, appendFileSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { execFileSync } from 'node:child_process';
import { local, Records, remote } from '../providers/records.ts';
import { transport } from '../src/herdr.ts';

test('114 MiB JSONL: bounded tail and delta via local and isolated hc machine.exec', async t => {
    const dir = mkdtempDisposableSync(join(tmpdir(), 'tedr-records-'));
    t.after(() => dir.remove());
    const cwd = dir.path;
    const path = join(cwd, '长记录 fixture.jsonl');
    const session = `tedr${crypto.randomUUID().replaceAll('-', '').slice(0,20)}`;
    const env = { PATH: process.env.PATH, SystemRoot: process.env.SystemRoot, ComSpec: process.env.ComSpec,
        HOME: cwd, USERPROFILE: cwd, LOCALAPPDATA: cwd, APPDATA: cwd, TMPDIR: cwd, TMP: cwd, TEMP: cwd,
        XDG_STATE_HOME: cwd, XDG_CONFIG_HOME: cwd, XDG_DATA_HOME: cwd, XDG_CACHE_HOME: cwd,
        XDG_RUNTIME_DIR: cwd, HC_SESSION: session, PYTHONUTF8: '1' };
    const server = (action: string) => execFileSync('hc', ['server',action],{cwd,env,timeout:10000,windowsHide:true});
    const block = Buffer.from((JSON.stringify({text:'x'.repeat(1012)})+'\n').repeat(1024));
    assert.equal(block.length,1024**2);
    writeFileSync(path,'{"type":"session","id":"fixture"}\n');
    appendFileSync(path,block);
    for(let i=1;i<114;i++) appendFileSync(path,block);
    appendFileSync(path,'{"id":"尾行"}\n');
    const size = statSync(path).size;
    const signal = AbortSignal.timeout(60000);
    const rpc = transport(session,env);
    const bridge = async (method:string, abort:AbortSignal, params:{on:string;argv:string[];timeout:number}) => {
        assert.equal(method,'machine.exec');
        assert.equal(params.on,'mock');
        const argv = [...params.argv];
        if (process.platform === 'win32') argv[0]='python';
        return rpc('machine.exec',abort,{argv,timeout:params.timeout});
    };
    const machines = [{id:'a',name:'mock',online:true}];
    server('start');
    try {
        for (const [label, read] of Object.entries({local,isolatedHc:remote(bridge as unknown as typeof rpc,()=>machines,signal)})) {
            const samples = [];
            const reader = new Records();
            let bytes = 0;
            const measured:typeof local = async (...args) => {
                const chunk=await read(...args);
                bytes=chunk.bytes.length;
                return chunk;
            };
            for(let i=0;i<30;i++) {
                reader.select({machineId:'a',terminal:'t1',agent:'pi',sessionId:'fixture',source:'launch',path});
                const start=performance.now();
                const page=await reader.next(measured);
                samples.push(performance.now()-start);
                assert.equal(bytes,4*1024**2);
                assert.equal(page?.more,false);
                assert.equal(page?.rows.at(-1)?.id,'尾行');
            }
            const delta='{"id":"中文续读"}\n{"id":"尾行"}\n';
            appendFileSync(path,delta);
            if(label==='isolatedHc') {
                machines[0].online=false;
                await assert.rejects(reader.next(measured));
                machines[0].online=true;
            }
            assert.deepEqual((await reader.next(measured))?.rows,[{id:'中文续读'},{id:'尾行'}]);
            assert.equal(bytes,Buffer.byteLength(delta));
            t.diagnostic(JSON.stringify({label,size,firstBytes:4*1024**2,deltaBytes:bytes,samples:samples.length,
                readParseP95ms:samples.sort((a,b)=>a-b)[28]}));
            assert.deepEqual((await reader.next(measured))?.rows,[]);
            assert.equal(bytes,0);
        }
    } finally { server('stop'); }
});
