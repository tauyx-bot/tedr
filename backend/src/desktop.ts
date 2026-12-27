import { randomUUID } from 'node:crypto';
import { basename,join } from 'node:path';
import { homedir } from 'node:os';
import { stat,readFile } from 'node:fs/promises';
import { SessionManager,sessionKey,type OpenAgent } from './runtime/sessions.ts';
import { SessionStateStore } from './runtime/session-state.ts';
import { HistoryStore } from './storage/history-store.ts';
import { stageRemoteAttachment } from './runtime/attachments.ts';
import { readLocalHistory } from './history/local.ts';
import { readSessionPreview } from './history/preview.ts';
import { readRemoteCodexHistory,readRemotePiHistory,readRemoteCodexPreview,readRemotePiPreview } from './history/remote.ts';
import { keepImagesIn,keepImage,rememberSentImage,readInlineImage } from './history/inline-images.ts';
import type { Snapshot, Subscription } from './server.ts';
import {coreEnvironment} from './environment.ts';
import {projectRequest,registeredProjects,workspaceId} from './runtime/workspace.ts';
import {localCatalog,parseCatalog,remoteCatalogScript} from './runtime/catalog.ts';
import {ModelCatalog} from './runtime/model-catalog.ts';

type Provider=typeof agents[number];
type Target={machine:string;provider:Provider;id:string;key:string;title:string;cwd:string;updatedAt:number;path?:string};
const clock=(time:number)=>new Date(time).toLocaleTimeString('zh-CN',{hour:'2-digit',minute:'2-digit',hour12:false});
const agents=['codex','pi','cursor'] as const;
function activity(at:number){
    if(!at)return '';
    const elapsed=Date.now()-at;
    if(elapsed<60000)return '刚刚';
    if(elapsed<3600000)return `${Math.floor(elapsed/60000)} 分钟前`;
    const date=new Date(at),now=new Date();
    if(date.toDateString()===now.toDateString())return clock(at);
    now.setDate(now.getDate()-1);
    if(date.toDateString()===now.toDateString())return '昨天';
    return `${date.getMonth()+1}/${date.getDate()}`;
}

async function photos(pairs:[string,string][]=[]){
    if(!Array.isArray(pairs)||pairs.length>10)throw Error('图片数量过多');
    const files=[];
    for(const [local,path] of pairs){
        const info=await stat(local);
        if(!info.isFile()||info.size>8*1024**2)throw Error('图片不可用或超过 8 MB');
        const data=(await readFile(local)).toString('base64');
        if(!keepImage(data))throw Error('图片格式不可用');
        files.push({path,data,imageRef:rememberSentImage(data)});
    }
    return files;
}

function rows(items:any[]) {
    return items.flatMap((v,i)=>{
        if(v.kind==='user'&&v.pending)return [];
        const id=String(v.id??`history:${i}`);
        const kind=v.kind==='reasoning'?'thinking':v.kind==='notice'?'assistant':v.kind;
        const text=String(v.text||v.input||v.summary||v.title||v.name||'');
        const entries:any[]=[{id,kind,text,status:v.status,time:v.time?clock(v.time):undefined,name:v.name,callId:kind==='tool'?id:undefined}];
        for(const [n,ref] of (v.imageRefs??[]).entries()){
            const image=ref&&readInlineImage(ref);
            if(image)entries.push({id:`${id}:photo:${n}`,kind:'image',text:'图片',image:`data:image/${image.extension==='.jpg'?'jpeg':image.extension.slice(1)};base64,${image.bytes.toString('base64')}`});
        }
        if(v.output) entries.push({id:id+':output',kind:'result',text:String(v.output),callId:id});
        for(const [n,c] of (v.changes??[]).entries()) if(c.diff) entries.push({id:id+':diff:'+n,kind:'diff',text:c.diff,callId:id,name:c.path});
        return entries;
    });
}

