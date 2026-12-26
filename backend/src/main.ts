import { readFile } from 'node:fs/promises';
import { gateway } from './server.ts';
import { drafts } from './drafts.ts';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { desktop } from './desktop.ts';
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
const runtime=session?desktop(root,session):null;
const gw=gateway(process.env.TEDR_TOKEN ?? '', initial, store, session,runtime?.dispatch,runtime?.watch,
    drafts(join(root, demo ? 'demo-preferences.json' : 'preferences.json')));
const {server}=gw;
server.listen(port, '127.0.0.1', () => {
    const address=server.address();
    if (address && typeof address !== 'string') process.send?.({port:address.port,version:2});
    if (runtime) {
        void runtime.start(gw);
        const stop=()=>void runtime.close().finally(()=>process.exit());
        server.once('close',stop);
        process.once('SIGINT',stop);
        process.once('SIGTERM',stop);
    }
});
