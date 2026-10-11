import { changesSince, needsFullSync, summarise } from "./changes.js";
import { dbIsCurrent } from "./db.js";
import { mirrorIndex } from "./local.js";
import { syncWiki, type SyncProgress } from "./sync.js";

/** Runs wiki syncs in the background for the app, and reports how up to date the mirror is. */

let running: (SyncProgress & { startedAt: string }) | null = null;
interface LastSync { ok: boolean; message: string; finishedAt: string }
let last: LastSync | null = null;

export interface WikiStatus {
  available: boolean;
  syncedAt?: string;
  pages?: number;
  /** Too old for an incremental sync (or missing): the next sync downloads everything. */
  needsFull: boolean;
  /** Mirrored pages edited, moved or deleted on the wiki since the last sync. */
  outdated: number;
  /** New pages on the wiki since the last sync, which may belong in the mirror. */
  created: number;
  /** When the wiki was last asked what changed. */
  checkedAt?: string;
  checkError?: string;
  running: (SyncProgress & { startedAt: string }) | null;
  last: LastSync | null;
}

export async function wikiStatus(): Promise<WikiStatus> {
  const index = await mirrorIndex();
  const base = { running, last, outdated: 0, created: 0 };
  if (!index) return { ...base, available: false, needsFull: true };
  const status: WikiStatus = { ...base, available: true, syncedAt: index.syncedAt, pages: index.pages.length, needsFull: needsFullSync(index) || !dbIsCurrent() };
  // While syncing, or when a full sync is due anyway, there's nothing worth asking the wiki.
  if (running || status.needsFull) return status;
  try {
    const { changes, checkedAt } = await changesSince(index);
    Object.assign(status, summarise(index, changes), { checkedAt: new Date(checkedAt).toISOString() });
  } catch (err) {
    status.checkError = err instanceof Error ? err.message : String(err);
  }
  return status;
}

/** Starts a sync in the background; false if one is already running here. */
export function startSync(full: boolean): boolean {
  if (running) return false;
  const startedAt = new Date().toISOString();
  running = { mode: full ? "full" : "incremental", phase: "Starting", done: 0, startedAt };
  syncWiki({ full, onProgress: (p) => (running = { ...p, startedAt }) })
    .then((r) => {
      const message = r.mode === "full" ? `Downloaded ${r.pages.toLocaleString("en-US")} pages.` : `Updated ${r.fetched} changed page${r.fetched === 1 ? "" : "s"}; ${r.pages.toLocaleString("en-US")} pages in the copy.`;
      last = { ok: true, message, finishedAt: new Date().toISOString() };
    })
    .catch((err) => {
      console.error("[wiki sync]", err);
      last = { ok: false, message: err instanceof Error ? err.message : String(err), finishedAt: new Date().toISOString() };
    })
    .finally(() => (running = null));
  return true;
}