export function desktop(root:string,session:string,options:{home?:string;openAgent?:OpenAgent;env?:NodeJS.ProcessEnv}={}) {
    const store=new HistoryStore(root);
    const catalogs=new ModelCatalog(store,refresh);
    keepImagesIn(join(root,'images'));
    const state=new SessionStateStore(randomUUID());
    const targets=new Map<string,Target>();
    const listeners=new Set<(key:string,reset:boolean,delta?:{itemId:string;delta:string},ownTurn?:string)=>void>();
    const queued=new Map<string,Set<string>>();
    const access=new Map<string,{writeState:string;writeReason:string}>();
    const checks=new Map<string,Promise<void>>();
    const readers=new Map<string,Set<AbortSignal>>();
    function deny(t:Target,error:unknown){
        const text=String(error);
        const occupied=/already has an active writer/i.test(text);
        const auth=/unauthorized|login required|sign in|not logged|refresh token|authentication required|\b401\b/i.test(text);
        const timeout=/TimeoutError|timed out|timeout/i.test(text);
        access.set(t.key,{writeState:occupied?'occupied':'unavailable',writeReason:occupied?'此会话正在其他客户端中使用':auth?'请先登录 Agent，再重新检查':timeout?'会话连接超时，请重新检查':'无法确认会话可写，请重新检查'});
        if(!closing)refresh();
    }
    // Only the provider's successful open/resume proves ownership. A stale lock file proves nothing.
    async function check(t:Target,retry=false){
        const inflight=checks.get(t.key);
        if(inflight)return inflight;
        const previous=access.get(t.key);
        if(!retry&&previous&&['occupied','unavailable'].includes(previous.writeState))throw Error(previous.writeReason);
        if(manager.owns(t.key)&&previous?.writeState==='writable'){manager.touch(t.key);return;}
        access.set(t.key,{writeState:'checking',writeReason:'正在检查会话…'});refresh();
        const checking=manager.connect(t.machine,t.provider,t.id).then(()=>{
            if(!manager.owns(t.key))throw Error('Agent exited');
            access.set(t.key,{writeState:'writable',writeReason:''});
        }).catch(error=>{deny(t,error);throw Error(access.get(t.key)!.writeReason);}).finally(()=>{
            checks.delete(t.key);if(!closing)refresh();
        });
        checks.set(t.key,checking);return checking;
    }
    let machines:Snapshot['machines']=[], closing=false;
    let publish:(s:Snapshot)=>void=()=>{},delivery:(v:any)=>void=()=>{};
    const home=options.home??homedir();
    function route(id:string){
        const found=machines.find(m=>m.id===id&&m.online);
        if(!found||id==='local'||machines.filter(m=>m.name===found.name).length!==1)throw Error('机器不可用');
        return found.name;
    }
    const manager=new SessionManager(store,home,(message:any)=>{
        if(closing||!message.key)return;
        const key=message.key;
        state.take(key);
        const t=targets.get(key);
        if(!t)return;
        const current=state.snapshot(key);
        if(message.event==='session.status'&&message.status==='error'&&/already has an active writer|unauthorized|login required|sign in|refresh token/i.test(message.error??''))deny(t,message.error);
        if(message.event==='session.queue'){
            const old=queued.get(key)??new Set();
            const next=new Set<string>();
            const base={type:'delivery',machineId:t.machine,sessionId:key};
            for(const q of message.list){
                next.add(q.id);
                delivery({...base,requestId:q.id,preview:q.text.slice(0,96),delivery:'queued'});
            }
            for(const requestId of old)if(!next.has(requestId))delivery({...base,requestId,delivery:'confirmed'});
            queued.set(key,next);
        }
        if(message.event!=='session.delta'){
            if(current.items.length && current.phase!=='working')save(key);
            refresh();
        }
        const ownTurn=message.event==='session.item'&&message.item?.pending===false&&!message.item.failed?message.item.id:undefined;
        for(const cb of listeners)cb(key,false,message.event==='session.delta'?message:undefined,ownTurn);
    },state,{env:coreEnvironment(session,options.env),route,openAgent:options.openAgent,
        onModels:(machine,provider,models,complete)=>catalogs.accept(machine,provider,models,complete),
        refreshModels:(machine,provider,load)=>{void catalogs.refresh(machine,provider,load,true);}});
    const prior=new Map<string,any[]>();
    function save(key:string){
        store.replaceTimeline(key,[...(prior.get(key)??[]),...state.snapshot(key).items.filter(i=>!i.pending)]);
    }
    function choices(t:Target){
        const s=state.snapshot(t.key),ask=s.asks[0] as any;
        const actions=new Map<string,{label:string;run:(value:string)=>Promise<unknown>}>();
        const args=[t.machine,t.provider,t.id] as const;
        if(ask){
            const add=(id:string,label:string,answer:any)=>actions.set(JSON.stringify([ask.id,id]),{label,run:async ()=>{
                return manager.answer(...args,String(ask.id),answer);
            }});
            for(const c of ask.choices??[])add(c.id,c.label,{choice:c.id});
            for(const v of ask.options??[])add(v,v,{value:v});
            if(ask.kind==='confirm'){add('yes','确认',{confirmed:true});add('no','拒绝',{confirmed:false});}
            add('cancel','取消请求',{cancelled:true});
        }else if(s.phase==='idle'||s.phase==='error'){
            if(s.queue.length)actions.set('resume',{label:'继续队列',run:()=>manager.queueOp(t.key,'resume','')});
        }
        return actions;
    }
    function refresh(){
        if(closing)return;
        const inventories=machines.flatMap(m=>agents.map(agent=>catalogs.view(m.id,agent)));
        const registered=registeredProjects(store);
        const paths=new Map(registered.map(p=>[p.workspaceId,p.cwd]));
        const projects=registered.map(p=>({machine:p.machine,path:p.cwd,name:p.name,favorite:p.pinned,collapsed:p.collapsed}));
        const sessions=[...targets.values()].sort((a,b)=>b.updatedAt-a.updatedAt||a.key.localeCompare(b.key)).map(t=>{
            const s=state.snapshot(t.key);
            const online=machines.some(m=>m.id===t.machine&&m.online);
            const status=!online?'unknown':s.asks.length?'blocked':s.phase==='starting'?'working':s.phase;
            const actions=online?[...choices(t)].map(([id,a])=>[id,a.label]):[];
            if(access.get(t.key)?.writeState==='writable'&&(!online||!manager.owns(t.key))){
                access.set(t.key,{writeState:'unavailable',writeReason:online?'连接已释放，请重新检查':'机器离线'});
            }
            const write=online?(access.get(t.key)??{writeState:'checking',writeReason:'正在检查会话…'}):{writeState:'unavailable',writeReason:'机器离线'};
            const saved=manager.savedSettings(t.key);
            const model=s.settings.model??saved.model;
            const row=inventories.find(i=>i.machine===t.machine&&i.agent===t.provider)?.models.find(m=>m.id===model);
            const settings={...saved,...s.settings,model,confirmed:manager.owns(t.key)&&!!s.settings.model,
                reasoning:manager.supportsThinking(t.key)?row?.reasoning??[]:[],usage:s.usage};
            const questionnaire=online?questions(s.asks[0]):undefined;
            const cwd=paths.get(workspaceId(t.machine,t.cwd)??'')??t.cwd;
            return {machineId:t.machine,id:t.key,agent:t.provider,title:t.title,cwd,status,updatedAt:Math.trunc(t.updatedAt),actions,settings,...write,questionnaire,
                capabilities:write.writeState!=='writable'?['timeline']:['timeline',...(actions.length?['choose']:[]),...(status==='blocked'?[]:['send','put','setting',...(status==='working'?['interrupt']:[])])]};
        });
        publish({type:'snapshot',machines,sessions,projects,catalogs:inventories.filter(i=>i.models.length||i.failed||i.refreshing)});
    }
    function load(machine:string,provider:Provider){
        for(const s of store.listSessions(machine,provider)){
            const key=sessionKey(machine,provider,s.id);
            if(!targets.has(key))targets.set(key,{...s,key,machine,provider,cwd:s.cwd??''});
        }
    }
    function index(t:Target){
        const other=store.listSessions(t.machine,t.provider).filter(s=>s.id!==t.id);
        store.replaceProfile(t.machine,t.provider,[{...t,pinned:false,projectKey:t.cwd,projectName:basename(t.cwd),projectRank:0,threadRank:null},...other]);
        targets.set(t.key,t);
    }
    const indexed=new Set<string>();
    async function discover(machine:string){
        for(const provider of agents){
            if(closing)return;
            if(machine!=='local' && provider==='cursor')continue;
            try{
                const found=machine==='local'?readLocalHistory(provider,home):await (provider==='pi'?readRemotePiHistory:readRemoteCodexHistory)(await manager.coreConnection(),route(machine));
                if(closing)return;
                const old=store.listSessions(machine,provider);
                const identity=(s:{path?:string;id:string})=>provider==='pi'?s.path??s.id:s.id;
                const merged=new Map<string,(typeof found)[number]>(old.map(s=>[identity(s),s]));
                for(const s of found){
                    const prior=merged.get(identity(s));
                    if(prior&&prior.updatedAt>=s.updatedAt)continue;
                    const row={...s,id:prior?.id??s.id};
                    merged.set(identity(s),row);
                    const live=targets.get(sessionKey(machine,provider,row.id));
                    if(live)Object.assign(live,{updatedAt:row.updatedAt,title:row.title,cwd:row.cwd??''});
                }
                if(found.length)store.replaceProfile(machine,provider,[...merged.values()]);
                load(machine,provider);refresh();
            }catch{indexed.delete(machine);}
        }
    }
    let timer:NodeJS.Timeout;
    async function poll(){
        try{
            const core=await manager.coreConnection();
            const list=await core.request<any>('machine.list',{});
            if(closing)return;
            machines=[{id:'local',name:'本机',online:true},...list.machines.filter((m:any)=>m.id&&m.id!=='local').map((m:any)=>({id:m.id,name:m.name,online:m.state==='connected'}))];
            for(const m of machines){
                if(!m.online){indexed.delete(m.id);continue;}
                if(indexed.has(m.id))continue;
                indexed.add(m.id);
                for(const p of agents)load(m.id,p);
                void discover(m.id);
            }
            for(const key of readers.keys()){
                const t=targets.get(key);
                if(!t||!machines.some(m=>m.id===t.machine&&m.online))continue;
                if(access.get(key)?.writeReason==='机器离线')void check(t,true).catch(()=>{});
                else manager.touch(key);
            }
        }catch{machines=machines.map(m=>({...m,online:false}));indexed.clear();}
        if(!closing){refresh();timer=setTimeout(poll,5000);}
    }
    const loading=new Map<string,Promise<void>>();
    function history(t:Target){
        if(prior.has(t.key))return;
        if(!loading.has(t.key))loading.set(t.key,(async()=>{
            const saved=store.getTimeline(t.key);
            if(saved.length){prior.set(t.key,saved);return;}
            const s=store.getSession(t.machine,t.id,t.provider);
            if(!s)throw Error('缺少历史记录');
            const items=t.machine==='local'?readSessionPreview(s,1000,home):s.path && t.provider!=='cursor'?
                (await (t.provider==='pi'?readRemotePiPreview:readRemoteCodexPreview)(await manager.coreConnection(),route(t.machine),s.path,1000)).items:[];
            prior.set(t.key,items);
        })().finally(()=>loading.delete(t.key)));
        return loading.get(t.key);
    }
    const watch:Subscription=async ({machineId,sessionId:key,signal,emit,history:older})=>{
        const t=targets.get(key);
        if(!t||t.machine!==machineId)return;
        if(signal.aborted)return;
        const active=readers.get(key)??new Set<AbortSignal>();
        active.add(signal);readers.set(key,active);
        signal.addEventListener('abort',()=>{active.delete(signal);if(!active.size)readers.delete(key);},{once:true});
        const resume=()=>{if(!closing&&!signal.aborted&&machines.some(m=>m.id===machineId&&m.online))void check(t,true).catch(()=>{});};
        if(manager.owns(key))resume();
        else {
            const timer=setTimeout(resume,150);
            signal.addEventListener('abort',()=>clearTimeout(timer),{once:true});
        }
        // A failed preview must not end the subscription and cancel the pending writer check.
        let previewFailed=false;
        try{await history(t);}catch{previewFailed=true;}
        if(signal.aborted)return;
        let limit=100,previous:any[]=[];
        const positions=new Map<string,number>();
        function send(id:string,reset=false,delta?:{itemId:string;delta:string},ownTurn?:string){
            if(id!==key||signal.aborted)return;
            if(delta){
                const i=positions.get(delta.itemId);
                if(i!==undefined){
                    const row=previous[i];
                    row.text+=delta.delta;
                    if(i>=previous.length-limit)void emit({type:'timeline',reset:false,entries:[{...row}],stale:false}).catch(()=>listeners.delete(send));
                    return;
                }
            }
            const s=state.snapshot(key);
            const all=rows([...(prior.get(key)??[]),...s.items]);
            for(const ask of s.asks as any[]){
                const approval=ask.kind==='permission';
                all.push({kind:approval?'approval':'question',id:`ask:${ask.id}`,text:[ask.title,ask.message,ask.command,ask.cwd,...(ask.permissions??[])].filter(Boolean).join('\n')});
                for(const [i,c] of (ask.changes??[]).entries())all.push({kind:'approval_diff',id:`ask:${ask.id}:${i}`,name:c.path,text:c.diff||c.path||''});
            }
            if(s.error&&access.get(key)?.writeState==='writable')all.push({kind:'notice',id:'error',text:s.error.message});
            if(!reset)limit+=Math.max(0,all.length-previous.length);
            const start=Math.max(0,all.length-limit);
            reset ||= all.length<previous.length||previous.some((v,i)=>v.id!==all[i]?.id);
            const entries=all.slice(start).filter((v,i)=>reset||JSON.stringify(v)!==JSON.stringify(previous[start+i]));
            previous=all;
            positions.clear();
            all.forEach((row,i)=>positions.set(row.id,i));
            if(reset||entries.length||ownTurn)void emit({type:'timeline',reset,entries,stale:false,hasMore:start>0,ownTurn}).catch(()=>listeners.delete(send));
        }
        older(()=>{
            const end=Math.max(0,previous.length-limit);limit+=100;
            void emit({type:'timeline',reset:false,prepend:true,entries:previous.slice(Math.max(0,end-100),end),hasMore:end>100,stale:false}).catch(()=>{});
        });
        listeners.add(send);
        if(previewFailed)void emit({type:'timeline',stale:true,reason:'record_not_found',reset:false,entries:[]}).catch(()=>listeners.delete(send));
        else send(key,true);
        await new Promise<void>(resolve=>signal.addEventListener('abort',()=>{listeners.delete(send);resolve();},{once:true}));
    };
    async function dispatch(r:any){
        try{
            const machine=r.machineId;
            if(r.type==='project'){
                if(!machines.some(m=>m.id===machine))throw Error('机器不存在');
                const result=await projectRequest(store,`project.${r.op}`,{...r,machine},async(id,path,browse)=>{
                    const core=await manager.coreConnection();
                    const script=`import json,os,sys
p=sys.argv[1]
if not os.path.isdir(p):sys.exit(1)
print(json.dumps(sorted([d.path for d in os.scandir(p) if d.is_dir() and not d.name.startswith('.')])[:200] if sys.argv[2]=='1' else []))`;
                    const reply=await core.request<any>('machine.exec',{on:route(id),argv:['python3','-I','-c',script,path,browse?'1':'0'],timeout:10},15000);
                    if(reply.code!==0||reply.truncated)throw Error('远端目录不可用');
                    return JSON.parse(Buffer.from(reply.stdout,'base64').toString());
                });
                if(r.op==='browse')return {ok:true,type:'directories',paths:result};
                refresh();return {ok:true,type:'project',path:result};
            }
            if(!machines.some(m=>m.id===machine&&m.online))throw Error('机器离线');
            const t=targets.get(r.sessionId);
            if(r.sessionId&&t?.machine!==machine)throw Error('会话不属于当前机器');
            if(t&&r.type==='check'){await check(t,true);return {ok:true,type:'check'};}
            if(t&&['send','put','setting','queue'].includes(r.type)){
                if(checks.has(t.key))throw Error('会话仍在检查，请稍后发送');
                await check(t);
            }
            if(t&&r.type==='setting'){
                if(!['set_model','set_permission_mode','set_thinking'].includes(r.op)||!r.value)throw Error('设置不可用');
                if(r.op==='set_thinking'){
                    const current=state.snapshot(t.key).settings.model;
                    const choice=catalogs.view(machine,t.provider).models.find(m=>m.id===current);
                    if(!choice?.reasoning?.includes(r.value))throw Error('模型不支持该思考程度');
                }
                const payload=r.op==='set_model'?{modelId:r.value}:r.op==='set_thinking'?{level:r.value}:{mode:r.value};
                await manager.control(machine,t.provider,t.id,r.op,payload);
                const actual=state.snapshot(t.key).settings;
                if(actual.model&&r.op!=='set_permission_mode')catalogs.remember(machine,t.provider,actual.model,actual.thinking,r.op==='set_model');
                refresh();return {ok:true,type:'setting'};
            }
            if(r.type==='put'){
                const info=await stat(r.path);
                if(!info.isFile()||info.size>20*1024**2)throw Error('附件不可用或超过 20 MB');
                const path=machine==='local'?r.path:await stageRemoteAttachment(await manager.coreConnection(),route(machine),{path:r.path});
                return {ok:true,type:'put',path};
            }
            if(r.type==='models'){
                const provider=r.provider;
                if(!agents.includes(provider))throw Error('不支持此 Agent');
                if(r.model){catalogs.pick(machine,provider,r.model,r.thinking);return {ok:true,type:'models'};}
                await catalogs.refresh(machine,provider,async()=>{
                    const cwd=registeredProjects(store).find(p=>p.machine===machine&&p.cwd===r.cwd)?.cwd??
                        (machine==='local'?home:await manager.homeOf(machine));
                    try{
                        const rows=await manager.probeModels(machine,provider,cwd);
                        if(rows.length)return rows;
                    }catch(error){
                        if(catalogs.view(machine,provider).models.length)throw error;
                    }
                    // An installed file is a seed, never proof a previously listed model disappeared.
                    let seed;
                    if(machine==='local')seed=await localCatalog(provider,home);
                    else{
                        const conn=await manager.coreConnection();
                        const argv=provider==='cursor'?['cursor-agent','--list-models']:['python3','-c',remoteCatalogScript,provider];
                        const result=await conn.request<any>('machine.exec',{on:route(machine),argv,timeout:10},15000);
                        if(result.code!==0)throw Error('远端模型目录读取失败');
                        const output=Buffer.from(result.stdout,'base64').toString();
                        seed=provider==='cursor'?parseCatalog(provider,output):JSON.parse(output);
                    }
                    if(seed.length)catalogs.accept(machine,provider,seed,false);
                    return seed;
                },true);
                refresh();return {ok:true,type:'models',catalog:catalogs.view(machine,provider)};
            }
            if(r.type==='run'){
                const [program,...args]=r.argv;
                const provider=program==='cursor-agent'?'cursor':program;
                if(!agents.includes(provider))throw Error('不支持此 Agent');
                if(provider==='cursor'&&!options.openAgent)throw Error('Cursor 新建仅在模拟测试中开放');
                const text=args.pop();
                if(!text?.trim())throw Error('任务不能为空');
                const images=await photos(r.images);
                const cwd=r.cwd;
                if(!cwd)throw Error('请先选择项目');
                const created=await manager.create(machine,provider,undefined,cwd);
                const target={...created,machine,provider,title:text.slice(0,80),updatedAt:Date.now(),path:provider==='pi'?created.id:undefined};
                index(target);prior.set(created.key,[]);access.set(created.key,{writeState:'writable',writeReason:''});refresh();
                const model=args.indexOf('--model');
                if(model>=0)await manager.control(machine,provider,created.id,'set_model',{modelId:args[model+1]});
                if(r.thinking)await manager.control(machine,provider,created.id,'set_thinking',{level:r.thinking});
                if(provider==='codex'&&args.includes('--plan'))await manager.control(machine,provider,created.id,'set_permission_mode',{mode:'plan'});
                await manager.send(machine,provider,created.id,text,images,r.requestId);
                if(model>=0)catalogs.remember(machine,provider,args[model+1],r.thinking);
                return {ok:true,type:'run',sessionId:created.key};
            }
            if(!t)throw Error('会话不可用');
            const params=[machine,t.provider,t.id] as const;
            if(r.type==='send'){
                await history(t);
                if(state.snapshot(t.key).asks.length)throw Error('请先处理当前请求');
                const result=await manager.send(...params,r.text,await photos(r.images),r.requestId);
                t.updatedAt=Date.now();index(t);refresh();
                return {ok:true,type:'send',delivery:result.queued?'queued':'submitted'};
            }
            if(r.type==='queue'){
                const s=state.snapshot(t.key);
                if(s.asks.length||!['remove','up','down','promote'].includes(r.op)||!s.queue.some(q=>q.id===r.queueId))throw Error('队列操作已失效');
                await manager.queueOp(t.key,r.op,r.queueId);
            }
            else if(r.type==='answer'){
                const ask=state.snapshot(t.key).asks[0];
                const form=questions(ask);
                if(!form||r.askId!==form.id||!r.answers||Object.keys(r.answers).length!==form.questions.length)throw Error('问题已失效或回答不完整');
                for(const q of form.questions){
                    const values=r.answers[q.id];
                    if(!Array.isArray(values)||!values.length||(!q.multiSelect&&values.length!==1)||new Set(values).size!==values.length||values.some(v=>typeof v!=='string'||!v.trim()||(!q.allowOther&&!q.options.includes(v)))) throw Error('回答无效');
                }
                await manager.answer(...params,form.id,ask.kind==='questions'?{answers:r.answers}:{value:r.answers.value[0]});
            }
            else if(r.type==='interrupt')await manager.interrupt(...params);
            else if(r.type==='choose'){
                const selected=choices(t).get(r.choice);
                if(!selected)throw Error('操作已失效');
                await selected.run(r.value??'');
            }
            else throw Error('不支持的操作');
            return {ok:true,type:r.type};
        }catch(e){
            const t=targets.get(r.sessionId);
            if(t&&t.machine===r.machineId&&/already has an active writer|unauthorized|login required|sign in|refresh token/i.test(String(e)))deny(t,e);
            return {ok:false,error:t&&access.get(t.key)?.writeReason||(e instanceof Error?e.message.slice(0,240):'操作失败')};
        }
    }
    return {dispatch,watch,manager,state,store,catalogs,
        start(gw:{publish:typeof publish;delivery:typeof delivery}){publish=gw.publish;delivery=gw.delivery;return poll();},
        async close(){if(closing)return;closing=true;catalogs.close();clearTimeout(timer);for(const key of prior.keys())if(state.has(key))save(key);await manager.close();store.close();}};
}

function questions(ask:any){
    if(!ask||!['questions','input','editor'].includes(ask.kind))return;
    const fields=ask.kind==='questions'?ask.questions:[{id:'value',question:ask.message||ask.title,prefill:ask.prefill}];
    if(!fields?.length)return;
    return {id:String(ask.id),questions:fields.map((q:any)=>({id:q.id,question:q.question,
        options:(q.options??[]).map((o:any)=>o.label),multiSelect:!!q.multiSelect,allowOther:!!q.allowOther||!q.options?.length,
        multiline:ask.kind==='editor',prefill:q.prefill}))};
}
