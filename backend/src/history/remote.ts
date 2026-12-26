import type { CoreConnection } from "../core-client/index.ts";
import type { ProviderId } from "../providers/types.ts";
import { applyCodexDesktopOrdering, projectFromCwd } from "./local.ts";
import type { HistorySession } from "./types.ts";
import type { PreviewItem } from "./preview.ts";
import type { Preview } from "./preview-cache.ts";

const REMOTE_CODEX_SCRIPT = `
import sqlite3, os, json
home = os.path.expanduser('~')
p = os.path.join(home, '.codex', 'state_5.sqlite')
rows = []
try:
    db = sqlite3.connect('file:' + p + '?mode=ro', uri=True)
    cols = [r[1] for r in db.execute('pragma table_info(threads)')]
    if 'id' in cols and 'updated_at' in cols:
        fields = ['id', 'updated_at']
        for c in ['title','name','cwd','updated_at_ms','rollout_path','archived','is_pinned','first_user_message','preview']:
            if c in cols: fields.append(c)
        for row in db.execute('select ' + ','.join(fields) + ' from threads'):
            rows.append(dict(zip(fields, row)))
    db.close()
except Exception as e:
    print(json.dumps({'error': str(e)}))
    raise SystemExit(0)
print(json.dumps({'home': home, 'rows': rows}))
`;

export async function readRemoteCodexHistory(conn: CoreConnection, machine: string): Promise<HistorySession[]> {
  const result = await conn.request<any>(
    "machine.exec",
    { on: machine, argv: ["python3", "-c", REMOTE_CODEX_SCRIPT], timeout: 25 },
    35_000,
  );
  if (result?.code !== 0) {
    const stderr = result?.stderr ? Buffer.from(result.stderr, "base64").toString("utf8") : "";
    throw new Error(stderr.trim() || `remote history read failed (exit ${result?.code})`);
  }
  const stdout = Buffer.from(result.stdout ?? "", "base64").toString("utf8");
  const payload = JSON.parse(stdout) as { error?: string; home?: string; rows?: any[] };
  if (payload.error) throw new Error(payload.error);
  const home = payload.home ?? "/";
  const out: HistorySession[] = [];
  for (const row of payload.rows ?? []) {
    if (row.archived) continue;
    if (String(row.rollout_path ?? "").replace(/\\/g, "/").includes("/archived_sessions/")) continue;
    const cwd = typeof row.cwd === "string" && row.cwd ? row.cwd : null;
    const project = projectFromCwd(cwd, home);
    out.push({
      id: String(row.id),
      provider: "codex",
      title: String(row.title || row.name || row.first_user_message || row.preview || row.id).replace(/\s+/g, " ").trim().slice(0, 180),
      cwd,
      updatedAt: Number(row.updated_at_ms ?? (row.updated_at ? row.updated_at * 1000 : 0)),
      pinned: Boolean(row.is_pinned),
      projectKey: project.projectKey,
      projectName: project.projectName,
      projectRank: 100000,
      threadRank: null,
      path: typeof row.rollout_path === "string" ? row.rollout_path : undefined,
    });
  }
  return applyCodexDesktopOrdering(out);
}

