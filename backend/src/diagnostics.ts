import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

export function diagnostic(root:string, component:'backend'|'launcher'|'outbox', error:unknown) {
    try {
        mkdirSync(root,{recursive:true,mode:0o700});
        const code=(error as NodeJS.ErrnoException)?.code ?? '';
        const reason=/^E[A-Z_]{2,40}$/.test(code) ? code : error instanceof SyntaxError ? 'SyntaxError' : 'Error';
        writeFileSync(join(root,'diagnostic.log'),`${new Date().toISOString()} ${component} ${reason}\n`,{mode:0o600});
    } catch { /* An unavailable log directory must not mask the original error. */ }
}
