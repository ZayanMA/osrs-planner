import { api, sleep, type Params } from "./api.js";
import type { IndexEntry, WikiIndex } from "./mirror.js";

/**
 * Tracks what has changed on the wiki since the mirror was last synced, using the wiki's
 * recent changes feed. Each check only asks for changes newer than the previous check,
 * so keeping up costs about one request no matter how old the mirror is.
 */

/** Recent changes only go back so far; older mirrors are compared with the wiki page by page instead. */
export const INCREMENTAL_MAX_AGE_DAYS = 25;
/** Checks within this long of the last one reuse its answer. */
const CHECK_TTL_MS = 10 * 60_000;
/** Edits can show up in recent changes a little after their timestamp, so each check overlaps the last. */
const OVERLAP_MS = 5 * 60_000;

export interface Change {
  /** Newest revision seen; 0 when the only changes were log events. */
  revid: number;
  /** Moved, deleted, imported etc.: the page needs re-fetching whatever its revision. */
  logged: boolean;
  created: boolean;
  /** Whether the newest revision is a redirect. */
  redirect: boolean;
  /** Newest change, ISO. */
  timestamp: string;
}

interface Tracker {
  syncedAt: string;
  /** Changes up to here have been fetched. */
  checkedUntil: string;
  checkedAt: number;
  changes: Map<string, Change>;
}

interface RecentChange {
  type: "edit" | "new" | "log";
  title: string;
  revid: number;
  timestamp: string;
  redirect?: boolean;
  logparams?: { target_title?: string };
}

let tracker: Tracker | undefined;
let inFlight: Promise<void> | undefined;

export function mirrorAgeDays(index: WikiIndex): number {
  return (Date.now() - Date.parse(index.syncedAt)) / 86_400_000;
}

/** Too old for the recent changes feed to say everything that changed since. */
export function tooOldForChanges(index: WikiIndex): boolean {
  return mirrorAgeDays(index) >= INCREMENTAL_MAX_AGE_DAYS;
}

function note(changes: Map<string, Change>, title: string, rc: RecentChange, viaLog: boolean) {
  const seen = changes.get(title);
  // Results come newest first, so the first one seen decides redirect and timestamp.
  if (!seen) {
    changes.set(title, { revid: rc.revid, logged: viaLog || rc.type === "log", created: rc.type === "new", redirect: !!rc.redirect, timestamp: rc.timestamp });
    return;
  }
  seen.revid = Math.max(seen.revid, rc.revid);
  seen.logged ||= viaLog || rc.type === "log";
  seen.created ||= rc.type === "new";
}

async function refresh(t: Tracker): Promise<void> {
  const started = new Date();
  const since = new Date(Date.parse(t.checkedUntil) - OVERLAP_MS).toISOString();
  let cont: Params = {};
  for (;;) {
    const res = await api<{ query: { recentchanges: RecentChange[] }; continue?: Params }>({
      list: "recentchanges", rcnamespace: "0", rcend: since, rcprop: "title|ids|loginfo|redirect|timestamp",
      rctype: "edit|new|log", rclimit: "max", ...cont,
    });
    for (const rc of res.query.recentchanges) {
      note(t.changes, rc.title, rc, false);
      if (rc.logparams?.target_title) note(t.changes, rc.logparams.target_title, rc, true);
    }
    if (!res.continue) break;
    cont = res.continue;
    await sleep(150);
  }
  t.checkedUntil = started.toISOString();
  t.checkedAt = Date.now();
}

/**
 * Every title changed on the wiki since the index was synced, checking again if the last check
 * is older than maxAgeMs. Concurrent callers share one check.
 */
export async function changesSince(index: WikiIndex, maxAgeMs = CHECK_TTL_MS): Promise<{ changes: Map<string, Change>; checkedAt: number }> {
  if (tracker?.syncedAt !== index.syncedAt) {
    tracker = { syncedAt: index.syncedAt, checkedUntil: index.syncedAt, checkedAt: 0, changes: new Map() };
  }
  const t = tracker;
  if (Date.now() - t.checkedAt >= maxAgeMs) {
    inFlight ??= refresh(t).finally(() => (inFlight = undefined));
    await inFlight;
  }
  return { changes: t.changes, checkedAt: t.checkedAt };
}

/** Whether a change still needs fetching, given what the mirror holds for that title. */
export function isPending(change: Change, entry: IndexEntry | undefined): boolean {
  return !entry || change.logged || change.revid > entry.revid;
}

/** Subpages the mirror never keeps; see classify(). */
const skippedSubpage = (title: string) => title.includes("/") && !/^Money making guide\/|\/(Strategies|Quick guide)$/.test(title);

/** What the changes mean for the mirror, for showing whether it needs a sync. */
export function summarise(index: WikiIndex, changes: Map<string, Change>) {
  const byTitle = new Map(index.pages.map((p) => [p.title, p]));
  let outdated = 0;
  let created = 0;
  for (const [title, change] of changes) {
    const entry = byTitle.get(title);
    if (entry) {
      if (isPending(change, entry)) outdated++;
    } else if (change.created && !change.redirect && !skippedSubpage(title) && change.timestamp >= index.syncedAt) created++;
  }
  return { outdated, created };
}
