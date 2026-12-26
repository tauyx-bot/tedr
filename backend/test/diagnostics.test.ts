import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempDisposableSync, readFileSync, readdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { diagnostic } from '../src/diagnostics.ts';

test('only the latest error summary is retained, without user data',t=>{
    const tmp=mkdtempDisposableSync(join(tmpdir(),'tedr-diag-'));
    t.after(()=>tmp.remove());
    const path=join(tmp.path,'diagnostic.log');
    diagnostic(tmp.path,'launcher',new Error('previous'));
    const err=Object.assign(new Error('private text and token'),{code:'ENOENT'});
    err.stack='Error: private text\n    at main (C:\\private\\main.ts:4:12)';
    diagnostic(tmp.path,'backend',err);
    assert.deepEqual(readdirSync(tmp.path),['diagnostic.log']);
    const line=readFileSync(path,'utf8');
    assert.doesNotMatch(line,/private|token/);
    assert.match(line,/^\S+ backend ENOENT\n$/);
});
