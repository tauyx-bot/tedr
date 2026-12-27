import test from 'node:test';
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {mkdtempDisposableSync,writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {desktop} from '../src/desktop.ts';
import {projectRequest,registeredProjects,workspaceId} from '../src/runtime/workspace.ts';
import {HistoryStore} from '../src/storage/history-store.ts';
import {SessionManager} from '../src/runtime/sessions.ts';
import {SessionStateStore} from '../src/runtime/session-state.ts';

test('resume timeout releases the opening slot; late adapters never replace a retry',async()=>{
    const temp=mkdtempDisposableSync(join(tmpdir(),'tedr-timeout-'));
    const store=new HistoryStore(temp.path);
    const key='local:codex:test';
    store.replaceProfile('local','codex',[{id:'test',provider:'codex',cwd:temp.path,title:'slow',updatedAt:1,pinned:false,projectKey:'test',projectName:'test',projectRank:0,threadRank:null}]);
    const closed:number[]=[];
    let starts=0;
    const manager=new SessionManager(store,temp.path,()=>{},new SessionStateStore('test'),{resumeTimeoutMs:25,openAgent:async()=>{
        const attempt=++starts;
        if(attempt===1)await delay(90);
        return {id:'test',adapter:{onEvent(){},async close(){closed.push(attempt);}} as any};
    }});
    try{
        const resume=()=>manager.connect('local','codex','test');
        await assert.rejects(resume(),{name:'TimeoutError'});
        assert(!manager.owns(key));
        await Promise.all([resume(),resume()]);await delay(100);
        assert(manager.owns(key));assert.equal(starts,2);assert.deepEqual(closed,[1]);
    }finally{await manager.close();store.close();temp.remove();}
});

test('registered folders are machine-scoped, persistent and independent of native history',async()=>{
    const temp=mkdtempDisposableSync(join(tmpdir(),'tedr-project-'));
    let db=new HistoryStore(temp.path);
    try{
        const add=(cwd:string)=>projectRequest(db,'project.add',{machine:'local',cwd});
        await add(temp.path);await add(temp.path.toUpperCase());
        assert.equal(registeredProjects(db).length,1);
        assert.notEqual(workspaceId('local',temp.path),workspaceId('local',join(temp.path,'child')));
        assert.notEqual(workspaceId('r','/work/A'),workspaceId('r','/work/a'));
        for(const machine of ['a','b'])await projectRequest(db,'project.add',{machine,cwd:'/work/a'},async()=>[]);
        await projectRequest(db,'project.update',{machine:'a',cwd:'/work/a',name:'项目',pinned:true,collapsed:true});
        db.close();db=new HistoryStore(temp.path);
        const a=registeredProjects(db).find(p=>p.machine==='a')!;
        assert.equal(a.name,'项目');assert(a.collapsed&&a.pinned);
        await projectRequest(db,'project.remove',{machine:'a',cwd:'/work/a'});
        assert.deepEqual(registeredProjects(db).map(p=>p.machine),['local','b']);
    }finally{db.close();temp.remove();}
});
import {stageRemoteAttachment} from '../src/runtime/attachments.ts';

for(const [program,provider] of [['codex','codex'],['cursor-agent','cursor']] as const)
test(`${provider}: same cwd, native IDs, queue, approval, stream, restart and resume`,async()=>{
    const temp=mkdtempDisposableSync(join(tmpdir(),'tedr-chat-'));
    const home=temp.path;
    const session='tedr'+crypto.randomUUID().replaceAll('-','');
    const cli=(cmd:string)=>execFileSync('hc',['server',cmd],{env:{PATH:process.env.PATH,SystemRoot:process.env.SystemRoot,HC_SESSION:session,HOME:home,USERPROFILE:home},windowsHide:true});
    const agents=new Map(),sent:string[]=[],answers:any[]=[],deliveries:any[]=[];
    let serial=0,snapshot:any;
    let refused='';
    const openAgent=async({session:stored,provider:actual,cwd}:any)=>{
        if(refused)throw Error(refused);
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
        if(provider==='codex'){
            const lock=join(home,'native-1.lock');
            writeFileSync(lock,'stale');
            refused='thread native-1 already has an active writer';
            const controller=new AbortController();
            const seen:any[]=[];
            const watching=app.watch({machineId:'local',sessionId,latest:()=>snapshot,history:()=>{},signal:controller.signal,emit:async b=>{seen.push(...b.entries);}});
            const current=()=>snapshot.sessions.find((s:any)=>s.id===sessionId);
            try{
                assert.equal(current().writeState,'checking');
                const briefly=new AbortController();
                const another=app.watch({machineId:'local',sessionId:second.sessionId!,latest:()=>snapshot,history:()=>{},signal:briefly.signal,emit:async()=>{}});
                await delay(10);briefly.abort();await another;
                await delay(210);
                assert.equal(snapshot.sessions.find((s:any)=>s.id===second.sessionId).writeState,'checking');
                assert.equal(current().writeState,'occupied');
                assert.equal((await call({type:'send',sessionId,text:'禁止回显'})).ok,false);
                assert(!seen.some(item=>item.text==='禁止回显'));
                assert.equal(agents.size,0);
                for(const reason of ['login required','unknown']){
                    refused=reason;
                    assert.equal((await call({type:'check',sessionId})).ok,false);
                    assert.equal(current().writeState,'unavailable');
                    assert.match(current().writeReason,reason==='unknown'?/无法确认/:/登录/);
                }
                refused='';
                assert.equal((await call({type:'check',sessionId})).ok,true);
                assert.equal(current().writeState,'writable');
            }finally{controller.abort();await watching;}
        }
        assert.equal((await call({type:'send',sessionId,text:'继续'})).ok,true);
        assert.ok(agents.has('native-1'));
        assert.deepEqual(sent,['你好','你好','第二条','继续']);
        agents.get('native-1')({type:'error',message:'request failed'});
        assert.equal(snapshot.sessions.find((s:any)=>s.id===sessionId).writeState,'writable');
        agents.get('native-1')({type:'closed'});
        assert.equal(snapshot.sessions.find((s:any)=>s.id===sessionId).writeState,'unavailable');
    }finally{abort.abort();await app.close();cli('stop');temp.remove();}
});

test('remote attachment is staged through Herdr',async()=>{
    const path=await stageRemoteAttachment({request:async(method:string,args:any)=>{
        assert.equal(method,'machine.exec');assert.equal(args.on,'demo');
        return {code:0,stdout:Buffer.from('/home/demo/a.png').toString('base64')};
    }} as any,'demo',{name:'a.png',data:'aGk='});
    assert.equal(path,'/home/demo/a.png');
});
