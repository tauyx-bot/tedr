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
import {localCatalog,parseCatalog,remoteCatalogScript} from './runtime/catalog.ts';

type Provider=typeof agents[number];
type Target={machine:string;provider:Provider;id:string;key:string;title:string;cwd:string;updatedAt:number;path?:string};
const clock=(time:number)=>new Date(time).toLocaleTimeString('zh-CN',{hour:'2-digit',minute:'2-digit',hour12:false});
const agents=['codex','pi','cursor'] as const;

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
    keepImagesIn(join(root,'images'));
    const state=new SessionStateStore(randomUUID());
    const targets=new Map<string,Target>();
    const listeners=new Set<(key:string,reset:boolean,delta?:{itemId:string;delta:string})=>void>();
    const queued=new Map<string,Set<string>>();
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
        for(const cb of listeners)cb(key,false,message.event==='session.delta'?message:undefined);
    },state,{env:coreEnvironment(session,options.env),route,openAgent:options.openAgent,
        onModels:(machine,provider,models)=>{if(!closing){store.setPreference(`models:${machine}:${provider}`,models);refresh();}}});
    const prior=new Map<string,any[]>();
    function save(key:string){
        store.replaceTimeline(key,[...(prior.get(key)??[]),...state.snapshot(key).items]);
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
            if(state.has(t.key)){
                const setting=(id:string,label:string,op:string,payload:any)=>actions.set(id,{label,run:()=>manager.control(...args,op,payload)});
                if(t.provider==='codex'){
                    const plan=s.settings.permission==='plan';
                    setting('plan:'+plan,plan?'退出计划':'计划模式','set_permission_mode',{mode:plan?'read-only':'plan'});
                    setting('read','只读','set_permission_mode',{mode:'read-only'});
                    setting('write','工作区写入','set_permission_mode',{mode:'workspace-write'});
                }
                const models=store.getPreference<any[]>(`models:${t.machine}:${t.provider}`)??[];
                const model=models.find(m=>m.id===s.settings.model);
                for(const level of model?.reasoning??[])if(level!==s.settings.thinking)setting('effort:'+level,level,'set_thinking',{level});
                for(const m of models.filter(m=>m.id!==s.settings.model).slice(0,3))setting('model:'+m.id,m.name||m.id,'set_model',{modelId:m.id});
            }
        }
        return actions;
    }
    function refresh(){
        const sessions=[...targets.values()].sort((a,b)=>b.updatedAt-a.updatedAt).map(t=>{
            const s=state.snapshot(t.key);
            const online=machines.some(m=>m.id===t.machine&&m.online);
            const status=!online?'unknown':s.asks.length?'blocked':s.phase==='starting'?'working':s.phase;
            const actions=online?[...choices(t)].map(([id,a])=>[id,a.label]):[];
            const summary=[s.settings.model,s.settings.thinking,s.settings.permission,s.usage?`上下文 ${s.usage.used} / ${s.usage.limit}`:''].filter(Boolean).join(' · ');
            const questionnaire=online?questions(s.asks[0]):undefined;
            return {machineId:t.machine,id:t.key,agent:t.provider,title:t.title,cwd:t.cwd,status,time:clock(t.updatedAt),actions,summary,questionnaire,
                capabilities:['timeline',...(actions.length?['choose']:[]),...(!online||status==='blocked'?[]:['send','put',...(status==='working'?['interrupt']:[])])]};
        });
        publish({type:'snapshot',machines,sessions});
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
                const known=new Set(old.map(s=>provider==='pi'?s.path??s.id:s.id));
                const fresh=found.filter(s=>!known.has(provider==='pi'?s.path??s.id:s.id));
                if(fresh.length)store.replaceProfile(machine,provider,[...old,...fresh]);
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
        try{await history(t);}catch{await emit({type:'timeline',stale:true,reason:'record_not_found',reset:false,entries:[]});return;}
        if(signal.aborted)return;
        let limit=100,previous:any[]=[];
        const positions=new Map<string,number>();
        function send(id:string,reset=false,delta?:{itemId:string;delta:string}){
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
            if(s.error)all.push({kind:'assistant',id:'error',text:s.error.message});
            if(!reset)limit+=Math.max(0,all.length-previous.length);
            const start=Math.max(0,all.length-limit);
            reset ||= all.length<previous.length||previous.some((v,i)=>v.id!==all[i]?.id);
            const entries=all.slice(start).filter((v,i)=>reset||JSON.stringify(v)!==JSON.stringify(previous[start+i]));
            previous=all;
            positions.clear();
            all.forEach((row,i)=>positions.set(row.id,i));
            if(reset||entries.length)void emit({type:'timeline',reset,entries,stale:false,hasMore:start>0}).catch(()=>listeners.delete(send));
        }
        older(()=>{
            const end=Math.max(0,previous.length-limit);limit+=100;
            void emit({type:'timeline',reset:false,prepend:true,entries:previous.slice(Math.max(0,end-100),end),hasMore:end>100,stale:false}).catch(()=>{});
        });
        listeners.add(send);send(key,true);
        await new Promise<void>(resolve=>signal.addEventListener('abort',()=>{listeners.delete(send);resolve();},{once:true}));
    };
    async function dispatch(r:any){
        try{
            const machine=r.machineId;
            if(!machines.some(m=>m.id===machine&&m.online))throw Error('机器离线');
            const t=targets.get(r.sessionId);
            if(r.sessionId&&t?.machine!==machine)throw Error('会话不属于当前机器');
            if(r.type==='put'){
                const info=await stat(r.path);
                if(!info.isFile()||info.size>20*1024**2)throw Error('附件不可用或超过 20 MB');
                const path=machine==='local'?r.path:await stageRemoteAttachment(await manager.coreConnection(),route(machine),{path:r.path});
                return {ok:true,type:'put',path};
            }
            if(r.type==='models'){
                const provider=r.provider;
                if(!agents.includes(provider))throw Error('不支持此 Agent');
                const key=`models:${machine}:${provider}`;
                let models=store.getPreference<any[]>(key)??[];
                if(!models.length){
                    if(machine==='local')models=await localCatalog(provider,home);
                    else{
                        const conn=await manager.coreConnection();
                        const argv=provider==='cursor'?['cursor-agent','--list-models']:['python3','-c',remoteCatalogScript,provider];
                        const result=await conn.request<any>('machine.exec',{on:route(machine),argv,timeout:10},15000);
                        if(result.code!==0)throw Error('远端模型目录读取失败');
                        const output=Buffer.from(result.stdout,'base64').toString();
                        models=provider==='cursor'?parseCatalog(provider,output):JSON.parse(output);
                    }
                    if(models.length)store.setPreference(key,models);
                }
                return {ok:true,type:'models',models:models.map(m=>m.id)};
            }
            if(r.type==='run'){
                const [program,...args]=r.argv;
                const provider=program==='cursor-agent'?'cursor':program;
                if(!agents.includes(provider))throw Error('不支持此 Agent');
                if(provider==='cursor'&&!options.openAgent)throw Error('Cursor 新建仅在模拟测试中开放');
                const text=args.pop();
                if(!text?.trim())throw Error('任务不能为空');
                const images=await photos(r.images);
                const cwd=r.cwd||(machine==='local'?home:await manager.homeOf(route(machine)));
                const created=await manager.create(machine,provider,undefined,cwd);
                const target={...created,machine,provider,title:text.slice(0,80),updatedAt:Date.now(),path:provider==='pi'?created.id:undefined};
                index(target);prior.set(created.key,[]);refresh();
                const model=args.indexOf('--model'), mode=args.indexOf('--sandbox');
                if(model>=0)await manager.control(machine,provider,created.id,'set_model',{modelId:args[model+1]});
                if(provider==='codex'&&mode>=0)await manager.control(machine,provider,created.id,'set_permission_mode',{mode:args[mode+1]});
                await manager.send(machine,provider,created.id,text,images,r.requestId);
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
        }catch(e){return {ok:false,error:e instanceof Error?e.message.slice(0,240):'操作失败'};}
    }
    return {dispatch,watch,manager,state,store,
        start(gw:{publish:typeof publish;delivery:typeof delivery}){publish=gw.publish;delivery=gw.delivery;return poll();},
        async close(){if(closing)return;closing=true;clearTimeout(timer);for(const key of prior.keys())if(state.has(key))save(key);await manager.close();store.close();}};
}

function questions(ask:any){
    if(!ask||!['questions','input','editor'].includes(ask.kind))return;
    const fields=ask.kind==='questions'?ask.questions:[{id:'value',question:ask.message||ask.title,prefill:ask.prefill}];
    if(!fields?.length)return;
    return {id:String(ask.id),questions:fields.map((q:any)=>({id:q.id,question:q.question,
        options:(q.options??[]).map((o:any)=>o.label),multiSelect:!!q.multiSelect,allowOther:!!q.allowOther||!q.options?.length,
        multiline:ask.kind==='editor',prefill:q.prefill}))};
}
