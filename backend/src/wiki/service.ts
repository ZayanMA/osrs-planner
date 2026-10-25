import { changesSince, summarise, tooOldForChanges } from "./changes.js";
import { dbIsCurrent } from "./db.js";
import { warmWikiMap } from "./graph.js";
import { mirrorIndex } from "./local.js";
import { questFilesToRefresh } from "./mirror.js";
import { readCheckpoint, syncWiki, type SyncProgress } from "./sync.js";

/** Runs wiki syncs in the background for the app, and reports how up to date the mirror is. */

let running: (SyncProgress & { startedAt: string; full: boolean }) | null = null;
interface LastSync { ok: boolean; message: string; finishedAt: string }
let last: LastSync | null = null;

export interface WikiStatus {
  available: boolean;
  syncedAt?: string;
  pages?: number;
  /** Too old for the wiki's recent changes to say what changed: a sync compares every page's revision instead. */
  stale: boolean;
  /** The copy has no database, or one from an older version of the app: the next sync downloads everything to build it. */
  needsDatabase: boolean;
  /** An interrupted download that the next sync carries on from. */
  partial?: { startedAt: string; seen: number; kept: number };
  /** Mirrored pages edited, moved or deleted on the wiki since the last sync. */
  outdated: number;
  /** New pages on the wiki since the last sync, which may belong in the mirror. */
  created: number;
  /** When the wiki was last asked what changed. */
  checkedAt?: string;
  checkError?: string;
  /** full: a full resync was asked for, rather than an update or a resumed download. */
  running: (SyncProgress & { startedAt: string; full: boolean }) | null;
  last: LastSync | null;
}

export async function wikiStatus(): Promise<WikiStatus> {
  const [index, checkpoint] = await Promise.all([mirrorIndex(), readCheckpoint()]);
  const partial = checkpoint ? { startedAt: checkpoint.startedAt, seen: checkpoint.seen, kept: checkpoint.kept } : undefined;
  const base = { running, last, partial, outdated: 0, created: 0 };
  if (!index) return { ...base, available: false, stale: false, needsDatabase: false };
  const status: WikiStatus = { ...base, available: true, syncedAt: index.syncedAt, pages: index.pages.length, stale: tooOldForChanges(index), needsDatabase: !running && !dbIsCurrent() };
  // While syncing, or when a sync is due whatever changed, there's nothing worth asking the wiki.
  if (running || status.stale || status.needsDatabase) return status;
  try {
    const { changes, checkedAt } = await changesSince(index);
    Object.assign(status, summarise(index, changes), { checkedAt: new Date(checkedAt).toISOString() });
    // Quest pages this version of the app reads more from count as changed, so the copy offers to update.
    status.outdated += questFilesToRefresh(index).length;
  } catch (err) {
    status.checkError = err instanceof Error ? err.message : String(err);
  }
  return status;
}

const count = (n: number, what: string) => `${n.toLocaleString("en-US")} ${what}${n === 1 ? "" : "s"}`;

/** Starts a sync in the background; false if one is already running here. */
export function startSync(full: boolean): boolean {
  if (running) return false;
  const startedAt = new Date().toISOString();
  running = { mode: full ? "full" : "incremental", phase: "Starting", done: 0, startedAt, full };
  syncWiki({ full, onProgress: (p) => (running = { ...p, startedAt, full }) })
    .then((r) => {
      const message =
        r.mode === "full"
          ? `${r.resumed ? "Finished the download" : "Downloaded the wiki"}: ${count(r.pages, "page")}.`
          : r.fetched
            ? `Updated ${count(r.fetched!, "changed page")}${r.compared ? " after comparing every page" : ""}; ${count(r.pages, "page")} in the copy.`
            : `Already up to date; ${count(r.pages, "page")} in the copy.`;
      const images = r.images.downloaded ? ` Downloaded ${count(r.images.downloaded, "quest guide image")} (${(r.images.downloadedBytes / 1e6).toFixed(1)} MB).` : "";
      last = { ok: true, message: message + images, finishedAt: new Date().toISOString() };
      // Count the new copy for the wiki map's overview now, as part of the sync, not on the map's next visit.
      warmWikiMap();
    })
    .catch((err) => {
      console.error("[wiki sync]", err);
      last = { ok: false, message: err instanceof Error ? err.message : String(err), finishedAt: new Date().toISOString() };
    })
    .finally(() => (running = null));
  return true;
}
