import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { Driver } from './driver.mjs';

const check = process.argv.includes('--check');
const root = join(import.meta.dirname,'../.test-artifacts');
mkdirSync(root,{recursive:true});
const dir = mkdtempSync(join(root,check?'memory-check-':'memory-7h-'));
const driver = new Driver(dir,'benchmark');
driver.env.TEDR_TEST_RELEASE='1';
const report = {check, status:'running', monitor:process.pid, samples:[]};
const save = ()=>writeFileSync(join(dir,'memory.json'),JSON.stringify(report,null,2));
const deadline = check ? 3000 : 7*3600*1000;
try {
    await driver.start();
    await driver.wait(t=>t.width===1920 && t.height===1080 && t.timelineRows===5000);
    const start=performance.now();
    report.pid=driver.app.pid;
    report.start=new Date().toISOString();
    for (;;) {
        if(driver.app.exitCode!==null || driver.app.signalCode) throw Error('window closed');
        const metrics=await driver.call('metrics');
        const bytes=Number(execFileSync('powershell.exe',['-NoProfile','-NonInteractive','-Command',
            `(Get-Process -Id ${report.pid} -ErrorAction Stop).WorkingSet64`],{windowsHide:true,timeout:10000,encoding:'utf8'}));
        if(!(bytes>0))throw Error('missing memory sample');
        const elapsed=Math.round(performance.now()-start);
        report.samples.push({elapsed,bytes,frame:metrics.frame});
        save();
        if(elapsed>=deadline) {
            report.status=check?'sampling verified':bytes<278_000_000?'passed':'failed';
            break;
        }
        await driver.call('scroll',['timeline',report.samples.length%2?'240':'-240']);
        await delay(Math.min(check?1000:60000,deadline-elapsed));
    }
} catch(e) {
    report.status='aborted';
    report.error=e.message;
    process.exitCode=1;
} finally {
    save();
    await driver.close();
    console.log(dir,report.status,report.samples.at(-1));
}
