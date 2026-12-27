import { join } from 'node:path';
import { gateway } from '../../backend/src/server.ts';
import { drafts } from '../../backend/src/drafts.ts';
import { scene, statuses, records } from './scenes.mjs';

const { TEDR_HOME, TEDR_TOKEN, TEDR_FIXTURE, TEDR_PORT } = process.env;
if (!process.send || !TEDR_HOME?.trim()) throw new Error('fork IPC and isolated TEDR_HOME required');
const port = Number(TEDR_PORT || 0);
if (!Number.isInteger(port) || port < 0 || port > 65535) throw new Error('Invalid TEDR_PORT');
let model = scene(TEDR_FIXTURE || 'multi-machine');
const store = drafts(join(TEDR_HOME, 'fixture-drafts.json'));
const { server, publish } = gateway(TEDR_TOKEN || '', model.snapshot, store, undefined, simulate, watch,
    drafts(join(TEDR_HOME, 'fixture-preferences.json')));
const subscriptions = new Set();
async function watch({machineId,sessionId,signal,emit,history}) {
    const match=r=>r.machineId===machineId && r.sessionId===sessionId;
    const subscription={match,emit};
    subscriptions.add(subscription);
    try {
        let next=0;
        const entries=[];
        for (const r of model.backendOnly.filter(match)) {
            for(let i=0;i<(r.count??1);i++) {
                entries.push({id:`row-${++next}`,kind:r.kind==='message'||r.kind==='stream'?'assistant':r.kind,
                    image:r.image,
                    time:r.time,
                    text:r.count>1?`${r.text} ${i+1}`:r.text,
                    ...(['tool','result','diff'].includes(r.kind)?{callId:r.callId??'fixture-call',name:r.name??(r.kind==='diff'?'src/orders/Orders.tsx':'Shell')}:{})});
            }
        }
        let first=model.fixture.startsWith('paged-') ? Math.max(0,entries.length-100) : 0;
        history(()=>{
            const end=first;
            first=Math.max(0,first-100);
            void emit({type:'timeline',reset:false,stale:false,prepend:true,hasMore:first>0,entries:entries.slice(first,end)})
                .catch(()=>subscriptions.delete(subscription));
        });
        await emit({type:'timeline',reset:true,stale:false,hasMore:first>0,entries:entries.slice(first)});
        if (!signal.aborted) await new Promise(done=>signal.addEventListener('abort',done,{once:true}));
    } finally {subscriptions.delete(subscription);}
}
let serial = 0;
async function simulate(request) {
    if (!request || !delivered.machines.some(m=>m.id===request.machineId && m.online)) return {ok:false,error:'offline'};
    if(request.type==='project'){
        const projects=model.snapshot.projects??=[];
        const {machineId:machine,cwd:path,op}=request;
        const p=projects.find(v=>v.machine===machine&&v.path===path);
        if(op==='browse')return {ok:true,type:'directories',paths:['/home','/srv']};
        if(op==='add'&&!p)projects.push({machine,path,name:request.name||path.split(/[\\/]/).at(-1),favorite:false,collapsed:false});
        if(op==='remove'&&p)projects.splice(projects.indexOf(p),1);
        if(op==='update'&&p){p.name=request.name||p.name;p.favorite=request.pinned??p.favorite;p.collapsed=request.collapsed??p.collapsed;}
        update();return {ok:true,type:'project',path};
    }
    if(request.type==='models'){
        const {machineId:machine,provider:agent}=request;
        const catalogs=model.snapshot.catalogs??=[];
        let catalog=catalogs.find(c=>c.machine===machine&&c.agent===agent);
        if(!catalog){
            const models=agent==='cursor'?['auto','cursor-test']:['fixture','fixture-pro'];
            catalog={machine,agent,models:models.map(id=>({id,name:id,reasoning:['low','medium','high']}))};
            catalogs.push(catalog);
        }
        if(request.model){catalog.model=request.model;catalog.thinking=request.thinking;}
        update();return {ok:true,type:'models'};
    }
    if (request.type==='run') {
        if(['codex','pi','cursor-agent'].includes(request.argv?.[0]) && request.argv.length>1){
            const title=request.argv.at(-1);
            const id=`fixture-${++serial}`;
            const machineId=request.machineId;
            const agent=request.argv[0].replace('-agent','');
            model.snapshot.sessions.unshift({id,machineId,title,cwd:request.cwd??'',time:'刚刚',updatedAt:Date.now(),agent,
                status:'idle',capabilities:['timeline','send','put','interrupt']});
            const add=(kind,text,extra={})=>model.backendOnly.push({kind,text,machineId,sessionId:id,time:'18:39',...extra});
            add('user',title);
            add('thinking','先确认请求参数，再检查筛选回调是否更新了页码。');
            add('tool','src/orders/Orders.tsx',{name:'read',callId:'read'});
            add('tool','重置分页',{name:'edit',callId:'edit'});
            add('diff','@@ -31,2 +31,3 @@\n function onFilterChange(status: Status) {\n+  setPage(1);\n   setStatus(status);',{callId:'edit'});
            add('assistant','问题出在 `Orders.tsx`。筛选后仍然请求第 4 页，但新结果只有 2 页。\n\n```tsx\nfunction onFilterChange(status: Status) {\n  setPage(1);\n  setStatus(status);\n}\n```\n\n切换条件时回到第一页，就能看到新结果。');
            update();
            return {ok:true,type:'run',sessionId:id};
        }
        if (request.argv?.length!==1 || request.argv[0]!=='fixture') return {ok:false,error:'unsupported'};
        const id=`fixture-${++serial}`;
        model.snapshot.sessions.push({id,machineId:request.machineId,title:'Fixture',cwd:request.cwd??'/tmp',
            status:'idle',capabilities:['send','interrupt']});
        update();
        return {ok:true,type:'run',sessionId:id};
    }
    const s=model.snapshot.sessions.find(s=>s.machineId===request.machineId && s.id===request.sessionId);
    if(s&&request.type==='check'){s.writeState='writable';s.writeReason='';update();return {ok:true,type:'check'};}
    if(s&&request.type==='setting'){
        s.settings??={model:'fixture',reasoning:['low','medium','high'],thinking:'medium',permission:'read-only'};
        s.settings[{set_model:'model',set_thinking:'thinking',set_permission_mode:'permission'}[request.op]]=request.value;
        update();return {ok:true,type:'setting'};
    }
    if(s?.questionnaire&&request.type==='answer'&&request.askId===s.questionnaire.id){
        const a=request.answers;
        if(a.target?.[0]!=='测试环境'||a.checks?.join(',')!=='类型检查,单元测试'||a.note?.[0]!=='仅使用模拟数据')return {ok:false,error:'wrong_answers'};
        delete s.questionnaire;s.status='idle';s.capabilities=['timeline','send'];update();return {ok:true,type:'answer'};
    }
    if (!s || !s.capabilities.includes(request.type) || s.status==='blocked') return {ok:false,error:'blocked'};
    if(request.type==='send') {
        if(request.text==='test:occupied'){s.writeState='occupied';s.writeReason='此会话正在其他客户端中使用';update();return {ok:false,error:s.writeReason};}
        if(request.text==='test:failure') return {ok:false,error:'rejected'};
        if(request.text==='test:uncertain') return {ok:false,error:'unconfirmed'};
        if(model.fixture==='own-turn'){
            const entry={id:'own-prompt',kind:'user',text:request.text};
            for(const sub of subscriptions)if(sub.match({machineId:s.machineId,sessionId:s.id}))await sub.emit({type:'timeline',entries:[entry],reset:false,stale:false,ownTurn:entry.id});
        }
        s.status='working';
        update();
        return {ok:true,type:'send',delivery:'submitted',turn:1,started:true};
    }
    if(request.type==='interrupt') {
        if(s.status==='unknown' && !request.confirmUnknown) return {ok:false,error:'confirmation_required'};
        s.status='idle';
        update();
        return {ok:true,type:'interrupt',key:'esc',outcome:'idle'};
    }
    return {ok:false,error:'unsupported'};
}
const sockets = new Set();
server.on('connection', socket => {
    sockets.add(socket);
    socket.once('close', () => sockets.delete(socket));
});

