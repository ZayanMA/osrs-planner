import { useCallback, useEffect, useRef, useState } from "react";
import { api, type WikiStatus, type WikiSyncRun } from "./api";
import { useConfirm } from "./ui";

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
  return !!s && !s.running && (!!s.partial || (s.available && (s.stale || s.needsDatabase || s.outdated > 0)));
}

const n = (x: number) => x.toLocaleString("en-US");

export function describeOutOfDate(s: WikiStatus): string {
  if (s.partial) return `A wiki download stopped partway (${n(s.partial.seen)} pages read). Syncing carries on from there.`;
  if (s.needsDatabase) return "This version of the app needs to rebuild the local wiki copy's database. A sync downloads the wiki again (about 15 minutes), and carries on if interrupted.";
  if (s.stale) return "The local wiki copy is a few weeks old. A sync checks every page and fetches only the ones that changed.";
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

function duration(ms: number): string {
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s}s`;
  const m = Math.round(s / 60);
  return m < 60 ? `${m} min` : `${Math.floor(m / 60)} h ${m % 60} min`;
}

/** What a running sync is doing, in words. */
function describeRun(run: WikiSyncRun) {
  const title =
    run.mode === "incremental" ? "Updating the wiki copy"
    : run.full ? "Re-downloading the whole wiki"
    : run.resumedFrom ? "Resuming the wiki download"
    : "Downloading the wiki";
  const of = run.total ? ` of ${run.estimated ? "~" : ""}${n(run.total)}` : "";
  const counts =
    run.mode === "full" ? `${n(run.done)}${of} pages read${run.kept !== undefined ? `, ${n(run.kept)} kept` : ""}`
    : run.total !== undefined ? `${n(run.done)}${of} pages`
    : run.done ? `${n(run.done)} pages checked` : "";
  // An estimated total can be passed; hold short of full until the server says it's done.
  const fraction = run.total ? Math.min(run.done / run.total, run.estimated ? 0.99 : 1) : undefined;
  return { title, phase: run.phase, counts, fraction };
}

/** Time left in the current phase, from how fast it has gone since this page first saw it. */
function useEta(run: WikiSyncRun | null | undefined): number | undefined {
  const first = useRef<{ phase: string; done: number; at: number } | null>(null);
  if (!run) {
    first.current = null;
    return undefined;
  }
  if (first.current?.phase !== run.phase || run.done < first.current.done) first.current = { phase: run.phase, done: run.done, at: Date.now() };
  const { done, at } = first.current;
  const elapsed = Date.now() - at;
  if (!run.total || elapsed < 8000 || run.done <= done) return undefined;
  return Math.max(0, ((run.total - run.done) * elapsed) / (run.done - done));
}

function Ring({ fraction }: { fraction?: number }) {
  const r = 7;
  const c = 2 * Math.PI * r;
  return (
    <svg className={`sync-ring${fraction === undefined ? " spinning" : ""}`} viewBox="0 0 18 18" width="18" height="18" aria-hidden>
      <circle className="track" cx="9" cy="9" r={r} />
      <circle className="arc" cx="9" cy="9" r={r} strokeDasharray={c} strokeDashoffset={c * (1 - (fraction ?? 0.25))} transform="rotate(-90 9 9)" />
    </svg>
  );
}

/** A small progress ring shown while a sync runs; hover for details, click for settings. */
export function SyncIndicator({ status, onOpen }: { status: WikiStatus | null; onOpen: () => void }) {
  const run = status?.running;
  const eta = useEta(run);
  if (!run) return null;
  const { title, phase, counts, fraction } = describeRun(run);
  const pct = fraction !== undefined ? `${Math.floor(fraction * 100)}%` : undefined;
  return (
    <div className="sync-indicator">
      <button className="sync-indicator-button" aria-label={`${title}${pct ? `, ${pct}` : ""}. Open settings`} onClick={onOpen}>
        <Ring fraction={fraction} />
      </button>
      <div className="sync-card" role="tooltip">
        <strong>{title}</strong>
        <span>{phase}{pct && <span className="sync-pct"> · {pct}</span>}</span>
        {counts && <span>{counts}</span>}
        <span className="muted">
          Started {ago(run.startedAt)}{eta !== undefined && ` · about ${duration(eta)} left`}
        </span>
        <span className="muted">You can keep chatting meanwhile. Click for settings.</span>
      </div>
    </div>
  );
}

/** The wiki copy section of the settings dialog. */
export function WikiSyncSection({ status, error, sync }: ReturnType<typeof useWikiStatus>) {
  const run = status?.running;
  const eta = useEta(run);
  const described = run && describeRun(run);
  const confirm = useConfirm();
  return (
    <section className="field wiki-sync">
      <span>Local wiki copy</span>
      {!status && !error && <small>Checking…</small>}
      {status && !status.available && !run && !status.partial && <small>Not downloaded yet. The first sync takes about 15 minutes.</small>}
      {status?.available && !run && (
        <small>
          {status.pages?.toLocaleString()} pages, synced {ago(status.syncedAt!)}.{" "}
          {status.checkError
            ? `Couldn't check the wiki for changes: ${status.checkError}`
            : wikiNeedsSync(status) && !status.partial
              ? describeOutOfDate(status)
              : status.checkedAt && `Up to date as of ${ago(status.checkedAt)}.`}
        </small>
      )}
      {status?.partial && !run && <small className="warn">{describeOutOfDate(status)}</small>}
      {described && (
        <div className="sync-progress">
          <div className="sync-progress-head">
            <strong>{described.title}</strong>
            {described.fraction !== undefined && <span>{Math.floor(described.fraction * 100)}%</span>}
          </div>
          <progress max={1} value={described.fraction} />
          <small>
            {described.phase}
            {described.counts && ` · ${described.counts}`}
          </small>
          <small className="muted">
            Started {ago(run!.startedAt)}{eta !== undefined && ` · about ${duration(eta)} left`}. It carries on if you close this, and picks up where it stopped if the app does.
          </small>
        </div>
      )}
      {!run && (
        <div className="wiki-sync-actions">
          <button onClick={() => sync(false)} title="Fetch only the pages the copy is missing or that changed">
            {status?.partial ? "Resume download" : status?.available ? "Sync now" : "Download"}
          </button>
          {(status?.available || status?.partial) && (
            <button
              className="secondary"
              title="Throw away the copy and re-download every page, about 15 minutes"
              onClick={async () => {
                const ok = await confirm({
                  title: "Re-download the whole wiki?",
                  body: "This throws away the local copy and downloads every page again, which takes about 15 minutes. You can keep chatting meanwhile.",
                  confirmLabel: "Re-download",
                });
                if (ok) sync(true);
              }}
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
