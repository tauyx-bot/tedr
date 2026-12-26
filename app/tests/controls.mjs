// Run after building tedr --features automation. No Herdr or Agent is started.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { mkdtemp } from 'node:fs/promises';
import { createServer } from 'node:net';
import { resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';
import { Driver } from '../../tools/driver.mjs';
import { capture, layout } from '../../tools/suite.mjs';

const dir = await mkdtemp(resolve(import.meta.dirname, '../target/actions-'));
const driver = new Driver(dir, 'multi-machine');
const sessions = ['one', 'two'].map(id => ({ id, machineId: 'box', title: id, cwd: '/mock',
    status: 'unknown', capabilities: id === 'one' ? ['send','interrupt','put'] : [] }));
const calls = [];
let stream, failSend;
function snapshot() {
    stream.write(JSON.stringify({ type: 'snapshot', machines: [{id:'box',name:'host',online:true}], sessions })+'\n');
}
const server = createServer(socket => {
    const lines = createInterface({input:socket});
    lines.on('error',error=>{if(error.code!=='ECONNRESET')throw error;});
    let hello;
    lines.on('line', line => {
        const msg = JSON.parse(line);
        if (!hello) {
            assert.equal(msg.token,driver.env.TEDR_TOKEN);
            hello=msg;
            socket.write(JSON.stringify({type:'ready',version:msg.version})+'\n');
            if (!msg.channel) {stream=socket;snapshot();}
            return;
        }
        const answer = result => socket.end(JSON.stringify(result));
        if (hello.channel==='drafts') return answer({rows:[]});
        assert.equal(hello.channel,'control');
        calls.push(msg);
        if (msg.type==='send') {failSend=()=>answer({ok:false,error:'rejected'});return;}
        if (msg.type==='run') {
            sessions.push({...sessions[1],id:'new',title:'created'});
            snapshot();
            return answer({ok:true,type:'run',sessionId:'new'});
        }
        answer({ok:true,type:msg.type});
    });
});
const node=(tree,id)=>tree.nodes.find(n=>n.id===id);
const click=id=>driver.call('click',[id]);
const type=(id,text)=>driver.call('type',[id,text]);
const wait=(id,check=Boolean)=>driver.wait(t=>check(node(t,id)));
server.listen(0,'127.0.0.1');
await once(server,'listening');
driver.env.TEDR_PORT=String(server.address().port);
try {
    await driver.window();
    const tree=await wait('send');
    layout(tree);
    assert(node(tree,'put'));
    await type('composer','第一段');
    await click('send');
    await wait('composer',n=>n?.text==='');
    await type('composer','第二段');
    await click('session:box:two');
    const other=await wait('session:box:two',n=>n?.selected);
    assert(!node(other,'send')&&!node(other,'put')&&!node(other,'interrupt'));
    assert.equal(calls.length,1);
    assert.equal(calls[0].text,'第一段');
    assert.equal(calls[0].sessionId,'one');
    failSend();
    await delay(100);
    assert.equal(node(await driver.call('tree'),'composer').text,'');
    await click('session:box:one');
    await wait('composer',n=>n?.text==='第一段\n第二段');
    await click('interrupt');
    await wait('interrupt-confirm');
    assert.equal(calls.length,1);
    await click('interrupt-cancel');
    await click('interrupt');
    await click('interrupt-confirm');
    await wait('action-status',n=>n?.text==='已中断');
    assert.equal(calls[1].confirmUnknown,true);
    sessions[0].status='blocked';snapshot();
    await delay(150);
    await click('send');await click('interrupt');
    assert.equal(calls.length,2);
    await click('new-session');
    await wait('run-command');
    await type('run-command','mock-agent "argument with spaces"');
    await type('run-cwd','/mock folder');
    await capture(driver,'form','nav');
    await click('run-submit');
    await wait('session:box:new',n=>n?.selected);
    assert.deepEqual(calls[2].argv,['mock-agent','argument with spaces']);
    assert.equal(calls[2].cwd,'/mock folder');
    assert.equal(calls[2].sessionId,undefined);
    console.log('Control regression passed:',dir);
} finally {
    await driver.close();server.close();
}
