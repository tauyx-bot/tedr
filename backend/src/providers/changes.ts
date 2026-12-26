import type { AgentFileChange } from "./types.ts";

/** Codex sends a kind as `{type: "update", move_path}`; older versions sent the word itself. */
function changeKind(kind: any): string | undefined {
  if (typeof kind === "string") return kind;
  return typeof kind?.type === "string" ? kind.type : undefined;
}

/** For an added or deleted file Codex sends its whole content, not a diff: mark every line so it reads as one. */
function changeDiff(kind: string | undefined, diff: string): string {
  if ((kind !== "add" && kind !== "delete") || !diff || /^(@@|diff |--- )/.test(diff)) return diff;
  const mark = kind === "add" ? "+" : "-";
  return diff.replace(/\r?\n$/, "").split("\n").map((line) => mark + line).join("\n");
}

export function normalizeFileChanges(list: unknown): AgentFileChange[] {
  if (!Array.isArray(list)) return [];
  return list
    .filter((change) => change && typeof change === "object")
    .map((change: any) => {
      const kind = changeKind(change.kind);
      const moved = typeof change.kind?.move_path === "string" ? change.kind.move_path : "";
      return {
        path: String(change.path ?? change.file ?? "") + (moved ? ` → ${moved}` : ""),
        ...(kind ? { kind } : {}),
        ...(typeof change.diff === "string" ? { diff: changeDiff(kind, change.diff) } : {}),
      };
    })
    .filter((change) => change.path);
}
