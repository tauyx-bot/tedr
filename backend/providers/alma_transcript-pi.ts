// Copyright (c) 2025-2026 yetone. MIT; extracted from Alma. See UPSTREAM.md.
const AGY_ASK = 'ask_user_question';
export function piTool(name: string, args: Record<string, unknown>): { name: string; input: Record<string, unknown> } {
    const a = args && typeof args === 'object' ? args : {};
    const edit = (e: unknown) => {
        const o = (e ?? {}) as Record<string, unknown>;
        return { old_string: o.oldText ?? o.old_string ?? '', new_string: o.newText ?? o.new_string ?? '' };
    };
    switch (name) {
        case 'bash': {
            const input: Record<string, unknown> = { command: a.command, timeout: a.timeout };
            if (typeof a.i === 'string' && a.i) input.description = a.i;
            return { name: 'Bash', input };
        }
        case 'read':
            // omp's read also takes a URL.
            if (typeof a.path === 'string' && /^https?:\/\//i.test(a.path)) return { name: 'WebFetch', input: { url: a.path } };
            return { name: 'Read', input: { file_path: a.path, offset: a.offset, limit: a.limit } };
        case 'write':
            return { name: 'Write', input: { file_path: a.path, content: a.content } };
        case 'edit': {
            // omp's hashline (`[path#HASH]`) or patch (`@@:open path`) edit:
            // the text it changed arrives with the result (piResultInput).
            if (typeof a.input === 'string' && !a.path && !a.edits) {
                const file = HASHLINE_HEAD.exec(a.input)?.[1] ?? OMP_PATCH_OPEN.exec(a.input)?.[1]?.trim();
                return { name: 'Edit', input: { file_path: file, old_string: '', new_string: '' } };
            }
            const edits = Array.isArray(a.edits) ? a.edits.map(edit) : [edit(a)];
            return edits.length === 1
                ? { name: 'Edit', input: { file_path: a.path, ...edits[0] } }
                : { name: 'MultiEdit', input: { file_path: a.path, edits } };
        }
        case 'grep':
            return { name: 'Grep', input: { pattern: a.pattern, path: a.path, glob: a.glob } };
        case 'find':
            // omp's find puts semantic query in `query`; pi's find puts glob in `pattern`.
            return { name: 'Glob', input: { pattern: a.pattern ?? a.query, path: a.path } };
        case 'glob':
            // omp's glob puts the pattern in `path`.
            return { name: 'Glob', input: { pattern: a.pattern ?? a.path, path: a.pattern ? a.path : undefined } };
        case 'todo': {
            // omp's todo sends changes (`init` with flat `items` or phased `list`, `done` with a task);
            // the list as it stands arrives with the result (piResultInput).
            const items: string[] = [];
            if (Array.isArray(a.items)) {
                for (const x of a.items) if (typeof x === 'string') items.push(x);
            }
            if (Array.isArray(a.list)) {
                for (const ph of a.list as { items?: unknown }[]) {
                    if (!Array.isArray(ph?.items)) continue;
                    for (const x of ph.items) if (typeof x === 'string') items.push(x);
                }
            }
            return { name: 'TodoWrite', input: { todos: items.map(content => ({ content, status: 'pending' })) } };
        }
        case 'web_search':
            return { name: 'WebSearch', input: { query: a.query } };
        case 'ask': {
            if (typeof args === 'string') return { name: AGY_ASK, input: { questions: parsePiAskHtml(args) } };
            return { name: AGY_ASK, input: { questions: piAskQuestions(a) } };
        }
        default:
            return { name, input: a };
    }
}

const HASHLINE_HEAD = /^\[([^\]\n]+?)#[0-9A-Za-z]+\]/;
const OMP_PATCH_OPEN = /(?:^|\n)@@:open[ \t]+([^\r\n]+)/;
const RE_HTML_COMMENT = /<!--[\s\S]*?-->/g;
const RE_HTML_SCRIPT_STYLE = /<(script|style)\b[^>]*>[\s\S]*?<\/(?:script|style)>/gi;
const RE_HTML_FORM = /<form\b[^>]*>([\s\S]*?)(?:<\/form>|$)/i;
const RE_HTML_BOOLDECK = /<booldeck\b([^>]*)>([\s\S]*?)<\/booldeck>/gi;
const RE_HTML_CARD = /<card\b([^>]*)>([\s\S]*?)<\/card>/gi;
const RE_HTML_PRE_SVG = /<(?:pre|svg)\b[^>]*>[\s\S]*?<\/(?:pre|svg)>/gi;
const RE_HTML_PARAGRAPH = /<(?:p|h[1-6])\b[^>]*>([\s\S]*?)<\/(?:p|h[1-6])>/i;
const RE_HTML_IMG = /<img\b([^>]*)>/gi;
const RE_HTML_BR = /<br\s*\/?>/gi;
const RE_HTML_CONTROL_TAG = /<(?:input|select|textarea)\b/i;
const RE_HTML_CONTROL_DROP = /<(?:select|textarea|svg)\b[^>]*>[\s\S]*?<\/(?:select|textarea|svg)>|<input\b[^>]*>/gi;
const RE_HTML_ANY_TAG = /<[^>]+>/g;
const RE_HTML_ATTR = /([a-zA-Z_:][a-zA-Z0-9_.:-]*)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+)))?/g;
const RE_HTML_LABEL = /<label\b([^>]*)>([\s\S]*?)<\/label>/gi;
const RE_HTML_OPTION = /<option\b([^>]*)>([\s\S]*?)<\/option>/gi;
const RE_HTML_ENTITY = /&(?:#(\d+)|#x([0-9a-fA-F]+)|(amp|lt|gt|quot|apos|nbsp));/g;
const collapsePiText = (s: string): string => s.split(/\s+/).filter(Boolean).join(' ');

function decodePiHtml(s: string): string {
    return s.replace(RE_HTML_ENTITY, (m, dec, hex, named) => {
        if (dec) {
            const n = Number.parseInt(dec, 10);
            if (n > 0 && n <= 0x10ffff) return String.fromCodePoint(n);
        } else if (hex) {
            const n = Number.parseInt(hex, 16);
            if (n > 0 && n <= 0x10ffff) return String.fromCodePoint(n);
        } else {
            switch (named) {
                case 'amp':
                    return '&';
                case 'lt':
                    return '<';
                case 'gt':
                    return '>';
                case 'quot':
                    return '"';
                case 'apos':
                    return "'";
                case 'nbsp':
                    return ' ';
            }
        }
        return m;
    });
}

function parsePiAttrs(raw: string): Record<string, string> {
    const attrs: Record<string, string> = {};
    for (const m of raw.matchAll(RE_HTML_ATTR)) {
        const k = m[1].toLowerCase();
        const v = m[2] ?? m[3] ?? m[4] ?? '';
        attrs[k] = decodePiHtml(v);
    }
    return attrs;
}

function stripPiHtmlText(raw: string): string {
    let s = raw.replace(RE_HTML_CONTROL_DROP, ' ');
    s = s.replace(RE_HTML_IMG, (_, attrs) => {
        const alt = parsePiAttrs(attrs).alt;
        return alt ? ` ${alt} ` : ' ';
    });
    s = s.replace(RE_HTML_BR, ' ');
    s = s.replace(RE_HTML_ANY_TAG, '');
    return collapsePiText(decodePiHtml(s));
}

function piAskQuestions(a: Record<string, unknown>): Record<string, unknown>[] {
    if (typeof a.html === 'string') return parsePiAskHtml(a.html);
    let list = Array.isArray(a.questions) ? (a.questions as Record<string, unknown>[]) : [];
    if (!list.length && typeof a.question === 'string' && a.question.trim()) list = [a];
    const questions: Record<string, unknown>[] = [];
    for (const q of list) {
        if (!q || typeof q !== 'object' || typeof q.question !== 'string' || !q.question.trim()) continue;
        const rawOpts = Array.isArray(q.options) ? q.options : [];
        const options: Record<string, unknown>[] = [];
        for (const o of rawOpts) {
            if (typeof o === 'string') options.push({ label: o });
            else if (o && typeof o === 'object') {
                const labelVal = 'label' in o ? o.label : undefined;
                const descVal = 'description' in o ? o.description : undefined;
                const item: Record<string, unknown> = { label: String(labelVal ?? '') };
                if (typeof descVal === 'string' && descVal) item.description = descVal;
                options.push(item);
            }
        }
        const entry: Record<string, unknown> = { question: q.question };
        if (typeof q.header === 'string' && q.header.trim()) entry.header = q.header.trim();
        entry.options = options;
        entry.multiSelect = q.multiSelect === true || q.multi === true || q.is_multi_select === true;
        questions.push(entry);
    }
    return questions;
}

/**
 * Extracts Claude-shaped AskUserQuestion entries from omp's HTML `<form>` ask
 * payload (`<fieldset>`, `<input>`, `<select>`, `<textarea>`, and `<booldeck>`/`<card>`).
 */
export function parsePiAskHtml(raw: string): Record<string, unknown>[] {
    let src = raw.replace(RE_HTML_COMMENT, '').replace(RE_HTML_SCRIPT_STYLE, '');
    const formMatch = RE_HTML_FORM.exec(src);
    if (formMatch) src = formMatch[1];

    const deckQuestions: Record<string, unknown>[] = [];
    const srcNoDeck = src.replace(RE_HTML_BOOLDECK, (_, deckAttrsRaw: string, deckBody: string) => {
        const dAttrs = parsePiAttrs(deckAttrsRaw);
        const deckYes = collapsePiText(dAttrs.yes ?? '') || 'Yes';
        const deckNo = collapsePiText(dAttrs.no ?? '') || 'No';
        for (const cm of deckBody.matchAll(RE_HTML_CARD)) {
            const cAttrs = parsePiAttrs(cm[1]);
            const yes = collapsePiText(cAttrs.yes ?? '') || deckYes;
            const no = collapsePiText(cAttrs.no ?? '') || deckNo;
            const body = cm[2].replace(RE_HTML_PRE_SVG, '');
            let q = '';
            const pm = RE_HTML_PARAGRAPH.exec(body);
            if (pm) q = stripPiHtmlText(pm[1]);
            if (!q) {
                const im = /<img\b([^>]*)>/i.exec(cm[2]);
                if (im) q = collapsePiText(parsePiAttrs(im[1]).alt ?? '');
            }
            if (!q) q = stripPiHtmlText(body);
            if (!q) q = collapsePiText(cAttrs.name ?? '');
            if (q) deckQuestions.push({ question: q, options: [{ label: yes }, { label: no }], multiSelect: false });
        }
        return '';
    });

    const labelFor = new Map<string, string>();
    for (const lm of srcNoDeck.matchAll(RE_HTML_LABEL)) {
        if (RE_HTML_CONTROL_TAG.test(lm[2])) continue;
        const target = parsePiAttrs(lm[1]).for;
        if (target && !labelFor.has(target)) labelFor.set(target, stripPiHtmlText(lm[2]));
    }

    type PiHtmlField = { question: string; options: { label: string }[]; multiSelect: boolean };
    const fields: PiHtmlField[] = [];
    const groups = new Map<string, PiHtmlField>();
    let fieldsetDepth = 0;
    let sectionTitle = '';
    let caption = '';

    const addControl = (tag: string, attrRaw: string, inner: string, wrapLabel: string) => {
        const attrs = parsePiAttrs(attrRaw);
        const name = attrs.name ?? '';
        let own = wrapLabel;
        if (!own && attrs.id) own = labelFor.get(attrs.id) ?? '';
        if (tag === 'input') {
            const typ = (attrs.type ?? 'text').toLowerCase() || 'text';
            if (typ === 'hidden' || typ === 'button' || typ === 'submit' || typ === 'reset' || typ === 'file' || typ === 'image') return;
            if (typ === 'radio' || typ === 'checkbox') {
                const optLabel = own || collapsePiText(attrs.value ?? '');
                const key = `${typ}\0${name}`;
                if (name) {
                    const existing = groups.get(key);
                    if (existing) {
                        if (optLabel) existing.options.push({ label: optLabel });
                        return;
                    }
                }
                const q = caption || sectionTitle || optLabel || name;
                caption = '';
                const f: PiHtmlField = { question: q, options: optLabel ? [{ label: optLabel }] : [], multiSelect: typ === 'checkbox' };
                fields.push(f);
                if (name) groups.set(key, f);
                return;
            }
            const q = own || caption || sectionTitle || name;
            caption = '';
            fields.push({ question: q, options: [], multiSelect: false });
            return;
        }
        if (tag === 'textarea') {
            const q = own || caption || sectionTitle || name;
            caption = '';
            fields.push({ question: q, options: [], multiSelect: false });
            return;
        }
        if (tag === 'select') {
            const q = own || caption || sectionTitle || name;
            caption = '';
            const multi = 'multiple' in attrs;
            const opts: { label: string }[] = [];
            for (const om of inner.matchAll(RE_HTML_OPTION)) {
                const lbl = stripPiHtmlText(om[2]) || collapsePiText(parsePiAttrs(om[1]).value ?? '');
                if (lbl) opts.push({ label: lbl });
            }
            fields.push({ question: q, options: opts, multiSelect: multi });
        }
    };

    const findClose = (s: string, from: number, tag: string): [number, number] => {
        const openPat = '<' + tag;
        const closePat = '</' + tag;
        const lower = s.toLowerCase();
        let depth = 1;
        let pos = from;
        while (pos < lower.length) {
            const nextOpen = lower.indexOf(openPat, pos);
            const nextClose = lower.indexOf(closePat, pos);
            if (nextClose < 0) return [s.length, s.length];
            if (nextOpen >= 0 && nextOpen < nextClose) {
                const abs = nextOpen + openPat.length;
                const ch = lower[abs];
                if (ch === '>' || ch === '/' || ch === ' ' || ch === '\t' || ch === '\n' || ch === '\r') depth++;
                pos = abs;
                continue;
            }
            const gt = lower.indexOf('>', nextClose);
            if (gt < 0) return [nextClose, s.length];
            depth--;
            if (depth === 0) return [nextClose, gt + 1];
            pos = gt + 1;
        }
        return [s.length, s.length];
    };

    const scanControls = (s: string, wrapLabel: string) => {
        let pos = 0;
        while (pos < s.length) {
            const lt = s.indexOf('<', pos);
            if (lt < 0) break;
            const gt = s.indexOf('>', lt);
            if (gt < 0) break;
            const trimmed = s.slice(lt + 1, gt).trim();
            const next = gt + 1;
            if (!trimmed || trimmed[0] === '/' || trimmed[0] === '!') {
                pos = next;
                continue;
            }
            const sp = trimmed.search(/[\s/]/);
            const tName = (sp >= 0 ? trimmed.slice(0, sp) : trimmed).toLowerCase();
            const attrRaw = sp >= 0 ? trimmed.slice(sp).replace(/[/\s]+$/, '') : '';
            if (tName === 'input') {
                addControl('input', attrRaw, '', wrapLabel);
                pos = next;
            } else if (tName === 'select' || tName === 'textarea') {
                const [iEnd, after] = findClose(s, next, tName);
                addControl(tName, attrRaw, s.slice(next, iEnd), wrapLabel);
                pos = after;
            } else pos = next;
        }
    };

    let pos = 0;
    while (pos < srcNoDeck.length) {
        const lt = srcNoDeck.indexOf('<', pos);
        if (lt < 0) break;
        const gt = srcNoDeck.indexOf('>', lt);
        if (gt < 0) break;
        let trimmed = srcNoDeck.slice(lt + 1, gt).trim();
        const next = gt + 1;
        if (!trimmed || trimmed[0] === '!') {
            pos = next;
            continue;
        }
        const closing = trimmed[0] === '/';
        if (closing) trimmed = trimmed.slice(1).trim();
        const sp = trimmed.search(/[\s/]/);
        const tName = (sp >= 0 ? trimmed.slice(0, sp) : trimmed).toLowerCase();
        const attrRaw = sp >= 0 ? trimmed.slice(sp).replace(/[/\s]+$/, '') : '';
        if (closing) {
            if (tName === 'fieldset' && fieldsetDepth > 0) {
                fieldsetDepth--;
                if (fieldsetDepth === 0) {
                    sectionTitle = '';
                    caption = '';
                }
            }
            pos = next;
            continue;
        }
        switch (tName) {
            case 'fieldset':
                fieldsetDepth++;
                if (fieldsetDepth === 1) {
                    sectionTitle = '';
                    caption = '';
                }
                pos = next;
                break;
            case 'legend': {
                const [iEnd, after] = findClose(srcNoDeck, next, 'legend');
                const txt = stripPiHtmlText(srcNoDeck.slice(next, iEnd));
                if (fieldsetDepth <= 1) sectionTitle = txt;
                else if (txt) caption = txt;
                pos = after;
                break;
            }
            case 'p':
            case 'h1':
            case 'h2':
            case 'h3':
            case 'h4':
            case 'h5':
            case 'h6': {
                const [iEnd, after] = findClose(srcNoDeck, next, tName);
                const inner = srcNoDeck.slice(next, iEnd);
                if (RE_HTML_CONTROL_TAG.test(inner)) pos = next;
                else {
                    const txt = stripPiHtmlText(inner);
                    if (txt) caption = txt;
                    pos = after;
                }
                break;
            }
            case 'ul':
            case 'ol':
            case 'table':
            case 'pre': {
                const [iEnd, after] = findClose(srcNoDeck, next, tName);
                const inner = srcNoDeck.slice(next, iEnd);
                if (RE_HTML_CONTROL_TAG.test(inner)) pos = next;
                else {
                    caption = '';
                    pos = after;
                }
                break;
            }
            case 'label': {
                const [iEnd, after] = findClose(srcNoDeck, next, 'label');
                const inner = srcNoDeck.slice(next, iEnd);
                if (RE_HTML_CONTROL_TAG.test(inner)) scanControls(inner, stripPiHtmlText(inner));
                pos = after;
                break;
            }
            case 'input':
                addControl('input', attrRaw, '', '');
                pos = next;
                break;
            case 'select':
            case 'textarea': {
                const [iEnd, after] = findClose(srcNoDeck, next, tName);
                addControl(tName, attrRaw, srcNoDeck.slice(next, iEnd), '');
                pos = after;
                break;
            }
            default:
                pos = next;
        }
    }

    const out: Record<string, unknown>[] = [];
    for (const f of fields) {
        if (f.question) out.push({ question: f.question, options: f.options, multiSelect: f.multiSelect });
    }
    out.push(...deckQuestions);
    return out;
}
