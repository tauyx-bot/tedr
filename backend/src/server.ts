import { createServer, type Socket } from 'node:net';
export type Subscription = (options: {machineId:string;sessionId:string;latest:()=>Snapshot;
    history:(onRequest:()=>void)=>void;signal:AbortSignal;emit:(event:unknown)=>Promise<void>})=>Promise<void>;

export type Snapshot = {
    catalogs?: ReturnType<import('./runtime/model-catalog.ts').ModelCatalog['view']>[];
    projects?: {machine:string;path:string;name:string;favorite:boolean;collapsed:boolean}[];
    type: 'snapshot';
    machines: { id: string; name: string; online: boolean }[];
    sessions: { id: string; machineId: string; title: string; status: string; agent?:string; time?:string;
        cwd: string; capabilities: string[] }[];
};

export function gateway(token: string, initial: Snapshot, store?: ReturnType<typeof import('./drafts.ts').drafts>, session?:string,
    dispatch?: (request:any) => Promise<unknown>, watch?:Subscription,
    preferences?: ReturnType<typeof import('./drafts.ts').drafts>) {
    if (!token.trim()) throw new Error('TEDR_TOKEN required');
    const peers = new Set<Socket>();
    const sockets = new Set<Socket>();
    let current = JSON.stringify(initial) + '\n';
    let latest = initial;
    const deliveries=new Map<string,any>();
    function delivery(row:any) {
        if(row.delivery==="queued") deliveries.set(row.requestId,row); else deliveries.delete(row.requestId);
        for(const peer of peers) peer.write(JSON.stringify(row)+"\n");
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
                const emit=async(event:unknown)=>{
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
                if (!dispatch) return socket.destroy();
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
            for(const row of deliveries.values()) socket.write(JSON.stringify(row)+"\n");
        });
    });
    server.maxConnections = 64;
    function publish(snapshot: Snapshot) {
        latest=snapshot;
        const next = JSON.stringify(snapshot) + '\n';
        if (current === next) return;
        current = next;
        for (const peer of peers) {
            if (peer.writableLength > 8 * 1024 ** 2) peer.destroy();
            else peer.write(next);
        }
    }
    return { server, publish, delivery };
}
