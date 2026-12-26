import test from 'node:test';
import assert from 'node:assert/strict';
import { copyFileSync, existsSync, mkdirSync, mkdtempDisposableSync, readFileSync, readdirSync,
    writeFileSync } from 'node:fs';
import { basename, dirname, join } from 'node:path';
import { execFileSync, spawnSync } from 'node:child_process';
import { build } from './build.mjs';
import { version, sha256, runtime } from './setup.mjs';

const repo = dirname(import.meta.dirname);
const system = join(process.env.SystemRoot, 'System32');
const text = path => readFileSync(path, 'utf8');

test('version cannot escape its release directory', () => {
    for (const id of ['.', '../a', 'x\\z', '1.2.3&dir', '1.2.3 ', '1.2.3:other', '1.2.3\n', null])
        assert.throws(() => version(id));
    assert.equal(version('1.2.3-rc.1'), '1.2.3-rc.1');
});

test('Windows ZIP and offline lifecycle without system Node or hc', async t => {
    const temp = mkdtempDisposableSync(join(import.meta.dirname, '.test-'));
    t.after(() => temp.remove());
    const src = join(temp.path, 'source');
    const home = join(temp.path, '用户 data');
    const root = join(home, 'Programs', 'tedr');
    const log = join(home, 'started.txt');
    const env = { SystemRoot: process.env.SystemRoot, ComSpec: join(system, 'cmd.exe'), PATH: system,
        USERPROFILE: home, LOCALAPPDATA: home, APPDATA: home, TEMP: home, TMP: home, TEDR_HOME: home, TEST_LOG: log };
    function run(cwd, cmd, ok = true) {
        const result = spawnSync(env.ComSpec, ['/d', '/v:off', '/c', cmd],
            { cwd, windowsHide: true, env, timeout: 30000, encoding: 'utf8' });
        assert.ifError(result.error);
        assert.equal(result.status === 0, ok, `${cmd}: ${result.stdout} ${result.stderr}`);
        return result.stdout.trim();
    }
    function put(name, content) {
        const path = join(src, name);
        mkdirSync(dirname(path), { recursive: true });
        writeFileSync(path, content);
    }
    mkdirSync(home);
    writeFileSync(join(home, 'drafts.json'), 'untouched');
    put('app/target/release/tedr.exe', 'not an executable');
    put('backend/launch.mjs', `import { appendFileSync, readFileSync } from 'node:fs';
        const {version} = JSON.parse(readFileSync(new URL('../release.json', import.meta.url)));
        appendFileSync(process.env.TEST_LOG, JSON.stringify([version, process.version, process.execPath])+'\\n');`);
    put('backend/test/secret.ts', 'excluded');
    put('backend/src/main.ts', 'throw Error("fixture only")');
    for(const d of ['core-client','runtime','providers','protocol','storage','history'])put(`backend/src/${d}/mock.ts`, 'export {};');
    for (const name of ['tedr.cmd', 'protocol/demo.json', 'THIRD_PARTY_NOTICES.md', 'app/THIRD_PARTY_NOTICES.md',
        'backend/UPSTREAM.md', 'COMPONENTS.md']) {
        mkdirSync(dirname(join(src, name)), { recursive: true });
        copyFileSync(join(repo, name), join(src, name));
    }
    for (const dir of readdirSync(join(repo, 'app/vendor'))) {
        for (const name of ['LICENSE', 'NOTICE', 'UPSTREAM.md']) {
            const path = `app/vendor/${dir}/${name}`;
            if (existsSync(join(repo, path))) put(path, text(join(repo, path)));
        }
    }
    async function unpack(id) {
        const archive = await build(id, src, join(temp.path, 'out'));
        assert.equal(text(archive + '.sha256').split(' ')[0], await sha256(archive));
        execFileSync(join(system, 'tar.exe'), ['-xf', archive], { cwd: temp.path, windowsHide: true });
        const pkg = join(temp.path, basename(archive, '.zip'));
        assert.deepEqual(JSON.parse(text(join(pkg, 'release.json'))), { version: id });
        assert.ok(!existsSync(join(pkg, 'backend/test')));
        for (const [name, digest] of Object.entries(runtime)) assert.equal(await sha256(join(pkg, name)), digest);
        return pkg;
    }
    const a = await unpack('1.0.0');
    const b = await unpack('1.1.0');
    const status = () => JSON.parse(run(a, 'setup.cmd status'));
    run(a, 'setup.cmd install');
    assert.deepEqual(status(), { current: '1.0.0' });
    run(a, 'setup.cmd install', false);
    run(a, 'setup.cmd rollback', false);
    const old = join(root, 'versions/1.0.0');
    writeFileSync(join(old, 'user.txt'), 'mine');
    const ptr = text(join(root, 'tedr.cmd'));
    const bad = join(b, 'tedr.exe');
    const good = readFileSync(bad);
    writeFileSync(bad, 'broken');
    run(b, 'setup.cmd update', false);
    assert.equal(text(join(root, 'tedr.cmd')), ptr);
    writeFileSync(bad, good);
    run(b, 'setup.cmd update');
    run(b, 'setup.cmd update --no-start');
    assert.deepEqual(status(), { current: '1.1.0', previous: '1.0.0' });
    run(root, 'tedr.cmd');
    run(b, 'setup.cmd rollback');
    assert.deepEqual(status(), { current: '1.0.0', previous: '1.1.0' });
    assert.equal(text(join(old, 'user.txt')), 'mine');
    assert.equal(text(join(home, 'drafts.json')), 'untouched');
    const calls = text(log).trim().split('\n').map(s => JSON.parse(s));
    assert.deepEqual(calls.map(c => c[0]), ['1.0.0', '1.1.0', '1.1.0', '1.0.0']);
    for (const [id, node, path] of calls) {
        assert.equal(node, 'v26.15.1');
        assert.equal(path, join(root, 'versions', id, 'runtime/node.exe'));
    }
    const custom = join(temp.path, 'other');
    mkdirSync(custom);
    writeFileSync(join(custom, 'tedr.cmd'), 'user-owned');
    run(a, 'setup.cmd install --root ..\\other', false);
    run(b, 'setup.cmd update --root ..\\other', false);
    assert.equal(text(join(custom, 'tedr.cmd')), 'user-owned');
});
