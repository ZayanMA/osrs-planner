import { useCallback, useEffect, useState } from "react";
import { api, type WikiStatus } from "./api";

/** How often to ask whether the wiki has moved on; the server caches its answer for 10 minutes. */
const CHECK_EVERY_MS = 15 * 60_000;
const WHILE_SYNCING_MS = 2000;

/** The local wiki copy's status, polled quickly while a sync runs and slowly otherwise. */
export function useWikiStatus() {
  const [status, setStatus] = useState<WikiStatus | null>(null);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      setStatus(await api.wiki());
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  const running = !!status?.running;
  useEffect(() => {
    refresh();
    const timer = window.setInterval(refresh, running ? WHILE_SYNCING_MS : CHECK_EVERY_MS);
    return () => window.clearInterval(timer);
  }, [refresh, running]);

  const sync = useCallback(async (full = false) => {
    try {
      setStatus(await api.syncWiki(full));
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      refresh();
    }
  }, [refresh]);

  return { status, error, sync };
}

/** True when it's worth nudging the user to sync. */
export function wikiNeedsSync(s: WikiStatus | null): boolean {
  return !!s && s.available && !s.running && (s.needsFull || s.outdated > 0);
}

export function describeOutOfDate(s: WikiStatus): string {
  if (s.needsFull) return "The local wiki copy is too old to update in place; a sync will download it again.";
  const created = s.created ? `, and ${s.created} new page${s.created === 1 ? "" : "s"} added,` : "";
  return `${s.outdated} page${s.outdated === 1 ? " in the local wiki copy has" : "s in the local wiki copy have"} changed on the wiki${created} since it was synced.`;
}

function ago(iso: string): string {
  const mins = Math.round((Date.now() - Date.parse(iso)) / 60_000);
  if (mins < 1) return "just now";
  if (mins < 60) return `${mins} min ago`;
  const hours = Math.round(mins / 60);
  if (hours < 48) return `${hours} hour${hours === 1 ? "" : "s"} ago`;
  return `${Math.round(hours / 24)} days ago`;
}

/** The wiki copy section of the settings dialog. */
export function WikiSyncSection({ status, error, sync }: ReturnType<typeof useWikiStatus>) {
  const run = status?.running;
  return (
    <section className="field wiki-sync">
      <span>Local wiki copy</span>
      {!status && !error && <small>Checking…</small>}
      {status && !status.available && !run && <small>Not downloaded yet. The first sync takes about 15 minutes.</small>}
      {status?.available && !run && (
        <small>
          {status.pages?.toLocaleString()} pages, synced {ago(status.syncedAt!)}.{" "}
          {status.checkError
            ? `Couldn't check the wiki for changes: ${status.checkError}`
            : wikiNeedsSync(status)
              ? describeOutOfDate(status)
              : status.checkedAt && `Up to date as of ${ago(status.checkedAt)}.`}
        </small>
      )}
      {run && (
        <>
          <small>
            {run.mode === "full" ? "Downloading the whole wiki" : "Updating changed pages"}: {run.phase.toLowerCase()}
            {run.total ? ` ${run.done}/${run.total}` : run.done ? ` (${run.done.toLocaleString()} read)` : ""}…
          </small>
          <progress max={run.total || undefined} value={run.total ? run.done : undefined} />
        </>
      )}
      {!run && (
        <div className="wiki-sync-actions">
          <button onClick={() => sync(false)}>{status?.available ? "Sync now" : "Download"}</button>
          {status?.available && !status.needsFull && (
            <button
              className="secondary"
              title="Re-download every page, about 15 minutes"
              onClick={() => window.confirm("Re-download the whole wiki? This takes about 15 minutes.") && sync(true)}
            >
              Full resync
            </button>
          )}
        </div>
      )}
      {status?.last && !run && <small className={status.last.ok ? "saved" : "error"}>Last sync {ago(status.last.finishedAt)}: {status.last.message}</small>}
      {error && <small className="error">{error}</small>}
    </section>
  );
}
