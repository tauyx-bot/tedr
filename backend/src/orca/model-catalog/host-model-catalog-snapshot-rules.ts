
import type {AgentModel} from '../../providers/types.ts'
type AgentSessionModelCatalogResult={origin:string;models:(AgentModel&{serviceTiers?:string[];defaultFastMode?:boolean})[];
  listingInProgress?:boolean;modelsDifferByWorkspace?:boolean;listingNamesConfiguredModel?:boolean;defaultHoldsInEveryWorkspace?:boolean}

type ListedHostModelCatalog = Exclude<AgentSessionModelCatalogResult, { origin: 'unknown' }>

/** One host's answers for one agent. */
export type HostModelCatalogSnapshot = {
  /** A session-less read's answer: the account a new chat would pin, with no workspace named. */
  readonly account: ListedHostModelCatalog | null
  /** A new chat's answer per worktree (`''` when it named none): only it says whether that
   *  workspace's own config replaces the listed default. */
  readonly byWorktree: ReadonlyMap<string, ListedHostModelCatalog>
}

export type HostModelCatalogLaunch = { newLaunch: boolean; worktree?: string; seedsModel: boolean }

function withoutNamedDefault(catalog: ListedHostModelCatalog): ListedHostModelCatalog {
  return {
    ...catalog,
    models: catalog.models.map(({ defaultFastMode, ...model }) => ({
      ...model,
      ...(defaultFastMode !== undefined && !model.serviceTiers?.length ? { defaultFastMode } : {}),
      isDefault: false
    })),
    listingNamesConfiguredModel: false
  }
}

/** A default no workspace config could replace stays; any other can't be promised to a new launch. */
export function withoutUnprovenNewLaunchDefault(
  catalog: AgentSessionModelCatalogResult
): AgentSessionModelCatalogResult {
  return catalog.origin === 'unknown' ||
    catalog.listingNamesConfiguredModel === false ||
    catalog.defaultHoldsInEveryWorkspace === true
    ? catalog
    : withoutNamedDefault(catalog)
}

/** Undefined when no answer fits this launch. Workspace config can replace defaults, so another workspace’s default is named only for no-default lists or host-proven workspace-independent defaults. */
export function selectHostModelCatalogSnapshot(
  snapshot: HostModelCatalogSnapshot | undefined,
  launch: HostModelCatalogLaunch
): AgentSessionModelCatalogResult | undefined {
  if (!snapshot) {
    return undefined
  }
  const exact = snapshot.byWorktree.get(launch.worktree ?? '')
  if (exact) {
    return exact
  }
  const listed = snapshot.account ?? snapshot.byWorktree.values().next().value
  if (!listed || listed.modelsDifferByWorkspace) {
    return undefined
  }
  if (
    !launch.newLaunch ||
    listed.listingNamesConfiguredModel === false ||
    listed.defaultHoldsInEveryWorkspace === true
  ) {
    return listed
  }
  // Another workspace may run a different default, so name none; the list itself still lets a new chat pick.
  return withoutNamedDefault(listed)
}

/** The snapshot after a host answer for `worktree` (null for a session-less read); undefined means keep none.
 *  An unknown or empty answer proves absence and retires what it answered for. One whose listing is
 *  still running proves nothing yet: it never replaces or retires a held list, but may fill an empty scope. */
export function withHostModelCatalogAnswer(
  snapshot: HostModelCatalogSnapshot | undefined,
  worktree: string | null,
  catalog: AgentSessionModelCatalogResult
): HostModelCatalogSnapshot | undefined {
  const listed = catalog.origin !== 'unknown' && catalog.models.length > 0
  if (catalog.listingInProgress) {
    const held =
      worktree === null
        ? !!snapshot && (snapshot.account !== null || snapshot.byWorktree.size > 0)
        : snapshot?.byWorktree.has(worktree) === true
    if (held || !listed) {
      return snapshot
    }
  }
  if (!listed) {
    if (worktree === null || !snapshot) {
      return undefined
    }
    if (!snapshot.byWorktree.has(worktree)) {
      return snapshot
    }
    const retired = snapshot.byWorktree.get(worktree)
    const byWorktree = new Map(snapshot.byWorktree)
    byWorktree.delete(worktree)
    return {
      account: retired && snapshot.account === retired ? null : snapshot.account,
      byWorktree
    }
  }
  if (worktree === null) {
    // A newer account-level list supersedes per-workspace answers made from an older one.
    return { account: catalog, byWorktree: new Map() }
  }
  const byWorktree = new Map(snapshot?.byWorktree).set(worktree, catalog)
  // A default no workspace can replace is every new chat's, wherever it runs.
  return {
    account: catalog.defaultHoldsInEveryWorkspace === true ? catalog : (snapshot?.account ?? null),
    byWorktree
  }
}
