// Copyright (c) 2025-2026 yetone. MIT; extracted from Alma. See UPSTREAM.md.
const RE_CODEX_MEM_CITATION = /<oai-mem-citation>[\s\S]*?<\/oai-mem-citation>/g;

/** Strip Codex's hidden memory-citation XML blocks from assistant rollout text. */
export function stripCodexCitations(text: string): string {
    return text.replace(RE_CODEX_MEM_CITATION, '');
}
interface CodexItem {
    type?: string;
    name?: string;
    arguments?: string;
    input?: string;
    call_id?: string;
    action?: { command?: string[]; workdir?: string };
    output?: unknown;
}

/** `<environment_context>…</environment_context>` and its kin: what Codex tells the model, not what the user typed. */
export function isCodexContext(text: string): boolean {
    const m = /^\s*<([a-z][a-z0-9_]*)>/.exec(text);
    if (m && text.includes(`</${m[1]}>`)) return true;
    // The history Codex rebuilds for its approval reviewer, written as plain
    // prose: no XML wrapper, but never something the user typed.
    const head = text.trimStart();
    return head.startsWith('The following is the Codex agent history') || text.includes('>>> RETAINED USER INSTRUCTIONS START');
}

/**
 * The verdict Codex's approval reviewer (guardian) answers with:
 * `{"risk_level":"low","user_authorization":"medium","outcome":"allow","rationale":"…"}`,
 * maybe in a json fence. It is Codex talking to itself, never a reply to the person.
 */
export function isGuardianAssessment(text: string): boolean {
    let t = text.trim();
    const fence = /^```(?:json)?\s*\n([\s\S]*?)\n?```$/.exec(t);
    if (fence) t = fence[1].trim();
    if (!t.startsWith('{') || !t.endsWith('}') || !t.includes('"risk_level"')) return false;
    try {
        const o = JSON.parse(t) as Record<string, unknown>;
        return !!o && typeof o === 'object' && 'risk_level' in o && ('outcome' in o || 'user_authorization' in o || 'rationale' in o);
    } catch {
        return false;
    }
}

/** A Codex tool call as the Claude Code tool it matches, so the phone draws it the same way. */
export function codexTool(p: CodexItem): { name: string; input: Record<string, unknown> } {
    const shell = (cmd: unknown, cwd?: unknown) => {
        // ["bash", "-lc", "the command"] reads as the command itself.
        const argv = Array.isArray(cmd) ? cmd.map(String) : typeof cmd === 'string' ? [cmd] : [];
        const command = argv.length >= 3 && /(^|\/)(ba|z)?sh$/.test(argv[0]) && argv[1].startsWith('-') ? argv.slice(2).join(' ') : argv.join(' ');
        return { name: 'Bash', input: { command, cwd } };
    };
    if (p.type === 'local_shell_call') return shell(p.action?.command, p.action?.workdir);
    if (p.type === 'custom_tool_call') {
        const name = p.name ?? 'tool';
        return name === 'apply_patch' ? { name: 'apply_patch', input: { patch: p.input ?? '' } } : { name, input: { input: p.input ?? '' } };
    }
    let args: Record<string, unknown> = {};
    try {
        const v: unknown = JSON.parse(p.arguments ?? '{}');
        if (v && typeof v === 'object') args = v as Record<string, unknown>;
    } catch {
        args = { arguments: p.arguments };
    }
    switch (p.name) {
        case 'shell':
        case 'container.exec':
            return shell(args.command, args.workdir);
        case 'exec_command':
            return shell(args.cmd ?? args.command, args.workdir);
        default:
            return { name: p.name ?? 'tool', input: args };
    }
}
/**
 * Codex's code mode (0.172+): the model runs its tools from a JavaScript
 * cell, a `custom_tool_call` named `exec`, such as
 *
 *     const w = "/repo";
 *     await Promise.allSettled([tools.exec_command({cmd: "git status", workdir: w}), …]);
 *
 * and each command it starts comes back later as an `item_completed`
 * CommandExecution event. The cell is read here for the commands it asks
 * for, so each shows while it runs, and for the ones that asked to leave
 * the sandbox, so the approval can be shown. It is not a JavaScript parser:
 * only string literals, templates over constants and object literals are
 * understood, and a command built any other way is left unknown (`''`).
 */

export interface CodexCellCommand {
    /** The command as Codex will run it, or '' when the cell builds it in a way not read here. */
    command: string;
    /** Why it asks to run outside the sandbox, when it does. */
    justification?: string;
}

