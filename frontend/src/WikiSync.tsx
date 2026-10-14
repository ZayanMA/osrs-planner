import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { api, type WikiStatus, type WikiSyncRun } from "./api";
import { Button, Icon, ProgressBar, ProgressRing, Tag, useConfirm } from "./ui";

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

/** True when there's no local wiki copy and no download running or stopped partway: a fresh install. */
export function wikiMissing(s: WikiStatus | null): boolean {
  return !!s && !s.running && !s.partial && !s.available;
}

/** What the first download costs, for prompts to start it. */
export const FIRST_DOWNLOAD = "a few hundred MB, about 15 minutes";

/** Says a page is working without the wiki, for when the pinned download prompt has been dismissed. */
export function WikiMissingNote({ children, onDownload }: { children: ReactNode; onDownload: () => void }) {
  return (
    <div className="banner banner-warn" role="status">
      <Icon name="alert" size={16} />
      <span className="banner-text">{children}</span>
      <Button size="sm" variant="primary" onClick={onDownload}>Download wiki</Button>
    </div>
  );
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

/** A small progress ring shown while a sync runs; hover or focus for details, click for settings. */
export function SyncIndicator({ status, onOpen }: { status: WikiStatus | null; onOpen: () => void }) {
  const run = status?.running;
  const eta = useEta(run);
  if (!run) return null;
  const { title, phase, counts, fraction } = describeRun(run);
  const pct = fraction !== undefined ? `${Math.floor(fraction * 100)}%` : undefined;
  return (
    <div className="sync-indicator">
      <button type="button" className="sync-indicator-button" aria-label={`${title}${pct ? `, ${pct}` : ""}. Open settings`} aria-describedby="sync-card" onClick={onOpen}>
        <ProgressRing label={title} value={fraction ?? 0} max={1} indeterminate={fraction === undefined} size={20} thickness={2.5} />
        {pct && <span className="sync-indicator-pct">{pct}</span>}
      </button>
      <div className="sync-card" id="sync-card" role="tooltip">
        <strong>{title}</strong>
        <span>{phase}{pct && <> · {pct}</>}</span>
        {counts && <span>{counts}</span>}
        <span className="sync-card-muted">
          Started {ago(run.startedAt)}{eta !== undefined && ` · about ${duration(eta)} left`}
        </span>
        <span className="sync-card-muted">You can keep chatting meanwhile. Click for settings.</span>
      </div>
    </div>
  );
}

type SyncState = { tone: "ok" | "warn" | "danger" | "neutral" | "accent"; label: string; detail: string };

/** One line on where the local copy stands, in plain words. */
function describeState(status: WikiStatus | null, error: string | null): SyncState {
  if (error && !status) return { tone: "danger", label: "Can't reach the app's server", detail: error };
  if (!status) return { tone: "neutral", label: "Checking…", detail: "" };
  if (status.running) return { tone: "accent", label: "Syncing", detail: "" };
  if (status.partial) return { tone: "warn", label: "Download stopped partway", detail: describeOutOfDate(status) };
  if (!status.available) return { tone: "warn", label: "Not downloaded yet", detail: `The planner reads the wiki from a copy on this computer. The first download is ${FIRST_DOWNLOAD}.` };
  const size = `${status.pages?.toLocaleString("en-US")} pages, synced ${ago(status.syncedAt!)}.`;
  if (status.last && !status.last.ok) return { tone: "danger", label: "The last sync failed", detail: `${size} ${status.last.message}` };
  if (status.checkError) return { tone: "warn", label: "Couldn't check for changes", detail: `${size} The wiki didn't answer: ${status.checkError}` };
  if (wikiNeedsSync(status)) return { tone: "warn", label: "Out of date", detail: `${size} ${describeOutOfDate(status)}` };
  return { tone: "ok", label: "Up to date", detail: `${size}${status.checkedAt ? ` Checked for changes ${ago(status.checkedAt)}.` : ""}` };
}

/** The wiki copy section of the settings dialog. */
export function WikiSyncSection({ status, error, sync }: ReturnType<typeof useWikiStatus>) {
  const run = status?.running;
  const eta = useEta(run);
  const described = run && describeRun(run);
  const confirm = useConfirm();
  const state = describeState(status, error);

  return (
    <section className="settings-section" aria-labelledby="settings-wiki">
      <h3 id="settings-wiki" className="settings-heading">Local wiki copy</h3>
      <div className={`sync-status sync-status-${state.tone}`} role="status">
        <div className="sync-status-head">
          <Tag tone={state.tone} icon={state.tone === "ok" ? "check" : state.tone === "danger" || state.tone === "warn" ? "alert" : undefined}>{state.label}</Tag>
        </div>
        {state.detail && <p className="sync-status-detail">{state.detail}</p>}

        {described && (
          <div className="sync-run">
            <div className="sync-run-head">
              <strong>{described.title}</strong>
              {described.fraction !== undefined && <span className="num">{Math.floor(described.fraction * 100)}%</span>}
            </div>
            {described.fraction !== undefined
              ? <ProgressBar label={described.title} value={described.fraction} max={1} size="md" />
              : <ProgressBar label={described.title} value={0} max={1} size="md" className="progress-indeterminate" />}
            <p className="sync-run-detail">
              {described.phase}
              {described.counts && ` · ${described.counts}`}
            </p>
            <p className="sync-run-detail">
              Started {ago(run!.startedAt)}{eta !== undefined && ` · about ${duration(eta)} left`}. It carries on if you close this, and picks up where it stopped if the app does.
            </p>
          </div>
        )}
      </div>

      {!run && (
        <div className="sync-actions">
          <Button variant="primary" icon="refresh" onClick={() => sync(false)} title="Fetch only the pages that are missing or changed">
            {status?.partial ? "Resume download" : status?.available ? "Sync now" : "Download the wiki"}
          </Button>
          {(status?.available || status?.partial) && (
            <Button
              title="Throw away the copy and download every page again, about 15 minutes"
              onClick={async () => {
                const ok = await confirm({
                  title: "Re-download the whole wiki?",
                  body: "This throws away the local copy and downloads every page again, which takes about 15 minutes. You can keep chatting meanwhile.",
                  confirmLabel: "Re-download",
                });
                if (ok) sync(true);
              }}
            >
              Re-download everything
            </Button>
          )}
        </div>
      )}
      {status?.last?.ok && !run && <p className="settings-muted">Last sync {ago(status.last.finishedAt)}: {status.last.message}</p>}
      {error && status && <p className="settings-error" role="alert"><Icon name="alert" size={14} />{error}</p>}
    </section>
  );
}
