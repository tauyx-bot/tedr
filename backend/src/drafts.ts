import { mkdir, readFile, rename, writeFile } from 'node:fs/promises';
import { dirname } from 'node:path';

type Row = [string, string, string];
function valid(row: unknown): row is Row {
    return Array.isArray(row) && row.length === 3 && row.every(v => typeof v === 'string')
        && !!row[0] && !!row[1] && row[0].length <= 512 && row[1].length <= 512;
}

export function drafts(file: string) {
    let tail = Promise.resolve();
    async function run(change?: unknown,restore=false) {
        let rows: Row[];
        try {
            rows = JSON.parse(await readFile(file, 'utf8'));
        } catch (e) {
            if ((e as NodeJS.ErrnoException).code !== 'ENOENT') throw e;
            rows = [];
        }
        if (!Array.isArray(rows) || !rows.every(valid)) throw new Error('Invalid draft data');
        if (change === undefined) return rows;
        if (!valid(change)) throw new Error('Invalid draft');
        if (restore) {
            const current=rows.find(([m,s])=>m===change[0] && s===change[1]);
            if(current) change[2]+='\n'+current[2];
        }
        rows = rows.filter(([m,s]) => m !== change[0] || s !== change[1]);
        if (change[2]) rows.push(change);
        const json = JSON.stringify(rows);
        if (Buffer.byteLength(json) > 4 * 1024 ** 2) throw new Error('Draft limit');
        await mkdir(dirname(file), { recursive: true, mode: 0o700 });
        const temp = `${file}.${process.pid}.tmp`;
        await writeFile(temp, json, { mode: 0o600 });
        await rename(temp, file);
        return [];
    }
    return (change?: unknown,restore=false) => {
        const result = tail.then(() => run(change,restore));
        tail = result.then(() => {}, () => {});
        return result;
    };
}
