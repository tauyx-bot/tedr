import { createHash, randomUUID } from 'node:crypto';
import { stat } from 'node:fs/promises';
import { basename, isAbsolute, normalize, parse } from 'node:path';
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
  id: string;
  workspaceId: string;
  cwd: string;
  name: string;
  pinned: boolean;
  collapsed: boolean;
}

const projectsKey = 'registered-projects:v1';
export const registeredProjects = (store: HistoryStore) => store.getPreference<RegisteredProject[]>(projectsKey) ?? [];

async function directory(path: string) {
  return isAbsolute(path) && await stat(path).then(s => s.isDirectory(), () => false);
}

export async function projectRequest(store: HistoryStore, op: string, request: Record<string, unknown>) {
  if (request.machine && request.machine !== 'local') throw new Error('仅支持本机项目');
  let path: string | undefined;
  if (op === 'project.add' || (op === 'project.update' && request.cwd !== undefined)) {
    if (typeof request.cwd !== 'string' || !await directory(request.cwd)) throw new Error('文件夹不可用，请重新选择');
    path = normalize(request.cwd);
  }
  // Read after filesystem validation so concurrent windows merge against the latest list.
  let projects = registeredProjects(store);
  const match = path && projects.find(p => p.workspaceId === workspaceId('local', path));
  let project = projects.find(p => p.id === request.projectId);
  if (op === 'project.add' && path) {
    if (match) { project = match; project.collapsed = false; }
    else {
      project = { id: randomUUID(), workspaceId: workspaceId('local', path)!, cwd: path,
        name: basename(path) || parse(path).root, pinned: false, collapsed: false };
      projects.push(project);
    }
  } else if (op !== 'project.list') {
    if (!project) throw new Error('项目不存在，请刷新');
    if (op === 'project.remove') projects = projects.filter(p => p !== project);
    else {
      if (match && match !== project) throw new Error('文件夹已绑定其他项目');
      if (path) {
        const old = project.workspaceId;
        project.workspaceId = workspaceId('local', path)!;
        project.cwd = path;
        const agent = store.getPreference<string>(`workspace-agent:${old}`);
        if (agent) store.setPreference(`workspace-agent:${project.workspaceId}`, agent);
      }
      if (typeof request.name === 'string' && request.name.trim()) project.name = request.name.trim();
      if (typeof request.collapsed === 'boolean') project.collapsed = request.collapsed;
      if (typeof request.pinned === 'boolean') project.pinned = request.pinned;
    }
  }
  if (op !== 'project.list') store.setPreference(projectsKey, projects);
  return { projectId: project?.id, projects: await Promise.all(projects.map(async ({ cwd, ...p }) => ({
    ...p, parentLabel: basename(parse(cwd).dir), available: await directory(cwd),
  }))) };
}
