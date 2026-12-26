import assert from 'node:assert/strict';
import test from 'node:test';
import { coreEnvironment } from '../src/environment.ts';

test('default Herdr only on explicit desktop launch, tests use distinct sessions',()=>{
    const source={HC_SESSION:'previous',HC_SOCKET:'old',HC_TERMINAL_SOCKET:'old',HC_TERMINAL_ID:'t1',TEDR_TOKEN:'test',PATH:'ok'};
    assert.throws(()=>coreEnvironment('default',source));
    assert.throws(()=>coreEnvironment(' ',source));
    assert.deepEqual(coreEnvironment('test',source),{PATH:'ok',HC_SESSION:'test'});
    assert.deepEqual(coreEnvironment('default',{...source,TEDR_DESKTOP_CORE:'default'}),{PATH:'ok'});
    assert.equal(source.HC_SESSION,'previous');
});
