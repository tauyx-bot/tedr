import { constants, copyFileSync, existsSync, lstatSync, mkdirSync, mkdtempDisposableSync,
    readdirSync, renameSync, writeFileSync, appendFileSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { dirname, join } from 'node:path';
import { runtime, sha256, version } from './setup.mjs';

const here = import.meta.dirname;
const repo = dirname(here);

export async function build(tag, source = repo, output = join(here, 'out')) {
    const id = version(tag);
    if (process.platform !== 'win32' || process.arch !== 'x64' || process.version !== 'v26.15.1')
        throw Error('Build with Windows x64 Node.js v26.15.1');
    const exe = join(source, 'app/target/release/tedr.exe');
    if (!existsSync(exe)) throw Error(`Missing release binary: ${exe}`);
    const name = `tedr-${id}-win-x64`;
    const dest = join(output, name);
    if (existsSync(dest)) throw Error(`Output exists: ${dest}`);
    mkdirSync(output, { recursive: true });
    const stage = mkdtempDisposableSync(join(output, '.build-'));
    try {
        const payload = join(stage.path, name);
        const files = ['release.json'];
        mkdirSync(payload);
        writeFileSync(join(payload, 'release.json'), JSON.stringify({ version: id }) + '\n');
        function add(path, from = join(source, path)) {
            if (!lstatSync(from).isFile()) throw Error(`Expected regular file: ${path}`);
            const to = join(payload, path);
            mkdirSync(dirname(to), { recursive: true });
            copyFileSync(from, to, constants.COPYFILE_EXCL);
            files.push(path);
        }
        add('tedr.exe', exe);
        add('runtime/node.exe', process.execPath);
        add('runtime/LICENSE', join(here, 'node-26.15.1.LICENSE'));
        for (const file of ['setup.mjs', 'setup.cmd', 'README.md']) add(file, join(here, file));
        for (const file of ['tedr.cmd', 'backend/launch.mjs', 'protocol/demo.json', 'THIRD_PARTY_NOTICES.md',
            'app/THIRD_PARTY_NOTICES.md', 'backend/UPSTREAM.md',
            'COMPONENTS.md']) add(file);
        for (const dir of ['backend/src', ...['core-client','runtime','providers','protocol','storage','history'].map(d=>`backend/src/${d}`)]) {
            for (const file of readdirSync(join(source, dir)).sort()) {
                if (file.endsWith('.ts') && !file.endsWith('.test.ts')) add(`${dir}/${file}`);
            }
        }
        for (const component of ['chat-list', 'multiline-input']) {
            for (const file of ['LICENSE', 'NOTICE', 'UPSTREAM.md']) add(`app/vendor/${component}/${file}`);
        }
        appendFileSync(join(payload, 'THIRD_PARTY_NOTICES.md'),
            '\nNode.js 26.15.1 Windows x64, Copyright Node.js contributors. [License and third-party notices](runtime/LICENSE).\n');
        const hashes = {};
        for (const file of files.sort()) hashes[file] = await sha256(join(payload, file));
        for (const [file, expected] of Object.entries(runtime)) {
            if (hashes[file] !== expected) throw Error(`Unexpected Node 26.15.1 file: ${file}`);
        }
        if (!hashes['backend/src/main.ts']) throw Error('Missing main.ts');
        writeFileSync(join(payload, 'sha256.json'), JSON.stringify(hashes, null, 2) + '\n');
        const archive = `${name}.zip`;
        execFileSync(join(process.env.SystemRoot, 'System32', 'tar.exe'), ['-a', '-cf', archive, name],
            { cwd: stage.path, windowsHide: true });
        writeFileSync(join(stage.path, archive + '.sha256'), `${await sha256(join(stage.path, archive))}  ${archive}\n`);
        renameSync(stage.path, dest);
        return join(dest, archive);
    } finally { stage.remove(); }
}

if (import.meta.main) build(process.argv[2]).then(console.log, error => {
    console.error(error.message);
    process.exitCode = 1;
});
