import { spawn, fork } from 'node:child_process';
import { createInterface } from 'node:readline';
import { once } from 'node:events';
import { randomUUID } from 'node:crypto';
import { join } from 'node:path';
import { createWriteStream } from 'node:fs';
import { setTimeout as delay } from 'node:timers/promises';

function receive(child, source, event, send, timeout = 10000) {
  return new Promise((resolve, reject) => {
    const done = (error, data) => {
      clearTimeout(timer);
      child.off('exit', exited);
      source.off(event, read);
      error ? reject(error) : resolve(data);
    };
    const exited = () => done(new Error('test process exited'));
    const timer = setTimeout(() => {
      child.kill(); // no request IDs: never reuse a timed-out stream
      done(new Error('test process timed out'));
    }, timeout);
    function read(message) {
      try {
        const reply = event === 'line' ? JSON.parse(message) : message;
        if (reply.ok === false) throw new Error(reply.error);
        done(null, reply.port ? reply : reply.data);
      } catch (err) { done(err); }
    }
    child.once('exit', exited);
    source.once(event, read);
    try { send?.(); } catch (err) { done(err); }
  });
}

async function terminate(child) {
  if (!child || child.exitCode !== null || child.signalCode !== null) return;
  const exited = once(child, 'exit');
  child.kill();
  await exited;
}

export class Driver {
  constructor(dir, fixture) {
    this.dir = dir;
    this.log = createWriteStream(join(dir, 'backend.log'));
    this.env = { ...process.env, TEDR_HOME: dir, TEDR_TOKEN: randomUUID(),
      HC_SESSION: `test${randomUUID().replaceAll('-', '')}`, TEDR_PORT: '0', TEDR_FIXTURE: fixture };
    delete this.env.HC_SOCKET;
    delete this.env.HC_TERMINAL_SOCKET;
    delete this.env.HC_TERMINAL_ID;
  }
  async backend() {
    const child = this.server = fork(join(import.meta.dirname, 'fixtures/server.mjs'), [], {
      silent: true, windowsHide: true, env: this.env,
    });
    child.stderr.pipe(this.log, {end:false});
    child.stdout.pipe(this.log, {end:false});
    const {port} = await receive(child, child, 'message');
    if (!Number.isInteger(port) || port < 1) throw new Error('invalid fixture port');
    this.env.TEDR_PORT = String(port);
  }
  async start() {
    await this.backend();
    await this.window();
  }
  async window() {
    const profile = this.env.TEDR_TEST_RELEASE==='1' ? 'release' : 'debug';
    const binary = join(import.meta.dirname, '../app/target',profile, profile==='release'?'tedr-automation.exe':'tedr.exe');
    const child = this.app = spawn(binary, ['--automation'], { env:this.env, windowsHide:true });
    child.stderr.pipe(this.log, {end:false});
    child.stdin.on('error', () => {});
    this.lines = createInterface({input:child.stdout});
    await once(child, 'spawn');
    return this.wait(t => /live/i.test(t.link));
  }
  async wait(predicate, timeout = 7000) {
    const until = Date.now() + timeout;
    let tree;
    do {
      tree = await this.call('tree');
      if (predicate(tree)) return tree;
      await delay(35);
    } while (Date.now() < until);
    throw new Error(`condition timed out: ${tree.link}, ${tree.nodes.map(n=>n.id).join(' ')}`);
  }
  async call(cmd, args = []) {
    if (cmd === 'restart') {
      await terminate(this.app);
      return this.window();
    }
    if (cmd === 'fault' && args[0] === 'backend-crash') {
      await terminate(this.server);
      return this.wait(t => /offline/i.test(t.link));
    }
    if (cmd === 'restart-backend') {
      await terminate(this.server);
      await this.backend();
      return this.wait(t => /live/i.test(t.link));
    }
    if (['fixture','state','reset','inject','fault'].includes(cmd)) {
      const p = this.server;
      if (!p.connected) throw new Error('backend disconnected');
      const result = await receive(p, p, 'message', () => p.send({cmd,args}));
      if (cmd === 'fixture') this.env.TEDR_FIXTURE = args[0];
      return result;
    }
    if (!['tree','click','type','key','hover','scroll','drag','screenshot','metrics'].includes(cmd)) {
      throw new Error(`unsupported: ${cmd}`);
    }
    const child = this.app;
    if (!child.stdin.writable) throw new Error('window closed');
    return receive(child, this.lines, 'line', () => child.stdin.write(JSON.stringify({cmd,args})+'\n'));
  }
  async close() {
    await Promise.all([terminate(this.app),terminate(this.server)]);
    this.log.end();
  }
}
