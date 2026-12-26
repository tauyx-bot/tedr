// Adapted from Alma, Copyright (c) 2025-2026 yetone. MIT; see UPSTREAM.md.
import { codexTool, isCodexContext, isGuardianAssessment, parseCodexCell, stripCodexCitations } from './alma_transcript-codex.ts';
import { piTool } from './alma_transcript-pi.ts';

export type Entry = {
    time?: string;
    id: string;
    kind: 'user' | 'assistant' | 'thinking' | 'tool' | 'result' | 'diff' | 'notice' | 'image' | 'question' | 'approval';
    text: string;
    name?: string;
    callId?: string;
    image?: string;
};

type Row = Record<string, unknown>;
const obj = (v: unknown): Row => v && typeof v === 'object' && !Array.isArray(v) ? v as Row : {};
const str = (v: unknown) => typeof v === 'string' ? v : '';
const list = (v: unknown): Row[] => Array.isArray(v) ? v.map(obj) : [];
const reminder = /<system-reminder>[\s\S]*?(?:<\/system-reminder>|$)/g;
const skill = /^<skill name="([^"]+)" location="[^"]*">\r?\n[\s\S]*?\r?\n<\/skill>(?:\r?\n\r?\n([\s\S]+))?$/;
const ansi = /\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[()][0-9A-Za-z]|\x1b[=>78]/g;

// Only inline raster images. No path resolution, blob lookups, URLs or SVG.
function imageUrl(url: string) {
    if (url.length > 4 * 1024 ** 2) return;
    const match = /^data:image\/(png|jpeg|gif|webp);base64,([a-zA-Z0-9+/]+=*)$/.exec(url);
    if (!match || match[2].length % 4 !== 0) return;
    const bytes = Buffer.from(match[2], 'base64');
    if (bytes.length < 12 || bytes.toString('base64') !== match[2]) return;
    switch (match[1]) {
        case 'png': if (bytes.toString('hex', 0, 8) === '89504e470d0a1a0a') return url; break;
        case 'jpeg': if (bytes.toString('hex', 0, 3) === 'ffd8ff') return url; break;
        case 'gif': if (/^GIF8[79]a$/.test(bytes.toString('latin1', 0, 6))) return url; break;
        case 'webp': if (bytes.toString('latin1', 0, 4) === 'RIFF' && bytes.toString('latin1', 8, 12) === 'WEBP') return url;
    }
}

function images(out: Entry[], id: string, blocks: Row[], pi: boolean, callId?: string) {
    blocks.forEach((b, i) => {
        if (b.type !== (pi ? 'image' : 'input_image')) return;
        const image = imageUrl(pi ? `data:${str(b.mimeType)};base64,${str(b.data)}` : str(b.image_url));
        if (image) out.push({ id: `${id}:image:${i}`, kind: 'image', text: '', image, ...(callId && { callId }) });
    });
}

function user(out: Entry[], id: string, blocks: Row[], pi: boolean) {
    const parts = blocks.filter(b => pi ? b.type === 'text' : b.type === 'input_text' || b.type === 'output_text')
        .map(b => str(b.text));
    const visible = parts.filter(part => !part.trimStart().startsWith('# AGENTS.md instructions')
        && (pi || !isCodexContext(part)));
    if (parts.length && !visible.length) return;
    let text = visible.join('\n').replace(reminder, '').trim();
    const match = skill.exec(text);
    if (match) {
        out.push({ id: `${id}:skill`, kind: 'notice', text: `/skill:${match[1]}` });
        text = (match[2] ?? '').trim();
    }
    if (text.startsWith('# AGENTS.md instructions') || text.startsWith('<skill ') || (!pi && isCodexContext(text))) return;
    if (text) out.push({ id, kind: 'user', text });
    images(out, id, blocks, pi);
}

function tool(out: Entry[], id: string, callId: string, name: string, input: Row) {
    const meta = { id, name, callId };
    if (name === 'ask_user_question') {
        const text = list(input.questions).map(q => [str(q.question), ...list(q.options).map(o => str(o.label))]
            .filter(Boolean).join('\n')).join('\n\n');
        if (text) out.push({ ...meta, kind: 'question', text });
        return;
    }
    if (name === 'apply_patch' || name === 'Edit' || name === 'MultiEdit' || name === 'Write') {
        out.push({ ...meta, kind: 'diff', text: str(input.patch) || JSON.stringify(input) });
        return;
    }
    out.push({ ...meta, kind: 'tool', text: str(input.command) || JSON.stringify(input) });
}

function codex(out: Entry[], row: Row, id: string) {
    const p = obj(row.payload);
    if (row.type === 'compacted') out.push({ id, kind: 'notice', text: 'Context compacted' });
    if (row.type === 'event_msg' && p.type === 'turn_aborted') out.push({ id, kind: 'notice', text: 'Interrupted' });
    // event_msg mirrors the conversation. Only response_item carries canonical messages.
    if (row.type !== 'response_item') return;
    const callId = str(p.call_id) || id;
    const content = (blocks: Row[]) => blocks.filter(b => b.type === 'input_text' || b.type === 'output_text')
        .map(b => str(b.text)).join('\n');
    switch (p.type) {
        case 'message': {
            const blocks = list(p.content);
            if (p.role === 'user') user(out, id, blocks, false);
            if (p.role === 'assistant') {
                const cleaned = stripCodexCitations(content(blocks)).trim();
                if (cleaned && !isGuardianAssessment(cleaned)) out.push({ id, kind: 'assistant', text: cleaned });
            }
            break;
        }
        case 'reasoning': {
            const text = list(p.summary).map(b => str(b.text)).join('\n\n').trim();
            if (text) out.push({ id, kind: 'thinking', text: text.slice(0, 8000) });
            break;
        }
        case 'custom_tool_call':
        case 'local_shell_call':
        case 'function_call': {
            if (p.type === 'function_call' && p.name === 'wait') return;
            if (p.type === 'custom_tool_call' && p.name === 'exec') {
                const cell = parseCodexCell(str(p.input));
                if (cell.polls) return;
                if (cell.commands.length) {
                    cell.commands.forEach((c, i) => {
                        const key = `${callId}#${i}`;
                        if (c.justification !== undefined) out.push({ id: `${id}:${i}:ask`, kind: 'approval',
                            callId: key, text: c.justification || 'Codex asks to run outside the sandbox' });
                        tool(out, `${id}:${i}`, key, 'Bash', { command: c.command });
                    });
                    return;
                }
            }
            const { name, input } = codexTool(p);
            tool(out, id, callId, str(name) || 'tool', input);
            break;
        }
        case 'function_call_output':
        case 'custom_tool_call_output': {
            if (!str(p.call_id)) return;
            const blocks = list(p.output);
            let text = Array.isArray(p.output) ? content(blocks) : str(p.output);
            if (text.startsWith('{')) {
                try {
                    const parsed = JSON.parse(text);
                    if (typeof parsed.output === 'string') text = parsed.output;
                } catch { /* Plain output beginning with a brace. */ }
            }
            out.push({ id, kind: 'result', callId, text });
            images(out, id, blocks, false, callId);
            break;
        }
    }
}

function pi(out: Entry[], row: Row, id: string) {
    if (row.type === 'compaction') out.push({ id, kind: 'notice', text: 'Context compacted' });
    if (row.type !== 'message') return;
    const m = obj(row.message);
    const blocks: Row[] = typeof m.content === 'string' ? [{ type: 'text', text: m.content }] : list(m.content);
    const texts = () => blocks.filter(b => b.type === 'text').map(b => str(b.text)).join('\n');
    switch (m.role) {
        case 'user': user(out, id, blocks, true); break;
        case 'assistant': {
            blocks.forEach((b, i) => {
                const key = `${id}:${i}`;
                if (b.type === 'text' && str(b.text).trim()) out.push({ id: key, kind: 'assistant', text: str(b.text).trim() });
                if (b.type === 'thinking' && !b.redacted && str(b.thinking).trim())
                    out.push({ id: key, kind: 'thinking', text: str(b.thinking).trim().slice(0, 8000) });
                if (b.type === 'toolCall') {
                    const { name, input } = piTool(str(b.name), obj(b.arguments));
                    tool(out, key, str(b.id) || key, name, input);
                }
            });
            if (m.stopReason === 'error' && str(m.errorMessage))
                out.push({ id: `${id}:error`, kind: 'notice', text: str(m.errorMessage).slice(0, 2000) });
            if (m.stopReason === 'aborted') out.push({ id: `${id}:aborted`, kind: 'notice', text: 'Interrupted' });
            break;
        }
        case 'toolResult': {
            const callId = str(m.toolCallId);
            if (!callId) return;
            const d = obj(m.details);
            const name = str(m.toolName);
            const shown = str(obj(d.displayContent).text);
            const text = name === 'read' && d.rowPrefixes && shown ? shown : texts();
            out.push({ id, callId, kind: 'result', text, ...(name && { name }) });
            images(out, id, blocks, true, callId);
            if (name === 'edit' || name === 'Edit') {
                const files = Array.isArray(d.perFileResults) ? list(d.perFileResults) : [d];
                files.forEach((f, i) => {
                    const diff = str(f.diff) || (typeof f.oldText === 'string' && typeof f.newText === 'string'
                        ? JSON.stringify({ old_string: f.oldText, new_string: f.newText }) : '');
                    if (diff) out.push({ id: `${id}:diff:${i}`, kind: 'diff', callId, name: str(f.path) || name, text: diff });
                });
            }
            break;
        }
        case 'bashExecution':
            out.push({ id, kind: 'tool', callId: id, name: 'Bash', text: str(m.command) },
                { id: `${id}:result`, kind: 'result', callId: id, text: str(m.output).replace(ansi, '') });
    }
}

/** One recording generation per call. Merge overlapping pages by Entry.id; clear on Records.reset. */
export function parseRows(agent: 'codex' | 'pi', rows: unknown[], positions: number[]): Entry[] {
    const items = new Map<string, Entry>();
    for (let i = 0; i < rows.length; i++) {
        const row = obj(rows[i]);
        const message = (agent === 'codex' ? str(obj(row.payload).id) : '') || str(row.id);
        const position = positions[i];
        if (!message && (!Number.isSafeInteger(position) || position < 0)) continue;
        const key = message ? `id:${JSON.stringify(message)}` : `pos:${position}`;
        const id = `${agent}:${key}`;
        const entries: Entry[] = [];
        try {
            if (agent === 'codex') codex(entries, row, id);
            else if (agent === 'pi') pi(entries, row, id);
        } catch { continue; }
        const timestamp=row.timestamp ?? obj(row.message).timestamp;
        const at=typeof timestamp==='number'?timestamp:Date.parse(str(timestamp));
        for (const entry of entries) {
            if (Number.isFinite(at) && at>0 && at<8.64e15) {
                const time=new Date(at);
                entry.time=`${String(time.getHours()).padStart(2,'0')}:${String(time.getMinutes()).padStart(2,'0')}`;
            }
            items.set(entry.id, entry);
        }
    }
    return Array.from(items.values());
}
