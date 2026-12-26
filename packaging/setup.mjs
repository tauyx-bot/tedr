import { constants, copyFileSync, createReadStream, existsSync, lstatSync, mkdirSync, mkdtempDisposableSync,
    readFileSync, renameSync, unlinkSync, writeFileSync } from 'node:fs';
import { basename, dirname, join, resolve } from 'node:path';
import { createHash, randomUUID } from 'node:crypto';
import { spawnSync } from 'node:child_process';

export const runtime = {
    'runtime/node.exe': 'b1ace379282a421fdd144e7b4b6870bec23daba268f8919e3405b307d7c5500e',
    'runtime/LICENSE': '1566d3e45ef9276ddbf693d9eb7e4fa60d25261c13f9feebb800158294d88cc8',
};
export function version(value) {
    if (typeof value !== 'string' || !/^v?\d+\.\d+\.\d+(?:-[a-z0-9]+(?:[.-][a-z0-9]+)*)?$/i.test(value)
        || value.length > 64) throw Error('Invalid release version');
    return value;
}

export async function sha256(file) {
    const hash = createHash('sha256');
    for await (const bytes of createReadStream(file)) hash.update(bytes);
    return hash.digest('hex');
}

function directory(path) {
    if (!lstatSync(path).isDirectory()) throw Error(`Not a plain directory: ${path}`);
}

function plain(base, name) {
    if (!/^[a-z0-9_-][a-z0-9_.-]*(?:\/[a-z0-9_-][a-z0-9_.-]*)*$/i.test(name)
        || /\.(?:\/|$)/.test(name)) throw Error('Unsafe package path');
    const file = join(base, name);
    for (let p = dirname(file); p !== base; p = dirname(p)) directory(p);
    if (!lstatSync(file).isFile()) throw Error(`Not a regular file: ${name}`);
    return file;
}

function release(base) {
    return version(JSON.parse(readFileSync(plain(base, 'release.json'), 'utf8')).version);
}

async function verify(base, expected) {
    directory(base);
    const id = release(base);
    if (expected && id !== expected) throw Error('Release identity mismatch');
    const files = JSON.parse(readFileSync(plain(base, 'sha256.json'), 'utf8'));
    for (const name of ['release.json', 'tedr.exe', 'tedr.cmd', 'backend/launch.mjs', 'backend/src/main.ts',
        'setup.cmd', 'setup.mjs', 'THIRD_PARTY_NOTICES.md', ...Object.keys(runtime)]) {
        if (!Object.hasOwn(files, name)) throw Error(`Missing manifest entry: ${name}`);
    }
    for (const [name, digest] of Object.entries(files)) {
        if ((Object.hasOwn(runtime, name) && digest !== runtime[name]) || await sha256(plain(base, name)) !== digest)
            throw Error(`Checksum mismatch: ${name}`);
    }
    return { id, files };
}

function copy(source, dest, names) {
    for (const name of names) {
        const file = join(dest, name);
        mkdirSync(dirname(file), { recursive: true });
        copyFileSync(plain(source, name), file, constants.COPYFILE_EXCL);
    }
}

// The launcher IS the pointer: current and previous move in one same-directory rename.
function pointer(current, previous) {
    return `@rem tedr-v1 ${version(current)} ${previous ? version(previous) : '-'}\r\n` +
        `@setlocal DisableDelayedExpansion\r\n@"%~dp0versions\\${current}\\tedr.cmd"\r\n`;
}

function installed(root) {
    directory(root);
    directory(join(root, 'versions'));
    const text = readFileSync(plain(root, 'tedr.cmd'), 'utf8');
    const [, , current, prev] = text.split('\r\n')[0].split(' ');
    const previous = prev === '-' ? undefined : prev;
    if (text !== pointer(current, previous)) throw Error('Not a managed launcher');
    return { current, previous };
}

function launch(path) {
    const result = spawnSync(join(process.env.SystemRoot, 'System32', 'cmd.exe'), ['/d', '/v:off', '/c', 'tedr.cmd'],
        { cwd: path, stdio: 'inherit', windowsHide: true });
    if (result.error || result.status !== 0) throw Error('Launch failed; check status before retrying or rolling back');
}

async function activate(action, root, source) {
    const versions = join(root, 'versions');
    const lock = join(root, '.tedr-update.lock');
    writeFileSync(lock, String(process.pid), { flag: 'wx' });
    try {
        const state = action === 'install' ? {} : installed(root);
        let id;
        if (action === 'rollback') {
            if (!state.previous) throw Error('No previous release');
            id = state.previous;
            await verify(join(versions, id), id);
        } else {
            const pkg = await verify(source);
            id = pkg.id;
            const dest = join(versions, id);
            if (existsSync(dest)) {
                await verify(dest, id);
                if (await sha256(join(dest, 'sha256.json')) !== await sha256(join(source, 'sha256.json')))
                    throw Error('Version already exists with different content');
            } else {
                const stage = mkdtempDisposableSync(join(versions, '.stage-'));
                try {
                    copy(source, stage.path, [...Object.keys(pkg.files), 'sha256.json']);
                    await verify(stage.path, id);
                    renameSync(stage.path, dest);
                } finally { stage.remove(); }
            }
            if (id === state.current) return id;
        }
        const file = join(root, 'tedr.cmd');
        const temp = join(root, `.pointer-${randomUUID()}`);
        writeFileSync(temp, pointer(id, state.current), { flag: 'wx', flush: true });
        try {
            if (action !== 'install' && installed(root).current !== state.current) throw Error('Launcher changed');
            renameSync(temp, file);
        } catch (error) { unlinkSync(temp); throw error; }
        return id;
    } finally { unlinkSync(lock); }
}

async function main([action, ...args]) {
    const start = !args.includes('--no-start');
    const rest = args.filter(a => a !== '--no-start');
    if (!['install', 'update', 'rollback', 'start', 'status'].includes(action)
        || (rest.length && (rest.length !== 2 || rest[0] !== '--root' || !rest[1])))
        throw Error('setup.cmd install|update|rollback|start|status [--root DIR] [--no-start]');
    const root = resolve(rest[1] ?? join(process.env.LOCALAPPDATA, 'Programs', 'tedr'));
    if (!basename(root) || root.startsWith('\\\\')) throw Error('Expected a local application directory');
    const source = import.meta.dirname;
    let current;
    if (action === 'install') {
        if (existsSync(root)) throw Error('Install directory exists; use update for a managed installation');
        mkdirSync(dirname(root), { recursive: true });
        const stage = mkdtempDisposableSync(join(dirname(root), '.tedr-install-'));
        try {
            mkdirSync(join(stage.path, 'versions'));
            current = await activate(action, stage.path, source);
            renameSync(stage.path, root);
        } finally { stage.remove(); }
    } else {
        const state = installed(root);
        if (action === 'status') return console.log(JSON.stringify(state));
        if (action === 'start') {
            current = state.current;
            await verify(join(root, 'versions', current), current);
        } else current = await activate(action, root, source);
    }
    console.log(`tedr ${current}: ${root}`);
    if (start) launch(join(root, 'versions', current));
}

if (import.meta.main) main(process.argv.slice(2)).catch(error => {
    console.error(error.message);
    process.exitCode = 1;
});
