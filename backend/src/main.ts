import { readFile } from 'node:fs/promises';
import { gateway } from './server.ts';
import { drafts } from './drafts.ts';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { monitor, transport } from './herdr.ts';
import { watchTimeline } from './timeline.ts';
import { diagnostic } from './diagnostics.ts';

const port = Number(process.env.TEDR_PORT ?? 42871);
if (!Number.isInteger(port) || port < (process.send ? 0 : 1) || port > 65535) throw new Error('Invalid TEDR_PORT');
const demo = process.argv.includes('--demo');
const initial = demo
    ? JSON.parse(await readFile(new URL('../../protocol/demo.json', import.meta.url), 'utf8'))
    : { type: 'snapshot', machines: [], sessions: [] };
const root = process.env.TEDR_HOME || join(process.env.LOCALAPPDATA || homedir(), '.tedr');
process.on('uncaughtExceptionMonitor',error=>diagnostic(root,'backend',error));
const store = drafts(join(root, demo ? 'demo-drafts.json' : 'drafts.json'));
const session = demo ? undefined : process.env.HC_SESSION ?? 'tedr-isolated';
const hc = session === undefined ? null : transport(session);
const { server, publish } = gateway(process.env.TEDR_TOKEN ?? '', initial, store, session, undefined,
    hc ? options=>watchTimeline({...options,request:hc,root,home:homedir()}) : undefined,
    drafts(join(root, demo ? 'demo-preferences.json' : 'preferences.json')),join(root,'outbox.json'));
server.listen(port, '127.0.0.1', () => {
    const address=server.address();
    if (address && typeof address !== 'string') process.send?.({port:address.port,version:2});
    if (hc) {
        const stop = monitor(hc, publish);
        server.once('close',()=>{stop();process.exit(0);});
        process.once('SIGINT', () => process.exit());
        process.once('SIGTERM', () => process.exit());
    }
});
