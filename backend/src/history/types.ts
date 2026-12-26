import type { ProviderId } from "../providers/types.ts";

/**
 * Internal history metadata. `cwd` and `path` are kept for native resume and
 * never sent to the UI; the UI receives projectName only.
 */
export interface HistorySession {
  id: string;
  provider: ProviderId;
  title: string;
  cwd: string | null;
  updatedAt: number;
  pinned: boolean;
  projectKey: string;
  projectName: string;
  projectRank: number;
  threadRank: number | null;
  path?: string;
  nativePinned?: boolean;
}

export interface HistoryProject {
  key: string;
  provider: ProviderId;
  name: string;
  rank: number;
  pinned: boolean;
  sessionCount: number;
  pinnedCount: number;
}
