// Only a local hc pipe. Never execute the command appended by the core.
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
const [session, cwd] = process.argv.slice(2);
if (process.argv.length !== 5) process.exit(1);
if (!/^tedr[0-9a-f]{20}$/.test(session) || !existsSync(cwd + '/enabled')) process.exit(1);
const env = { PATH:process.env.PATH, SystemRoot:process.env.SystemRoot, ComSpec:process.env.ComSpec,
  HOME:cwd, USERPROFILE:cwd, APPDATA:cwd, LOCALAPPDATA:cwd, TEMP:cwd, TMP:cwd, TMPDIR:cwd,
  XDG_STATE_HOME:cwd, XDG_DATA_HOME:cwd, XDG_CONFIG_HOME:cwd, XDG_RUNTIME_DIR:cwd,
  XDG_CACHE_HOME:cwd, HC_SESSION:session };
const child = spawn('hc',['connect'],{env,cwd,stdio:'inherit',windowsHide:true});
const timer = setInterval(()=>{ if (!existsSync(cwd+'/enabled')) child.kill(); },100);
child.on('exit',code=>{clearInterval(timer);process.exitCode=code??1;});