const timers = new Set();
const offline = new Set();
let delay = 0;
let duplicate = false;
let reorder = false;
let delivered = view();
publish(delivered);

function view() {
    const copy = structuredClone(model.snapshot);
    for(const s of copy.sessions){s.writeState??='writable';s.settings??={model:'fixture',reasoning:['low','medium','high'],thinking:'medium',permission:'read-only',usage:{used:2000,limit:128000}};if(s.writeState==='writable'&&!s.capabilities.includes('setting'))s.capabilities.push('setting');}
    for (const m of copy.machines) {
        if (!offline.has(m.id)) continue;
        m.online = false;
        for (const s of copy.sessions.filter(s => s.machineId === m.id)) {
            s.status = 'unknown';
            s.capabilities = [];
        }
    }
    return copy;
}

function clear() {
    for (const timer of timers) clearTimeout(timer);
    timers.clear();
    delay = 0;
    duplicate = reorder = false;
    offline.clear();
}

function deliver(next) {
    const previous = delivered;
    delivered = next;
    publish(next);
    if (reorder) {
        publish(previous);
        publish(next);
    }
    if (duplicate) {
        // The gateway compares serialized frames. Change key order, not protocol fields.
        publish({ machines: next.machines, sessions: next.sessions, type: next.type });
    }
}

function update() {
    const next = view();
    if (!delay) return deliver(next);
    const timer = setTimeout(() => {
        timers.delete(timer);
        deliver(next);
    }, delay);
    timers.add(timer);
}

function machine(id) {
    const m = model.snapshot.machines.find(m => m.id === id);
    if (!m) throw new Error('Unknown machine');
    return m;
}

