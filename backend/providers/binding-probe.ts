// machine.exec argv only. Return identity and path, never transcript contents.
export const probe = String.raw`import json, os, stat, sys
agent, sid, cap = sys.argv[1:]
if agent == 'codex':
    home = os.getenv('CODEX_HOME') or os.path.expanduser('~/.codex')
    depth = 3
else:
    home = os.getenv('PI_CODING_AGENT_DIR') or os.path.expanduser('~/.pi/agent')
    depth = 1
if not os.path.isabs(home): sys.exit(1)
root = os.path.realpath(os.path.join(home, 'sessions'))
stack = [(root, depth)]
found = None
budget = 100000
while stack:
    folder, levels = stack.pop()
    with os.scandir(folder) as entries:
        for entry in entries:
            budget -= 1
            if budget < 0: sys.exit(1)
            if levels and entry.is_dir(follow_symlinks=False):
                stack.append((entry.path, levels-1))
                continue
            n = entry.name
            if not n.endswith('.jsonl'): continue
            match = n.endswith('_'+sid+'.jsonl')
            if agent == 'codex':
                match = n.startswith('rollout-') and (match or n.endswith('-'+sid+'.jsonl') or '-'+sid+'_' in n)
            if match:
                if found or not entry.is_file(follow_symlinks=False): sys.exit(1)
                found = entry.path
if not found: sys.exit(1)
flags = os.O_RDONLY | getattr(os,'O_NOFOLLOW',0) | getattr(os,'O_NONBLOCK',0)
with os.fdopen(os.open(found,flags),'rb') as f:
    if not stat.S_ISREG(os.fstat(f.fileno()).st_mode): sys.exit(1)
    line = f.readline(int(cap))
if not line.endswith(b'\n'): sys.exit(1)
row = json.loads(line.decode('utf-8'))
if agent == 'codex':
    if row.get('type') != 'session_meta': sys.exit(1)
    row = row['payload']
elif row.get('type') != 'session': sys.exit(1)
if row.get('id') != sid: sys.exit(1)
print(json.dumps(dict(agent=agent,id=sid,path=found)))`;