const REMOTE_PREVIEW_SCRIPT = `
import json, os, sys
path = sys.argv[1]
limit = int(sys.argv[2])
known = sys.argv[3]
rev = ''
items = []
try:
    size = os.path.getsize(path)
    rev = str(size) + ':' + str(os.stat(path).st_mtime_ns)
    if rev == known:
        print(json.dumps({'rev': rev, 'unchanged': True}))
        raise SystemExit(0)
    start = max(0, size - 4 * 1024 * 1024)
    with open(path, 'rb') as f:
        f.seek(start)
        data = f.read()
    text = data.decode('utf-8', 'replace')
    if start > 0 and '\\n' in text:
        text = text.split('\\n', 1)[1]
    def blocks_text(content):
        if isinstance(content, str):
            return content
        if not isinstance(content, list):
            return ''
        parts = []
        for block in content:
            if isinstance(block, dict) and isinstance(block.get('text'), str):
                parts.append(block['text'])
        return '\\n'.join(parts).strip()
    def tool_category(name):
        n = (name or '').lower()
        if any(k in n for k in ('bash','shell','exec','command','terminal','powershell')): return 'command'
        if any(k in n for k in ('edit','write','patch','apply','create_file','replace','delete_file')): return 'edit'
        if any(k in n for k in ('read','view','open_file','cat','get_file')): return 'read'
        if any(k in n for k in ('grep','search','find','glob','list_dir')): return 'search'
        if any(k in n for k in ('web','fetch','http','browse')): return 'web'
        return 'unknown'
    def tool_detail(args):
        if isinstance(args, str):
            try: args = json.loads(args)
            except Exception: return ' '.join(args.split())[:160]
        if not isinstance(args, dict): return ''
        v = args.get('command') or args.get('cmd') or args.get('path') or args.get('file_path') or args.get('query') or args.get('pattern') or ''
        if isinstance(v, list): v = ' '.join(str(x) for x in v)
        return ' '.join(str(v).split())[:160]
    def exit_code(output):
        import re
        m = re.search(r'(?:Process exited with code|Exit code:|exited with code)\\s*(-?\\d+)', output or '', re.I)
        return int(m.group(1)) if m else None
    tools = {}
    turn_start = 0
    turn_id = None
    for line in text.split('\\n'):
        if '"response_item"' not in line and '"event_msg"' not in line:
            continue
        try:
            rec = json.loads(line)
        except Exception:
            continue
        if rec.get('type') == 'event_msg':
            event = rec.get('payload') or {}
            if event.get('type') == 'task_started':
                turn_start, turn_id = len(items), event.get('turn_id')
            elif event.get('type') in ('task_complete', 'turn_aborted'):
                if event['type'] == 'task_complete':
                    for entry in items[turn_start:]:
                        entry['turnDone'] = True
                        entry['turnMs'] = event.get('duration_ms', event.get('durationMs'))
                turn_start, turn_id = len(items), None
            continue
        if rec.get('type') != 'response_item':
            continue
        p = rec.get('payload') or {}
        t = p.get('type')
        if t == 'message' and p.get('role') in ('user','assistant'):
            value = blocks_text(p.get('content'))[:16000]
            if value:
                if p.get('role') == 'user': turn_start = len(items)
                items.append({'id': str(p.get('id') or ('m' + str(len(items)))), 'kind': p.get('role'), 'text': value, 'messagePhase': p.get('phase'), 'turnId': turn_id, 'turnDone': False})
        elif t == 'reasoning':
            value = blocks_text(p.get('summary'))[:16000]
            if value:
                items.append({'id': str(p.get('id') or ('r' + str(len(items)))), 'kind': 'thinking', 'text': value})
        elif t in ('function_call','custom_tool_call'):
            name = str(p.get('name') or 'tool')
            args = p.get('arguments') if p.get('arguments') is not None else p.get('input')
            cid = str(p.get('call_id') or p.get('id') or ('t' + str(len(items))))
            item = {'id': cid, 'kind': 'tool', 'name': name, 'category': tool_category(name), 'detail': tool_detail(args), 'text': (args if isinstance(args, str) else json.dumps(args or {}))[:16000], 'status': 'completed'}
            tools[cid] = item
            items.append(item)
        elif t in ('function_call_output','custom_tool_call_output'):
            cid = str(p.get('call_id') or p.get('id') or '')
            tool = tools.get(cid)
            if tool:
                out = blocks_text(p.get('output') or p.get('content') or '')[:16000]
                if out: tool['output'] = out
                code = exit_code(out)
                if code is not None:
                    tool['exitCode'] = code
                    tool['status'] = 'completed' if code == 0 else 'error'
except Exception as e:
    print(json.dumps({'error': str(e)}))
    raise SystemExit(0)
print(json.dumps({'rev': rev, 'items': items[-limit:]}))
`;

/** The script's answer; "unchanged" means the file still is what `cached` was read from. */
function previewFrom(stdout: string, cached?: Preview): Preview {
  const payload = JSON.parse(stdout) as { error?: string; rev?: string; unchanged?: boolean; items?: PreviewItem[] };
  if (payload.error) throw new Error(payload.error);
  if (payload.unchanged && cached) return cached;
  return { rev: payload.rev ?? "", items: Array.isArray(payload.items) ? payload.items : [] };
}

export async function readRemoteCodexPreview(
  conn: CoreConnection,
  machine: string,
  path: string,
  limit = 120,
  cached?: Preview,
): Promise<Preview> {
  const result = await conn.request<any>(
    "machine.exec",
    { on: machine, argv: ["python3", "-c", REMOTE_PREVIEW_SCRIPT, path, String(limit), cached?.rev ?? ""], timeout: 25 },
    35_000,
  );
  if (result?.code !== 0) throw new Error("remote preview read failed");
  const stdout = Buffer.from(result.stdout ?? "", "base64").toString("utf8");
  return previewFrom(stdout, cached);
}

const REMOTE_PI_HISTORY_SCRIPT = `
import os, json
home = os.path.expanduser('~')
root = os.path.join(home, '.pi', 'agent', 'sessions')
rows = []
for dirpath, _, files in os.walk(root):
    for name in files:
        if not name.endswith('.jsonl'): continue
        path = os.path.join(dirpath, name)
        try:
            st = os.stat(path)
            with open(path, 'rb') as f:
                data = f.read(131072).decode('utf-8', 'replace')
        except Exception:
            continue
        header = None; title = ''; first = ''; cwd = ''
        for line in data.split('\\n'):
            if not line.strip(): continue
            try: e = json.loads(line)
            except Exception: continue
            if e.get('type') == 'session': header = e; cwd = str(e.get('cwd') or '')
            elif e.get('type') == 'session_info' and e.get('name'): title = str(e.get('name'))
            elif not first and e.get('type') == 'message' and (e.get('message') or {}).get('role') == 'user':
                content = (e.get('message') or {}).get('content')
                if isinstance(content, str): first = content
                elif isinstance(content, list): first = ' '.join(str(b.get('text','')) for b in content if isinstance(b, dict) and b.get('type') == 'text')
        if not header: continue
        rows.append({'id': str(header.get('id') or name[:-6]), 'title': (title or first or header.get('id') or name)[:180], 'cwd': cwd, 'updatedAt': int(st.st_mtime * 1000), 'path': path})
print(json.dumps({'home': home, 'rows': rows}))
`;