export interface CodexCell {
    commands: CodexCellCommand[];
    /** Every tool the cell calls, in order (`exec_command`, `write_stdin`, `image_gen__imagegen`, …). */
    tools: string[];
    /** Whether the cell only polls running commands (`write_stdin` with nothing to type). */
    polls: boolean;
}

/** A string literal, template or identifier read from the cell: its value, or null when it can't be known. */
interface Value {
    value: string | null;
    end: number;
}

const IDENT = /[A-Za-z_$][\w$]*/y;
/** Whitespace as read here: ASCII only, so the Go port reads it the same. */
const SPACE = /[ \t\n\r\v\f]/;

function decodeEscape(s: string, i: number): { text: string; end: number } {
    const c = s[i];
    switch (c) {
        case 'n':
            return { text: '\n', end: i + 1 };
        case 't':
            return { text: '\t', end: i + 1 };
        case 'r':
            return { text: '\r', end: i + 1 };
        case 'b':
            return { text: '\b', end: i + 1 };
        case 'f':
            return { text: '\f', end: i + 1 };
        case 'v':
            return { text: '\v', end: i + 1 };
        case '0':
            return { text: '\0', end: i + 1 };
        case '\n':
            return { text: '', end: i + 1 };
        case 'x': {
            const h = s.slice(i + 1, i + 3);
            return /^[0-9a-fA-F]{2}$/.test(h) ? { text: String.fromCharCode(parseInt(h, 16)), end: i + 3 } : { text: 'x', end: i + 1 };
        }
        case 'u': {
            if (s[i + 1] === '{') {
                const close = s.indexOf('}', i + 2);
                const h = close > 0 ? s.slice(i + 2, close) : '';
                if (/^[0-9a-fA-F]{1,6}$/.test(h) && parseInt(h, 16) <= 0x10ffff) return { text: String.fromCodePoint(parseInt(h, 16)), end: close + 1 };
                return { text: 'u', end: i + 1 };
            }
            const h = s.slice(i + 1, i + 5);
            return /^[0-9a-fA-F]{4}$/.test(h) ? { text: String.fromCharCode(parseInt(h, 16)), end: i + 5 } : { text: 'u', end: i + 1 };
        }
        default:
            return { text: c ?? '', end: i + 1 };
    }
}

/** The quoted string starting at `i` (`"…"` or `'…'`). */
function readQuoted(s: string, i: number): Value {
    const q = s[i];
    let out = '';
    let j = i + 1;
    while (j < s.length) {
        const c = s[j];
        if (c === q) return { value: out, end: j + 1 };
        if (c === '\\') {
            const e = decodeEscape(s, j + 1);
            out += e.text;
            j = e.end;
            continue;
        }
        out += c;
        j++;
    }
    return { value: null, end: s.length };
}

/** Where the `${…}` expression starting at `i` (just after `${`) ends: the index of its `}`. */
function exprEnd(s: string, i: number): number {
    let depth = 0;
    let j = i;
    while (j < s.length) {
        const c = s[j];
        if (c === '"' || c === "'") {
            j = readQuoted(s, j).end;
            continue;
        }
        if (c === '`') {
            j = readTemplate(s, j, false, new Map()).end;
            continue;
        }
        if (c === '{') depth++;
        else if (c === '}') {
            if (depth === 0) return j;
            depth--;
        }
        j++;
    }
    return s.length;
}

/** The template starting at `i` (at its backtick); `${name}` takes a known constant's value. */
function readTemplate(s: string, i: number, raw: boolean, consts: Map<string, string | null>): Value {
    let out: string | null = '';
    let j = i + 1;
    while (j < s.length) {
        const c = s[j];
        if (c === '`') return { value: out, end: j + 1 };
        if (c === '\\') {
            if (raw) {
                if (out !== null) out += s.slice(j, j + 2);
                j += 2;
                continue;
            }
            const e = decodeEscape(s, j + 1);
            if (out !== null) out += e.text;
            j = e.end;
            continue;
        }
        if (c === '$' && s[j + 1] === '{') {
            const end = exprEnd(s, j + 2);
            const name = s.slice(j + 2, end).replace(/^[ \t\n\r\v\f]+|[ \t\n\r\v\f]+$/g, '');
            const v = /^[A-Za-z_$][\w$]*$/.test(name) ? consts.get(name) : undefined;
            out = out !== null && typeof v === 'string' ? out + v : null;
            j = end + 1;
            continue;
        }
        if (out !== null) out += c;
        j++;
    }
    return { value: null, end: s.length };
}

function skipSpace(s: string, i: number): number {
    while (i < s.length && SPACE.test(s[i])) i++;
    return i;
}

