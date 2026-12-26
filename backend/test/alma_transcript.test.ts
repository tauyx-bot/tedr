// Adapted from Alma's Codex and Pi tests, Copyright (c) 2025-2026 yetone.
// MIT; see ../providers/UPSTREAM.md. All rows below are synthetic.
import test from 'node:test';
import assert from 'node:assert/strict';
import { parseRows } from '../providers/alma_transcript.ts';

const item = (payload: object) => ({ type: 'response_item', payload });
const input = (text: string) => ({ type: 'input_text', text });
const user = (text: string) => item({ type: 'message', role: 'user', content: [input(text)] });
const reply = (text: string) => item({ type: 'message', role: 'assistant', content: [{ type: 'output_text', text }] });
const pi = (id: string, role: string, content: unknown, extra = {}) => ({ type: 'message', id, message: { role, content, ...extra } });
const parse = (agent: 'codex' | 'pi', rows: unknown[]) => parseRows(agent, rows, rows.map((_, i) => i * 100));
const pixel = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';

test('Codex rollout: canonical messages, summaries, shell calls and separate results', () => {
    const rows = [user('list the files'), { type: 'event_msg', payload: { type: 'user_message', message: 'list the files' } },
        item({ type: 'reasoning', summary: [{ type: 'summary_text', text: 'Listing' }], encrypted_content: 'private' }),
        item({ type: 'function_call', name: 'exec_command', arguments: '{"cmd":"ls -la"}', call_id: 'c1' }),
        item({ type: 'function_call_output', call_id: 'c1', output: '{"output":"README.md","metadata":{"exit_code":0}}' }),
        item({ type: 'local_shell_call', action: { command: ['bash', '-lc', 'false'] } }),
        reply('Done.<oai-mem-citation>hidden</oai-mem-citation>'),
        { type: 'event_msg', payload: { type: 'agent_message', message: 'Done.' } },
        { type: 'event_msg', payload: { type: 'turn_aborted' } }];
    const entries = parse('codex', rows);
    assert.deepEqual(entries.map(e => [e.kind, e.text]), [
        ['user', 'list the files'], ['thinking', 'Listing'], ['tool', 'ls -la'], ['result', 'README.md'],
        ['tool', 'false'], ['assistant', 'Done.'], ['notice', 'Interrupted'],
    ]);
    assert.equal(entries[2].name, 'Bash');
    assert.equal(entries[2].callId, 'c1');
    assert.deepEqual(parseRows('codex', [rows[4]], [400]), [entries[3]]);
});

test('reviewer, context blocks, skill source and system messages stay hidden', () => {
    const rows = [user('# AGENTS.md instructions for /x\nprivate'), user('<environment_context>private</environment_context>'),
        user('The following is the Codex agent history private'), user('>>> RETAINED USER INSTRUCTIONS START private'),
        item({ type: 'message', role: 'developer', content: [input('private')] }),
        item({ type: 'message', role: 'system', content: [input('private')] }),
        item({ type: 'message', role: 'user', content: [input('Visible'), input('# AGENTS.md instructions for /x\nprivate')] }),
        reply('```json\n{"risk_level":"low","outcome":"allow","rationale":"private"}\n```'),
        reply('{"risk_level":3,"unrelated":true}'), reply('<oai-mem-citation>private</oai-mem-citation>')];
    assert.deepEqual(parse('codex', rows).map(e => e.text), ['Visible', '{"risk_level":3,"unrelated":true}']);
    const messages = [pi('s', 'system', 'private'), pi('u', 'user', '<skill name="review" location="/x">\nprivate\n</skill>\n\nfix'),
        pi('r', 'user', 'hello<system-reminder>private</system-reminder>')];
    assert.deepEqual(parse('pi', messages).map(e => e.text), ['/skill:review', 'fix', 'hello']);
});

test('Codex patch and code-cell requests are display only; polling is hidden', () => {
    const patch = '*** Begin Patch\n*** Update File: x\n@@\n-a\n+b\n*** End Patch';
    const rows = [item({ type: 'custom_tool_call', name: 'apply_patch', call_id: 'c1', input: patch }),
        item({ type: 'custom_tool_call_output', call_id: 'c1', output: 'Success' }),
        item({ type: 'custom_tool_call', name: 'exec', call_id: 'c2',
            input: 'const a="echo test"; tools.exec_command({cmd:a,sandbox_permissions:"require_escalated",justification:"Proceed?"})' }),
        item({ type: 'custom_tool_call', name: 'exec', input: 'tools.write_stdin({session_id:1,chars:""})' })];
    const entries = parse('codex', rows);
    assert.deepEqual(entries.map(e => [e.kind, e.text, e.callId]), [
        ['diff', patch, 'c1'], ['result', 'Success', 'c1'], ['approval', 'Proceed?', 'c2#0'], ['tool', 'echo test', 'c2#0'],
    ]);
});

