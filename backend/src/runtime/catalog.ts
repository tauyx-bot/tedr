import { execFile } from "node:child_process";
import { readFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { promisify } from "node:util";
import type { AgentModel, ProviderId } from "../providers/index.ts";

export function parseCatalog(provider: ProviderId, data: any): AgentModel[] {
  if (provider === "cursor") return String(data).split(/\r?\n/).flatMap(line => {
    const m = /^([\w.:/-]+)\s+-\s+(.+)$/.exec(line.trim());
    return m ? [{ id: m[1]!, name: m[2]! }] : [];
  });
  if (provider === "pi") return Object.entries(data.providers ?? {}).flatMap(([provider, spec]: [string, any]) =>
    (spec.models ?? []).filter((m: any) => typeof m.id === "string").map((m: any) => ({ id: `${provider}/${m.id}`, name: m.name || m.id, provider })));
  return (data.models ?? []).filter((m: any) => m.slug && m.visibility !== "hide").map((m: any) => ({
    id: m.slug, name: m.display_name || m.slug, defaultReasoning: m.default_reasoning_level,
    reasoning: (m.supported_reasoning_levels ?? []).map((l: any) => l.effort ?? l).filter((l: unknown) => typeof l === "string"),
  }));
}

export async function localCatalog(provider: ProviderId, home = homedir()): Promise<AgentModel[]> {
  if (provider === "cursor") {
    const windows = process.platform === "win32";
    const result = await promisify(execFile)(windows ? "cmd.exe" : "cursor-agent",
      windows ? ["/d", "/c", "cursor-agent --list-models"] : ["--list-models"],
      { timeout: 12000, windowsHide: true, cwd: home });
    return parseCatalog(provider, result.stdout);
  }
  const files = provider === "pi" ? [".pi/agent/models.json"] : [".codex/model-catalog.json", ".codex/models_cache.json"];
  if (provider === "codex") {
    try {
      const config = await readFile(join(home, ".codex/config.toml"), "utf8");
      const root = config.split(/^\s*\[/m, 1)[0] ?? "";
      const setting = /^\s*model_catalog_json\s*=\s*("(?:\\.|[^"\\])*"|'[^']*')/m.exec(root)?.[1];
      if (setting) {
        const path = setting.startsWith("'") ? setting.slice(1, -1) : JSON.parse(setting);
        files.unshift(resolve(home, ".codex", path));
      }
    } catch { /* Fall back to the standard catalog paths. */ }
  }
  for (const file of files) {
    try {
      const models = parseCatalog(provider, JSON.parse(await readFile(resolve(home, file), "utf8")));
      if (models.length) return models;
    } catch { /* Another catalog or the last known list may still be available. */ }
  }
  return [];
}

// Project metadata only: never transmit provider config or credentials.
export const remoteCatalogScript = `import json,os,sys
provider=sys.argv[1]
for f in (['.pi/agent/models.json'] if provider=='pi' else ['.codex/model-catalog.json','.codex/models_cache.json']):
 try:
  data=json.load(open(os.path.expanduser('~/'+f)))
  if provider=='pi': rows=[dict(id=p+'/'+m['id'],name=m.get('name') or m['id'],provider=p) for p,v in data['providers'].items() for m in v.get('models',[])]
  else: rows=[dict(id=m['slug'],name=m.get('display_name') or m['slug'],reasoning=[x.get('effort') if isinstance(x,dict) else x for x in m.get('supported_reasoning_levels',[])]) for m in data['models'] if m.get('visibility')!='hide']
  if rows: print(json.dumps(rows));break
 except (OSError,ValueError,KeyError): pass
else: print('[]')`;
