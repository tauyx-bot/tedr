import test from 'node:test';
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {mkdtempDisposableSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {desktop} from '../src/desktop.ts';
import {stageRemoteAttachment} from '../src/runtime/attachments.ts';

for(const [program,provider] of [['codex','codex'],['cursor-agent','cursor']] as const)
test(`${provider}: same cwd, native IDs, queue, approval, stream, restart and resume`,async()=>{
    const temp=mkdtempDisposableSync(join(tmpdir(),'tedr-chat-'));
    const home=temp.path;
    const session='tedr'+crypto.randomUUID().replaceAll('-','');
    const cli=(cmd:string)=>execFileSync('hc',['server',cmd],{env:{PATH:process.env.PATH,SystemRoot:process.env.SystemRoot,HC_SESSION:session,HOME:home,USERPROFILE:home},windowsHide:true});
    const agents=new Map(),sent:string[]=[],answers:any[]=[],deliveries:any[]=[];
    let serial=0,snapshot:any;
    const openAgent=async({session:stored,provider:actual,cwd}:any)=>{
        assert.equal(actual,provider);
        assert.equal(cwd,home);
        const id=stored?.id??`native-${++serial}`;
        let emit:any;
        agents.set(id,(event:any)=>emit(event));
        return {id,adapter:{onEvent(fn:any){emit=fn;},async close(){agents.delete(id);},
            async send(text:string){sent.push(text);emit({type:'turn-started'});},
            async answer(id:string,value:any){answers.push(value);emit({type:'ask-resolved',id});},
            async interrupt(){emit({type:'turn-completed',outcome:'interrupted'});}} as any};
    };
    const gw={publish(s:any){snapshot=s;},delivery(d:any){deliveries.push(d);}};
    const start=()=>desktop(home,session,{home,openAgent});
    cli('start');
    let app=start();
    const call=(r:any)=>app.dispatch({machineId:'local',requestId:crypto.randomUUID(),...r});
    const run=()=>call({type:'run',argv:[program,'你好'],cwd:home});
    const abort=new AbortController();
    try{
        await app.start(gw);
        const first=await run();assert.equal(first.ok,true,JSON.stringify(first));
        const second=await run();assert.notEqual(first.sessionId,second.sessionId);
        const sessionId=first.sessionId!;
        assert.equal(sessionId,`local:${provider}:native-1`);
        assert.equal(second.sessionId,`local:${provider}:native-2`);
        const emit=agents.get('native-1');
        const batches:any[]=[];
        const watch=app.watch({machineId:'local',sessionId,latest:()=>snapshot,history:()=>{},signal:abort.signal,emit:async b=>{batches.push(b);}});
        await delay(5);
        emit({type:'text-delta',itemId:'message',delta:'你'});
        emit({type:'text-delta',itemId:'message',delta:'好'});
        assert.equal(batches.at(-1).entries.at(-1).text,'你好');
        assert.equal((await call({type:'send',sessionId,text:'第二条'})).delivery,'queued');
        emit({type:'ask',ask:{id:'request',kind:'permission',title:'确认执行',choices:[{id:'deny',label:'拒绝'}]}});
        assert.deepEqual(answers,[]);
        const choice=snapshot.sessions.find((s:any)=>s.id===sessionId).actions[0][0];
        assert.equal((await call({type:'choose',sessionId,choice})).ok,true);
        assert.equal((await call({type:'choose',sessionId,choice})).ok,false);
        assert.deepEqual(answers,[{choice:'deny'}]);
        emit({type:'ask',ask:{id:'form',kind:'questions',questions:[
            {id:'one',question:'分支',options:[{label:'main'}]},
            {id:'two',question:'类型',multiSelect:true,options:[{label:'a'},{label:'b'}]},
            {id:'three',question:'说明',options:[],allowOther:true}]}});
        const ask={type:'answer',sessionId,askId:'form'};
        assert.equal((await call({...ask,answers:{one:['main']}})).ok,false);
        const values={one:['main'],two:['a','b'],three:['说明']};
        assert.equal((await call({...ask,answers:values})).ok,true);
        assert.deepEqual(answers.at(-1),{answers:values});
        assert.equal((await call({...ask,answers:values})).ok,false);
        await call({type:'send',sessionId,text:'撤回这条'});
        const queueId=deliveries.at(-1).requestId;
        assert.equal((await call({type:'queue',sessionId,queueId,op:'up'})).ok,true);
        assert.equal((await call({type:'queue',sessionId,queueId,op:'remove'})).ok,true);
        emit({type:'turn-completed'});await delay(25);
        assert.deepEqual(sent,['你好','你好','第二条']);
        assert.equal(deliveries[0].delivery,'queued');
        await call({type:'send',sessionId,text:'不要重发'});
        await call({type:'interrupt',sessionId});
        abort.abort();await watch;
        await app.close();app=start();await app.start(gw);
        assert.equal(snapshot.sessions.length,2);
        assert.equal(agents.size,0);
        assert.equal((await call({type:'send',sessionId,text:'继续'})).ok,true);
        assert.ok(agents.has('native-1'));
        assert.deepEqual(sent,['你好','你好','第二条','继续']);
    }finally{abort.abort();await app.close();cli('stop');temp.remove();}
});

test('remote attachment is staged through Herdr',async()=>{
    const path=await stageRemoteAttachment({request:async(method:string,args:any)=>{
        assert.equal(method,'machine.exec');assert.equal(args.on,'demo');
        return {code:0,stdout:Buffer.from('/home/demo/a.png').toString('base64')};
    }} as any,'demo',{name:'a.png',data:'aGk='});
    assert.equal(path,'/home/demo/a.png');
});
