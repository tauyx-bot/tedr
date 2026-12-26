import { createServer, type Socket } from 'node:net';
import { controls, type ControlRequest } from './controls.ts';
import { open } from 'node:fs/promises';
import { basename, dirname, isAbsolute } from 'node:path';
import { diagnostic } from './diagnostics.ts';
import type { TimelineEvent } from './timeline.ts';
import { outbox, type OutboxItem } from './outbox.ts';

export type Subscription = (options: {machineId:string;sessionId:string;latest:()=>Snapshot;
    history:(onRequest:()=>void)=>void;
    signal:AbortSignal;emit:(event:TimelineEvent)=>Promise<void>})=>Promise<void>;

async function controlRequest(query: ControlRequest & { path?: string }, execute: ReturnType<typeof controls>) {
    if (query?.type !== 'put') return execute(query);
    if (!query.path || typeof query.path !== 'string' || !isAbsolute(query.path))
        return {ok:false,error:'invalid_request'};
    const file = await open(query.path, 'r');
    try {
        const stat = await file.stat();
        if (!stat.isFile()) return {ok:false,error:'invalid_request'};
        if (stat.size > 8 * 1024 ** 2) return {ok:false,error:'too_large'};
        const bytes = Buffer.alloc(stat.size);
        let offset = 0;
        while (offset < bytes.length) {
            const {bytesRead} = await file.read(bytes,offset,bytes.length-offset,offset);
            if (!bytesRead) return {ok:false,error:'file_changed'};
            offset += bytesRead;
        }
        return execute({type:'put', machineId:query.machineId, sessionId:query.sessionId,
            requestId:query.requestId, name:basename(query.path), data:bytes.toString('base64')});
    } finally { await file.close(); }
}

export type Snapshot = {
    type: 'snapshot';
    machines: { id: string; name: string; online: boolean }[];
    sessions: { id: string; machineId: string; title: string; status: string; agent?:string; time?:string;
        cwd: string; capabilities: string[] }[];
};