function fault([kind, value]) {
    switch (kind) {
        case 'delay':
        case 'latency':
            if (value !== undefined && !/^\d{1,5}$/.test(value)) throw new Error('Expected delay in ms');
            delay = Number(value ?? 500);
            return;
        case 'duplicate': duplicate = value !== 'off'; return;
        case 'reorder':
        case 'out-of-order': reorder = value !== 'off'; return;
        case 'machine-offline':
        case 'offline': offline.add(machine(value ?? 'linux').id); break;
        case 'machine-online':
        case 'online': {
            const m = machine(value ?? 'linux');
            offline.delete(m.id);
            m.online = true;
            break;
        }
        case 'disconnect':
            for (const socket of sockets) socket.destroy();
            return;
        case 'none':
        case 'clear': clear(); break;
        default: throw new Error('Unknown fault');
    }
    update();
}

function inject([kind, ...args]) {
    if(kind==='writer'){
        const s=model.snapshot.sessions[0];
        s.writeState=args[0];
        s.capabilities=args[0]==='checking'?['timeline']:['timeline','send','put','setting'];
        return update();
    }
    if (kind==='stream-size') {
        const n=Number(args[0]);
        if(!Number.isInteger(n)||n<1||n>102400) throw Error('Expected 1..102400 bytes');
        const s=model.snapshot.sessions[0];
        const text='sample output\n'.repeat(Math.ceil(n/14)).slice(0,n-1)+'!';
        for(const sub of subscriptions) if(sub.match({machineId:s.machineId,sessionId:s.id})) {
            void sub.emit({type:'timeline',reset:false,entries:[{id:'live-stream',kind:'assistant',text}],stale:false})
                .catch(()=>subscriptions.delete(sub));
        }
        return;
    }
    if (kind === 'offline' || kind === 'online') return fault([kind, ...args]);
    if(kind==='photo-update'){
        const image=scene('media').backendOnly[0].image;
        for(const sub of subscriptions)if(sub.match({machineId:'local',sessionId:'t1'})){
            void sub.emit({type:'timeline',reset:false,stale:false,entries:[{id:'row-5',kind:'image',text:'预览',image}]}).catch(()=>subscriptions.delete(sub));
        }
        return;
    }
    if (kind === 'rename') {
        if (!args[1]) throw new Error('Expected machine and name');
        machine(args[0]).name = args.slice(1).join(' ');
        return update();
    }
    const { sessions } = model.snapshot;
    const explicit = args.length >= 3;
    const s = explicit ? sessions.find(s => s.machineId === args[0] && s.id === args[1]) : sessions[0];
    if (!s) throw new Error('Unknown session');
    const text = args.slice(explicit ? 2 : 0).join(' ');
    if (kind === 'status' && statuses.includes(text)) s.status = text;
    else if (kind === 'title' && text) s.title = text;
    else if (kind === 'capabilities') s.capabilities = text.split(/[, ]+/).filter(Boolean);
    else if (records.includes(kind)) {
        if (model.backendOnly.length >= 128) throw new Error('Record limit');
        const record={ kind, machineId: s.machineId, sessionId: s.id, text };
        model.backendOnly.push(record);
        if(!s.capabilities.includes('timeline')) {
            s.capabilities.push('timeline');
            update();
        }
        for(const sub of subscriptions) if(sub.match(record)) {
            const entry={id:kind==='stream'?'live-stream':`injected-${model.backendOnly.length}`,
                kind:['stream','message'].includes(kind)?'assistant':kind,text};
            void sub.emit({type:'timeline',reset:false,entries:[entry],stale:false}).catch(()=>subscriptions.delete(sub));
        }
        return;
    } else throw new Error('Unknown injection or invalid value');
    update();
}

function command({ cmd, args = [] }) {
    if (!Array.isArray(args) || args.length > 32 || args.some(a => typeof a !== 'string' || a.length > 4096))
        throw new Error('Expected bounded string arguments');
    if (cmd === 'fixture' || cmd === 'reset') {
        const next = scene(cmd === 'reset' ? model.fixture : args[0] || 'multi-machine');
        clear();
        model = next;
        deliver(view());
    } else if (cmd === 'fault' || cmd === 'inject') {
        if (timers.size >= 32 && !(cmd === 'fault' && ['clear', 'none'].includes(args[0])))
            throw new Error('Pending update limit');
        if (cmd === 'fault') fault(args);
        else inject(args);
    } else if (cmd !== 'state') throw new Error('Unknown command');
    return { fixture: model.fixture, snapshot: delivered, backendOnly: model.backendOnly,
        faults: { delay, duplicate, reorder, offline: [...offline] }, pending: timers.size };
}

process.on('disconnect', () => {
    clear();
    server.close();
    for (const socket of sockets) socket.destroy();
});
process.on('message', message => {
    try { process.send({ ok: true, data: command(message) }); }
    catch (error) { process.send({ ok: false, error: error.message }); }
});
server.listen(port, '127.0.0.1', () => process.send({ port: server.address().port }));