test('Pi text, visible thinking, tool results, numbered file edits and interrupted turns', () => {
    const rows = [pi('u', 'user', 'go'), pi('a', 'assistant', [
        { type: 'thinking', redacted: true, thinking: 'private' }, { type: 'thinking', thinking: 'Checking' },
        { type: 'text', text: 'Plan' }, { type: 'toolCall', id: 'b', name: 'bash', arguments: { command: 'ls' } },
        { type: 'toolCall', id: 'e', name: 'edit', arguments: { path: 'x', edits: [{ oldText: 'a', newText: 'b' }] } },
    ]), pi('r', 'toolResult', [{ type: 'text', text: 'ok' }], { toolName: 'edit', toolCallId: 'e', details: { diff: '-1|a\n+1|b' } }),
    pi('err', 'assistant', [], { stopReason: 'aborted' }), { type: 'compaction', id: 'c' }];
    const entries = parse('pi', rows);
    assert.deepEqual(entries.map(e => e.kind), ['user', 'thinking', 'assistant', 'tool', 'diff', 'result', 'diff', 'notice', 'notice']);
    assert.equal(entries[3].name, 'Bash');
    assert.equal(JSON.parse(entries[4].text).old_string, 'a');
    assert.equal(entries[5].callId, 'e');
    assert.equal(entries[6].text, '-1|a\n+1|b');
    assert.deepEqual(parseRows('pi', [rows[2]], [588]), entries.slice(5, 7));
});

test('Pi asks preserve labels, not HTML or hidden form fields', () => {
    const html = '<form><script>private</script><input type="hidden" value="private"><label>Confirm <input name="ok"></label></form>';
    const result = parse('pi', [pi('a', 'assistant', [
        { type: 'toolCall', id: 'c', name: 'ask', arguments: { html } },
        { type: 'toolCall', id: 'd', name: 'ask', arguments: { question: 'Which?', options: ['A', 'B'] } },
    ])]);
    assert.deepEqual(result.map(e => [e.kind, e.text]), [['question', 'Confirm'], ['question', 'Which?\nA\nB']]);
});

test('only canonical inline raster data survives, also in result blocks', () => {
    const url = `data:image/png;base64,${pixel}`;
    const blocks = [url, 'https://example.invalid/a', 'file:///x', 'data:image/svg+xml;base64,PHN2Zy8+',
        `data:image/jpeg;base64,${pixel}`, 'data:image/png;base64,PGh0bWw+PC9odG1sPg==', url + '\n']
        .map(image_url => ({ type: 'input_image', image_url }));
    const entries = parse('codex', [item({ type: 'message', role: 'user', content: blocks }),
        item({ type: 'function_call_output', call_id: 'out', output: blocks })]);
    assert.deepEqual(entries.filter(e => e.kind === 'image').map(e => e.image), [url, url]);
    const images = parse('pi', [pi('u', 'user', [pixel, 'blob:sha256:bad'].map(data => ({ type: 'image', mimeType: 'image/png', data })))]);
    assert.deepEqual(images.map(e => e.image), [url]);
});

test('10k identical messages: dedupe by position or id, never text; overlapping pages merge', () => {
    const rows = Array.from({ length: 10000 }, () => user('same'));
    const offsets = rows.map((_, i) => 2 ** 34 + i * 128);
    const full = parseRows('codex', rows, offsets);
    assert.equal(full.length, 10000);
    const page = parseRows('codex', rows.slice(-30), offsets.slice(-30));
    assert.deepEqual(page, full.slice(-30));
    assert.equal(parseRows('codex', rows.slice(0, 2), [7, 7]).length, 1);
    const piRows = [pi('a', 'assistant', 'short'), pi('a', 'assistant', 'longer'), null, { type: 'message', message: [] }, pi('b', 'user', 'ok')];
    assert.deepEqual(parse('pi', piRows).map(e => e.text), ['longer', 'ok']);
});