export function gateway(token: string, initial: Snapshot, store?: ReturnType<typeof import('./drafts.ts').drafts>, session?:string,
    simulate?: (request: ControlRequest) => Promise<unknown>,watch?:Subscription,
    preferences?: ReturnType<typeof import('./drafts.ts').drafts>, queueFile?: string) {
    if (!token.trim()) throw new Error('TEDR_TOKEN required');
    const peers = new Set<Socket>();
    const sockets = new Set<Socket>();
    let current = JSON.stringify(initial) + '\n';
    let latest = initial;
    const control = session ? controls(session,()=>latest) : undefined;
    function delivery(item: OutboxItem, restore=false) {
        const {machineId,sessionId,requestId,delivery}=item;
        return JSON.stringify({type:'delivery',machineId,sessionId,requestId,delivery,
            preview:item.text.slice(0,96),error:item.error,restore:restore?item.text:undefined})+'\n';
    }
    const queue=control && queueFile ? outbox({file:queueFile,latest:()=>latest,control,
        onError:err=>diagnostic(dirname(queueFile),'outbox',err),
        onChange:item=>{
            const failed=item.delivery==='failed';
            if (failed && store) void store([item.machineId,item.sessionId,item.text],true)
                .catch(err=>diagnostic(dirname(queueFile),'outbox',err));
            const frame=delivery(item,failed);
            for(const peer of peers) {
                if(peer.writableLength>8*1024**2) peer.destroy();
                else peer.write(frame);
            }
        }}) : undefined;
    if(queue && queueFile) void queue.catch(err=>diagnostic(dirname(queueFile),'outbox',err));
    async function dispatch(request:ControlRequest & {path?:string}) {
        if (!control) return simulate!(request);
        if (!queue || request?.type!=='send') return controlRequest(request,control);
        const target=latest.sessions.find(s=>s.machineId===request.machineId && s.id===request.sessionId);
        if (!target?.capabilities.includes('send') || target.status==='blocked') return {ok:false,error:'blocked'};
        const item=await (await queue).enqueue(request);
        return {ok:true,type:'send',delivery:item.delivery,requestId:item.requestId};
    }
    const server = createServer(socket => {
        sockets.add(socket);
        let input = Buffer.alloc(0);
        const deadline = setTimeout(() => socket.destroy(), 5000);
        socket.on('error', () => socket.destroy());
        socket.on('close', () => {
            clearTimeout(deadline);
            peers.delete(socket);
            sockets.delete(socket);
        });
        socket.on('data', chunk => {
            if (peers.has(socket) || input.length + chunk.length > 8192) return socket.destroy();
            input = Buffer.concat([input, chunk]);
            const end = input.indexOf(10);
            if (end < 0) return;
            if (end !== input.length - 1) return socket.destroy();
            clearTimeout(deadline);
            let hello;
            try { hello = JSON.parse(input.toString()); } catch { return socket.destroy(); }
            if (hello?.type !== 'hello') return socket.destroy();
            if (hello.version !== 2) {
                socket.removeAllListeners('data');
                socket.end('{"type":"incompatible","version":2}\n', () => socket.destroy());
                return;
            }
            if (hello.token !== token) return socket.destroy();
            if (hello.channel==='restart' && session && hello.pid===process.pid) {
                server.close();
                for (const peer of sockets) {
                    if (peers.has(peer) || peer===socket) peer.end('{"type":"restart"}\n');
                    else peer.destroy();
                }
                return;
            }
            if (hello.channel === 'timeline') {
                const {machineId,sessionId}=hello;
                const valid=()=>latest.sessions.some(s=>s.id===sessionId && s.machineId===machineId && s.capabilities.includes('timeline'));
                if (!watch || !valid()) return socket.destroy();
                const stop=new AbortController();
                socket.removeAllListeners('data');
                let older:(()=>void)|undefined;
                let pending='';
                socket.setEncoding('utf8').on('data',part=>{
                    pending+=part;
                    if (pending.length>256) return socket.destroy();
                    const lines=pending.split('\n');
                    pending=lines.pop()??'';
                    for(const line of lines){
                        if (!valid() || line!=='{"type":"history"}' || !older) return socket.destroy();
                        older();
                    }
                });
                socket.once('close',()=>stop.abort());
                socket.write('{"type":"ready","version":2}\n');
                const emit=async(event:TimelineEvent)=>{
                    if (!valid() || socket.destroyed) throw Error('inactive session');
                    const data=JSON.stringify(event)+'\n';
                    if (Buffer.byteLength(data)>16*1024**2) throw Error('oversized timeline');
                    await new Promise<void>((resolve,reject)=>socket.write(data,err=>err?reject(err):resolve()));
                };
                void watch({machineId,sessionId,latest:()=>latest,signal:stop.signal,emit,history:cb=>{older=cb;}})
                    .then(()=>socket.end('{"type":"end"}\n'),()=>socket.destroy());
                return;
            }
            if (hello.channel === 'control') {
                if (!control && !simulate) return socket.destroy();
                socket.removeAllListeners('data');
                socket.setTimeout(5000,()=>socket.destroy());
                socket.write('{"type":"ready","version":2}\n');
                let line='';
                socket.setEncoding('utf8').on('data', part=>{
                    line+=part;
                    if(line.length>2*1024**2) return socket.destroy();
                    if(!line.includes('\n')) return;
                    socket.removeAllListeners('data');
                    socket.setTimeout(90000);
                    let request;
                    try { request=JSON.parse(line); } catch { return socket.destroy(); }
                    const result=dispatch(request);
                    void result.then(value=>socket.end(JSON.stringify(value)+'\n'),
                        ()=>socket.end('{"ok":false,"error":"unavailable"}\n'));
                });
                return;
            }
            const storage = hello.channel === 'preferences' ? preferences : hello.channel === 'drafts' ? store : undefined;
            if (storage) {
                socket.removeAllListeners('data');
                socket.setTimeout(5000, () => socket.destroy());
                socket.write('{"type":"ready","version":2}\n');
                let line = '';
                socket.setEncoding('utf8').on('data', part => {
                    line += part;
                    if (line.length > 1024 ** 2) return socket.destroy();
                    if (!line.includes('\n')) return;
                    socket.removeAllListeners('data');
                    let query;
                    try { query = JSON.parse(line); } catch { return socket.destroy(); }
                    if (query?.type !== 'load' && !(query?.type === 'save' && query.row)) return socket.destroy();
                    void storage(query.type === 'save' ? query.row : undefined).then(
                        rows=>socket.end(JSON.stringify({rows})+'\n'),()=>socket.end('{"error":"draft_io"}\n'));
                });
                return;
            }
            if (hello.channel) return socket.destroy();
            peers.add(socket);
            socket.write('{"type":"ready","version":2}\n' + current);
            if (queue) void queue.then(q=>{
                if (!socket.destroyed) for(const row of q.list()) {
                    if (row.delivery!=='confirmed') socket.write(delivery(row));
                }
            }).catch(()=>{});
        });
    });
    server.maxConnections = 64;
    function publish(snapshot: Snapshot) {
        latest=snapshot;
        if(queue) void queue.then(q=>q.refresh()).catch(()=>{});
        const next = JSON.stringify(snapshot) + '\n';
        if (current === next) return;
        current = next;
        for (const peer of peers) {
            if (peer.writableLength > 8 * 1024 ** 2) peer.destroy();
            else peer.write(next);
        }
    }
    return { server, publish };
}
