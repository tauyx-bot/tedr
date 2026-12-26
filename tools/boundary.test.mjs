import assert from 'node:assert/strict';
import test from 'node:test';
import { readdir, readFile } from 'node:fs/promises';
import { resolve } from 'node:path';

const root = resolve(import.meta.dirname, '..');
const localTest = 'backend/test/multicore.integration.ts';
const localOnly = "hub.cli('machine','add','--name',name,'--via',peer.via,'--temp');";
const direct = /\b(?:ssh|ssh2|sshpass|openssh|libssh2?|scp|sftp|plink|pscp|rsync|paramiko|asyncssh|ssh_key|ssh_auth_sock)\b|\.ssh[\\/]|--via\b|\bvia\s*:/i;

async function* sources(folder = '') {
    for (const entry of await readdir(resolve(root,folder),{withFileTypes:true})) {
        const path = folder ? `${folder}/${entry.name}` : entry.name;
        if (entry.isDirectory()) {
            if (!['.git','target','.test-artifacts','.plans','node_modules'].includes(entry.name)) yield* sources(path);
        } else if (entry.isFile() && path !== 'tools/boundary.test.mjs'
            && /\.(?:rs|[cm]?[jt]sx?|ps1|cmd|bat|sh|py|toml|ya?ml)$|package\.json$/.test(path)) yield path;
    }
}

test('remote transport belongs to Herdr, including fixtures and launcher scripts',async()=>{
    const hits=[];
    for await (const path of sources()) {
        const lines=(await readFile(resolve(root,path),'utf8')).split(/\r?\n/);
        for (const [i,line] of lines.entries()) {
            if (path===localTest && line.trim()===localOnly) continue;
            if (direct.test(line)) hits.push(`${path}:${i+1}`);
        }
    }
    assert.deepEqual(hits,[],'review direct transport references');
});

test('detect remote wrappers and credential access',()=>{
    for(const code of ["spawn('ssh', args)","execFileSync('scp.exe', files)","import paramiko",'~/.ssh/config',
        'Command::new("plink")', 'machine add --via helper', 'via: command', 'ssh2 = "1"']) assert.match(code,direct);
    assert.doesNotMatch("spawn('hc',['connect'])",direct);
});
