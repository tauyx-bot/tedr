import { homedir } from "node:os";
import { LOCAL_READERS } from "../history/index.ts";
import type { ProviderId } from "../providers/types.ts";
import type { HistoryStore } from "./history-store.ts";

export const LOCAL_PROVIDERS: ProviderId[] = ["codex", "pi", "cursor"];

/** Read native metadata only; this never launches or contacts an Agent. */
export function syncLocalHistory(
  store: HistoryStore,
  home = homedir(),
  machineId = "local",
  providers: ProviderId[] = LOCAL_PROVIDERS,
): Record<string, number> {
  const counts: Record<string, number> = {};
  for (const provider of providers) {
    const sessions = LOCAL_READERS[provider](home);
    store.replaceProfile(machineId, provider, sessions);
    counts[provider] = sessions.length;
  }
  store.setMeta(`synced:${machineId}`, String(Date.now()));
  return counts;
}