export async function readRemotePiHistory(conn: CoreConnection, machine: string): Promise<HistorySession[]> {
  const result = await conn.request<any>(
    "machine.exec",
    { on: machine, argv: ["python3", "-c", REMOTE_PI_HISTORY_SCRIPT], timeout: 25 },
    35_000,
  );
  if (result?.code !== 0) throw new Error("remote Pi history read failed");
  const stdout = Buffer.from(result.stdout ?? "", "base64").toString("utf8");
  const payload = JSON.parse(stdout) as { home?: string; rows?: any[] };
  const home = payload.home ?? "/";
  return (payload.rows ?? [])
    .map((row) => {
      const cwd = typeof row.cwd === "string" && row.cwd ? row.cwd : null;
      const project = projectFromCwd(cwd, home);
      return {
        id: String(row.id),
        provider: "pi" as const,
        title: String(row.title || row.id).replace(/\s+/g, " ").trim().slice(0, 180),
        cwd,
        updatedAt: Number(row.updatedAt ?? 0),
        pinned: false,
        projectKey: project.projectKey,
        projectName: project.projectName,
        projectRank: 100000,
        threadRank: null,
        path: typeof row.path === "string" ? row.path : undefined,
      };
    })
    .sort((a, b) => b.updatedAt - a.updatedAt);
}

const REMOTE_PI_PREVIEW_SCRIPT = `
import json, os, sys
path = sys.argv[1]; limit = int(sys.argv[2]); known = sys.argv[3]; rev = ''; items = []
try:
    size = os.path.getsize(path); start = max(0, size - 4 * 1024 * 1024)
    rev = str(size) + ':' + str(os.stat(path).st_mtime_ns)
    if rev == known:
        print(json.dumps({'rev': rev, 'unchanged': True}))
        raise SystemExit(0)
    with open(path, 'rb') as f:
        f.seek(start); text = f.read().decode('utf-8', 'replace')
    if start > 0 and '\\n' in text: text = text.split('\\n', 1)[1]
    for line in text.split('\\n'):
        if not line.strip(): continue
        try: e = json.loads(line)
        except Exception: continue
        if e.get('type') != 'message': continue
        m = e.get('message') or {}; role = m.get('role')
        if role not in ('user','assistant'): continue
        content = m.get('content')
        if isinstance(content, str):
            if content: items.append({'id': role + '-' + str(len(items)), 'kind': role, 'text': content[:16000]})
        elif isinstance(content, list):
            for b in content:
                if not isinstance(b, dict): continue
                if b.get('type') == 'text' and isinstance(b.get('text'), str):
                    items.append({'id': role + '-' + str(len(items)), 'kind': role, 'text': b['text'][:16000]})
                elif b.get('type') == 'thinking' and isinstance(b.get('thinking'), str):
                    items.append({'id': 'th-' + str(len(items)), 'kind': 'thinking', 'text': b['thinking'][:16000]})
                elif b.get('type') == 'toolCall':
                    items.append({'id': 'tl-' + str(len(items)), 'kind': 'tool', 'name': str(b.get('name') or 'tool'), 'text': json.dumps(b.get('arguments') or {})[:16000], 'status': 'completed'})
except Exception as e:
    print(json.dumps({'error': str(e)})); raise SystemExit(0)
print(json.dumps({'rev': rev, 'items': items[-limit:]}))
`;

export async function readRemotePiPreview(conn: CoreConnection, machine: string, path: string, limit = 120, cached?: Preview): Promise<Preview> {
  const result = await conn.request<any>(
    "machine.exec",
    { on: machine, argv: ["python3", "-c", REMOTE_PI_PREVIEW_SCRIPT, path, String(limit), cached?.rev ?? ""], timeout: 25 },
    35_000,
  );
  if (result?.code !== 0) throw new Error("remote Pi preview read failed");
  return previewFrom(Buffer.from(result.stdout ?? "", "base64").toString("utf8"), cached);
}

export async function listMachines(conn: CoreConnection): Promise<Array<{ name: string; label: string; state?: string }>> {
  const result = await conn.request<any>("machine.list", {}, 15_000);
  const rows: any[] = Array.isArray(result?.machines) ? result.machines : [];
  return [
    { name: "local", label: "本机", state: "connected" },
    ...rows
      .filter((row) => row && row.name && !row.temporary)
      .map((row) => ({ name: String(row.name), label: String(row.name), ...(row.state ? { state: String(row.state) } : {}) })),
  ];
}
