import { createHash, randomUUID } from 'node:crypto';
import { stat } from 'node:fs/promises';
import type { HistoryStore } from '../storage/index.ts';
import { posix, win32 } from 'node:path';

// Some legacy providers use a literal directory as their project key.
export function publicProjectKey(machine: string, key: string): string {
  if (!key.startsWith('dir:')) return key;
  return `project:${createHash('sha256').update(JSON.stringify([machine, key])).digest('hex')}`;
}

/** A directory shared across providers, not an agent's own project identifier. */
export function workspaceId(machine: string, cwd?: string | null): string | undefined {
  if (!cwd) return;
  const windows = machine === 'local' && /^(?:[a-z]:[\\/]|[\\/]{2}[^\\/]+[\\/][^\\/]+)/i.test(cwd);
  if (!windows && !posix.isAbsolute(cwd)) return;
  const api = windows ? win32 : posix;
  const path = api.normalize(cwd);
  const normalized = path === api.parse(path).root ? path : path.replace(windows ? /\\+$/ : /\/+$/, '');
  return createHash('sha256').update(JSON.stringify([machine, windows ? normalized.toLowerCase() : normalized])).digest('hex');
}

interface RegisteredProject {
  machine: string;
  id: string;
  workspaceId: string;
  cwd: string;
  name: string;
  pinned: boolean;
  collapsed: boolean;
}

const projectsKey = 'registered-projects:v1';
export const registeredProjects = (store: HistoryStore) => store.getPreference<RegisteredProject[]>(projectsKey) ?? [];

export type RemoteDirectory=(machine:string,path:string,browse:boolean)=>Promise<string[]>;

export async function projectRequest(store:HistoryStore, op:string, request:Record<string,unknown>, remote?:RemoteDirectory){
  const machine=String(request.machine??'local');
  if(op==='project.list')return registeredProjects(store).filter(p=>p.machine===machine);
  const api=machine==='local'?win32:posix;
  const raw=String(request.cwd??'').trim();
  const path=api.normalize(raw);
  const key=workspaceId(machine,path);
  if(!key||!api.isAbsolute(path)||/[\0\r\n]/.test(path))throw Error('请输入绝对目录路径');
  if(op==='project.add'||op==='project.browse'){
    if(machine==='local'){
      if(!await stat(path).then(s=>s.isDirectory(),()=>false))throw Error('文件夹不可用，请重新选择');
    }else{
      if(!remote)throw Error('机器离线');
      const paths=await remote(machine,path,op==='project.browse');
      if(op==='project.browse')return paths;
    }
  }
  const projects=registeredProjects(store);
  let project=projects.find(p=>p.machine===machine&&p.workspaceId===key);
  const name=typeof request.name==='string'?request.name.trim():'';
  if(op==='project.add'){
    if(project)project.collapsed=false;
    else{
      project={machine,id:randomUUID(),workspaceId:key,cwd:path,name:name||api.basename(path)||path,pinned:false,collapsed:false};
      projects.push(project);
    }
  }else if(!project)throw Error('项目不存在');
  else if(op==='project.remove')projects.splice(projects.indexOf(project),1);
  else if(op==='project.update'){
    if(name)project.name=name;
    if(typeof request.pinned==='boolean')project.pinned=request.pinned;
    if(typeof request.collapsed==='boolean')project.collapsed=request.collapsed;
  }else throw Error('未知项目操作');
  store.setPreference(projectsKey,projects);
  return project.cwd;
}