/** A value at `i`: a string literal, a template (String.raw too), or a constant by name. */
function readValue(s: string, i: number, consts: Map<string, string | null>): Value | null {
    i = skipSpace(s, i);
    const c = s[i];
    if (c === '"' || c === "'") return readQuoted(s, i);
    if (c === '`') return readTemplate(s, i, false, consts);
    if (s.startsWith('String.raw`', i)) return readTemplate(s, i + 10, true, consts);
    IDENT.lastIndex = i;
    const m = IDENT.exec(s);
    if (!m) return null;
    const v = consts.get(m[0]);
    return { value: typeof v === 'string' ? v : null, end: i + m[0].length };
}

/**
 * The properties of the object literal whose `{` is at `i`: each name with
 * its value when it is a string read here (null when not), and `{name}`
 * shorthand as the constant of that name.
 */
function readObject(s: string, i: number, consts: Map<string, string | null>): { props: Map<string, string | null>; end: number } {
    const props = new Map<string, string | null>();
    let depth = 0;
    let j = i;
    let expectKey = false;
    while (j < s.length) {
        const c = s[j];
        if (c === '"' || c === "'") {
            j = readQuoted(s, j).end;
            continue;
        }
        if (c === '`') {
            j = readTemplate(s, j, false, consts).end;
            continue;
        }
        if (c === '{' || c === '(' || c === '[') {
            depth++;
            if (depth === 1) expectKey = true;
            j++;
            continue;
        }
        if (c === '}' || c === ')' || c === ']') {
            depth--;
            j++;
            if (depth === 0) return { props, end: j };
            continue;
        }
        if (depth === 1 && c === ',') {
            expectKey = true;
            j++;
            continue;
        }
        if (depth === 1 && expectKey && /[A-Za-z_$]/.test(c)) {
            IDENT.lastIndex = j;
            const name = IDENT.exec(s)![0];
            const after = skipSpace(s, j + name.length);
            expectKey = false;
            if (s[after] === ':') {
                const v = readValue(s, after + 1, consts);
                if (v) {
                    props.set(name, v.value);
                    j = v.end;
                } else {
                    props.set(name, null);
                    j = after + 1;
                }
                continue;
            }
            if (s[after] === ',' || s[after] === '}') {
                const v = consts.get(name);
                props.set(name, typeof v === 'string' ? v : null);
            }
            j = after;
            continue;
        }
        if (!SPACE.test(c)) expectKey = false;
        j++;
    }
    return { props, end: s.length };
}

export function parseCodexCell(js: string): CodexCell {
    const consts = new Map<string, string | null>();
    const decl = /\b(?:const|let|var)[ \t\n\r\v\f]+([A-Za-z_$][\w$]*)[ \t\n\r\v\f]*=/g;
    for (let m = decl.exec(js); m; m = decl.exec(js)) {
        // `const base = "…", wt = "…";` declares several names in one
        // statement: after a declarator ends at a `,` the next one starts
        // there, with no keyword of its own.
        let name: string | null = m[1];
        let from = decl.lastIndex;
        while (name !== null) {
            const v = readValue(js, from, consts);
            if (!v) {
                consts.set(name, null);
                break;
            }
            const k = skipSpace(js, v.end);
            const at = k < js.length ? js[k] : '';
            // Only a whole literal counts: `const a = "x" + y` is not "x".
            consts.set(name, at === '' || at === ';' || at === '\n' || at === ',' ? v.value : null);
            decl.lastIndex = v.end;
            if (at !== ',') break;
            const q = skipSpace(js, k + 1);
            IDENT.lastIndex = q;
            const next = IDENT.exec(js);
            const after = next ? skipSpace(js, q + next[0].length) : -1;
            name = next && js[after] === '=' && js[after + 1] !== '=' ? next[0] : null;
            from = after + 1;
        }
    }

    const commands: CodexCellCommand[] = [];
    const tools: string[] = [];
    let polls = true;
    const call = /\btools\.([A-Za-z0-9_]+)[ \t\n\r\v\f]*\(/g;
    for (let m = call.exec(js); m; m = call.exec(js)) {
        const name = m[1];
        tools.push(name);
        const open = skipSpace(js, call.lastIndex);
        const props = js[open] === '{' ? readObject(js, open, consts).props : new Map<string, string | null>();
        if (name === 'exec_command') {
            const justification = props.get('sandbox_permissions') === 'require_escalated' ? (props.get('justification') ?? '') : undefined;
            commands.push({ command: props.get('cmd') ?? '', ...(justification !== undefined ? { justification } : {}) });
        }
        if (name !== 'write_stdin' || props.get('chars') !== '') polls = false;
    }
    return { commands, tools, polls: polls && tools.length > 0 };
}
