/**
 * Mirrors the gameplay parts of the OSRS Wiki into backend/data/wiki as markdown files
 * in topic folders, plus an index of titles, aliases and summaries.
 *
 * Syncs only fetch what the copy is missing:
 * - the first download saves its place as it goes, so an interrupted one carries on where it stopped;
 * - a recent copy asks the wiki's recent changes which pages were edited, moved or deleted since;
 * - an older copy (recent changes only go back so far) lists every page's latest revision id and
 *   compares it with the copy's, which takes a couple of minutes rather than a full download.
 * Only a full resync (`full`) throws the copy away and downloads everything again.
 *
 * Run it from the app, or with `npm run wiki:sync` (see cli.ts).
 * Requests go one at a time with the app's User-Agent, as the wiki asks of API users.
 */
import { mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { config } from "../config.js";
import { wikiUrl } from "../osrs/wiki.js";
import { articleCount, latestRevid, queryPages, sleep, type ApiPage, type Params } from "./api.js";
import { changesSince, isPending, tooOldForChanges } from "./changes.js";
import { dbIsCurrent, placesFrom, WikiDbWriter } from "./db.js";
import { extractFacts } from "./facts.js";
import { imageTotals, mirrorImages, pruneQuestFolders, type ImageStats } from "./images.js";
import { classify, INDEX_FILE, isQuestFolder, isQuickGuide, pagePath, PLACES_FILE, QUEST_FILES, QUEST_FILES_VERSION, questFilesToRefresh, readIndex, uniquePath, WIKI_DIR, type IndexEntry, type WikiIndex } from "./mirror.js";
import { allSteps, questDetails, questSteps, walkthroughSteps } from "./questGuide.js";
import { convertWikitext } from "./wikitext.js";

export type SyncMode = "full" | "incremental";

export interface SyncProgress {
  mode: SyncMode;
  phase: string;
  done: number;
  total?: number;
  /** The total is the wiki's own rough page count, not an exact one. */
  estimated?: boolean;
  /** Where a resumed download picked up, so rates and ETAs only count this run. */
  resumedFrom?: number;
  /** Full downloads: pages kept in the copy so far (most of the wiki isn't gameplay). */
  kept?: number;
}

export interface SyncResult {
  mode: SyncMode;
  /** Pages in the mirror afterwards. */
  pages: number;
  /** Incremental only: pages re-fetched. */
  fetched?: number;
  /** Full only: carried on from an interrupted download. */
  resumed?: boolean;
  /** Incremental only: too old for recent changes, so every page's revision was compared. */
  compared?: boolean;
  /** Quick guide images: downloaded by this sync, and what the mirror holds afterwards. */
  images: { downloaded: number; downloadedBytes: number; files: number; bytes: number };
  /** Quick guides this sync wrote whose steps couldn't be read (their steps.json has no steps). */
  guidesWithoutSteps: string[];
}

/** What writing pages keeps track of during one sync. */
interface WriteContext {
  images: ImageStats;
  /** Mirrors to copy unchanged images from, besides the folder being written. */
  reuse: string[];
  guidesWithoutSteps: string[];
}

const newContext = (reuse: string[] = []): WriteContext => ({ images: { downloaded: 0, bytes: 0 }, reuse, guidesWithoutSteps: [] });

async function summarise(dir: string, ctx: WriteContext): Promise<Pick<SyncResult, "images" | "guidesWithoutSteps">> {
  const totals = await imageTotals(dir);
  return { images: { downloaded: ctx.images.downloaded, downloadedBytes: ctx.images.bytes, ...totals }, guidesWithoutSteps: ctx.guidesWithoutSteps.sort() };
}

/** Writes places.json from the database, a line per page: where every mirrored page with a map field is. */
async function writePlaces(dir: string): Promise<void> {
  const lines = Object.entries(placesFrom(dir)).map(([title, p]) => `  ${JSON.stringify(title)}: ${JSON.stringify(p)}`);
  const file = path.join(dir, PLACES_FILE);
  await writeFile(`${file}.tmp`, `{\n${lines.join(",\n")}\n}\n`);
  await rename(`${file}.tmp`, file);
}

/** Where a full download is built before being swapped in, and its saved place. */
const NEW_DIR = `${WIKI_DIR}.new`;
const CHECKPOINT_FILE = path.join(NEW_DIR, "progress.json");
/** Save progress every this many batches of 50 pages. */
const SAVE_EVERY = 10;

export interface Checkpoint {
  startedAt: string;
  latestRevid: number;
  /** Pages read and kept so far. */
  seen: number;
  kept: number;
  /** The query continuation to carry on from. */
  next: Params;
}

/** The saved place of an interrupted full download, or null if there isn't one. */
export async function readCheckpoint(): Promise<Checkpoint | null> {
  try {
    return JSON.parse(await readFile(CHECKPOINT_FILE, "utf8")) as Checkpoint;
  } catch {
    return null;
  }
}

const PAGE_PROPS: Params = {
  prop: "revisions|categories|info|redirects",
  rvprop: "content|ids",
  rvslots: "main",
  clshow: "!hidden",
  cllimit: "max",
  rdprop: "title",
  rdnamespace: "0",
  rdlimit: "max",
};

/** Writes one page (file and database rows) if it belongs in the mirror; returns its index entry, or null if skipped. */
async function writePage(dir: string, page: ApiPage, taken: Set<string>, db: WikiDbWriter, ctx: WriteContext): Promise<IndexEntry | null> {
  const rev = page.revisions?.[0];
  if (page.missing || page.redirect || !rev || page.pageid === undefined) return null;
  const categories = new Set((page.categories ?? []).map((c) => c.title.replace(/^Category:/, "")));
  // Quick guides keep their links and images: they're what a step is about and what it shows.
  const guide = page.title.endsWith("/Quick guide");
  const converted = convertWikitext(rev.slots.main.content, page.title, guide ? { links: true, images: true } : {});
  const folder = classify(page.title, categories, converted.infoboxType);
  if (!folder) return null;

  let file = pagePath(page.title, folder);
  // Windows paths ignore case, so "Rune pouch" and "Rune Pouch" would collide.
  if (taken.has(file.toLowerCase())) file = uniquePath(file, page.pageid);
  taken.add(file.toLowerCase());

  const url = wikiUrl(page.title);
  const fields = Object.entries(converted.infobox).map(([k, v]) => `${k}: ${v.replace(/\s*\n\s*/g, "; ")}`);
  const header = [
    "---",
    `title: ${page.title}`,
    `url: ${url}`,
    `categories: ${[...categories].join(", ")}`,
    ...(converted.infoboxType ? [`infobox: ${converted.infoboxType}`, ...fields] : []),
    "---",
  ].join("\n");
  await mkdir(path.dirname(path.join(dir, file)), { recursive: true });
  const text = `${header}\n\n# ${page.title}\n\n${converted.markdown}\n`;
  await writeFile(path.join(dir, file), text);
  if (isQuickGuide(folder)) {
    const questDir = path.posix.dirname(file);
    const steps = questSteps(rev.slots.main.content, page.title, url);
    // Reported rather than fatal: the guide itself is still there to read.
    if (!allSteps(steps).length) ctx.guidesWithoutSteps.push(page.title);
    await writeFile(path.join(dir, questDir, QUEST_FILES.steps), `${JSON.stringify(steps, null, 2)}\n`);
    await mirrorImages(dir, questDir, converted.images, ctx.images, ctx.reuse);
  }
  if (isQuestFolder(folder)) {
    const questDir = path.join(dir, path.posix.dirname(file));
    const details = questDetails(rev.slots.main.content, page.title);
    if (details) await writeFile(path.join(questDir, QUEST_FILES.details), `${JSON.stringify(details, null, 2)}\n`);
    else await rm(path.join(questDir, QUEST_FILES.details), { force: true });
    // Only read when there's no quick guide, but kept up to date in case the guide goes.
    const walkthrough = walkthroughSteps(rev.slots.main.content, page.title, url);
    if (walkthrough) await writeFile(path.join(questDir, QUEST_FILES.walkthrough), `${JSON.stringify(walkthrough, null, 2)}\n`);
    else await rm(path.join(questDir, QUEST_FILES.walkthrough), { force: true });
  }
  const entry: IndexEntry = {
    title: page.title, path: file, folder, url, summary: converted.summary,
    aliases: (page.redirects ?? []).map((r) => r.title), revid: rev.revid,
    categories: [...categories], infobox: converted.infoboxType,
  };
  db.write({ entry, fields: converted.fields, facts: extractFacts(rev.slots.main.content), text, places: converted.places });
  return entry;
}

/** questFiles: the version the quest files are now written at; a save part way through a sync passes the old one. */
async function saveIndex(dir: string, entries: Map<string, IndexEntry>, syncedAt: string, latestRevid?: number, questFiles: number | undefined = QUEST_FILES_VERSION): Promise<void> {
  const index: WikiIndex = { syncedAt, latestRevid, ...(questFiles !== undefined ? { questFiles } : {}), pages: [...entries.values()].sort((a, b) => a.path.localeCompare(b.path)) };
  // Write then rename, so the app never reads a half-written index.
  const file = path.join(dir, INDEX_FILE);
  await writeFile(`${file}.tmp`, JSON.stringify(index));
  await rename(`${file}.tmp`, file);
}

/** Downloads every page, carrying on from an interrupted download unless told to restart. */
async function fullSync(progress: (p: SyncProgress) => void, restart: boolean): Promise<SyncResult> {
  // Build into a separate folder and swap it in at the end, so a failed run leaves the old mirror intact.
  const saved = restart ? null : await readCheckpoint();
  // A download from before a database change can't be carried on; start it again.
  const partial = saved && dbIsCurrent(NEW_DIR) ? await readIndex(NEW_DIR) : null;
  const resumed = !!(saved && partial);
  if (!resumed) {
    await rm(NEW_DIR, { recursive: true, force: true });
    await mkdir(NEW_DIR, { recursive: true });
  }
  const db = resumed ? WikiDbWriter.open(NEW_DIR) : WikiDbWriter.create(NEW_DIR);

  // A resumed download keeps its original start, so the next sync also picks up edits made meanwhile.
  const startedAt = resumed ? saved.startedAt : new Date().toISOString();
  const latest = resumed ? saved.latestRevid : await latestRevid();
  const entries = new Map((partial?.pages ?? []).map((e) => [e.title, e]));
  const taken = new Set([...entries.values()].map((e) => e.path.toLowerCase()));
  let seen = resumed ? saved.seen : 0;
  const resumedFrom = seen;
  const estimate = await articleCount();
  const report = (phase: string) =>
    progress({ mode: "full", phase, done: seen, total: estimate && Math.max(estimate, seen), estimated: true, resumedFrom, kept: entries.size });

  // Unchanged guide images are copied over from the current mirror rather than downloaded again.
  const ctx = newContext([WIKI_DIR]);
  const params = { generator: "allpages", gapnamespace: "0", gapfilterredir: "nonredirects", gaplimit: "50", ...PAGE_PROPS };
  report(resumed ? "Resuming the download" : "Downloading pages");
  let batches = 0;
  try {
    for await (const { pages, next } of queryPages(params, resumed ? saved.next : {})) {
      for (const page of pages) {
        seen++;
        // A resumed run may re-read a few pages saved just before it stopped; clear their rows first.
        if (resumed) db.remove(page.title);
        const entry = await writePage(NEW_DIR, page, taken, db, ctx);
        if (entry) entries.set(entry.title, entry);
      }
      if (next && ++batches % SAVE_EVERY === 0) {
        // Database and index first: if we stop before the checkpoint, the older one just re-reads a few pages.
        db.commit();
        await saveIndex(NEW_DIR, entries, startedAt, latest, undefined);
        const checkpoint: Checkpoint = { startedAt, latestRevid: latest, seen, kept: entries.size, next };
        await writeFile(CHECKPOINT_FILE, JSON.stringify(checkpoint));
      }
      report("Downloading pages");
    }
  } catch (err) {
    // Only the pages since the last checkpoint are lost; the next sync carries on from it.
    db.abort();
    throw err;
  }

  report("Building the database");
  db.close();
  await writePlaces(NEW_DIR);
  await saveIndex(NEW_DIR, entries, startedAt, latest);
  await rm(CHECKPOINT_FILE, { force: true });
  const summary = await summarise(NEW_DIR, ctx);
  report("Swapping in the new copy");
  await rm(WIKI_DIR, { recursive: true, force: true });
  // Windows refuses to rename a folder something has open (a terminal, antivirus); wait and retry.
  for (let attempt = 1; ; attempt++) {
    try {
      await rename(NEW_DIR, WIKI_DIR);
      break;
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code !== "EBUSY" && (err as NodeJS.ErrnoException).code !== "EPERM") throw err;
      if (attempt === 10) throw new Error(`Couldn't rename ${NEW_DIR} to ${WIKI_DIR}: is a terminal or program using that folder? Close it and rename it yourself.`);
      await sleep(3000);
    }
  }
  return { mode: "full", pages: entries.size, resumed, ...summary };
}

/**
 * Re-fetches the given titles into the mirror and drops the gone ones. Saves as it goes under
 * the old sync time, so if it's interrupted the next sync skips what's already been fetched.
 */
async function refetch(index: WikiIndex, titles: string[], gone: string[], progress: (p: SyncProgress) => void, ctx: WriteContext): Promise<Map<string, IndexEntry>> {
  const entries = new Map(index.pages.map((e) => [e.title, e]));
  const taken = new Set(index.pages.map((e) => e.path.toLowerCase()));
  const db = WikiDbWriter.open(WIKI_DIR);

  // Which page each redirect in the copy points to.
  const aliasOf = new Map<string, string>();
  for (const e of entries.values()) for (const a of e.aliases) aliasOf.set(a, e.title);

  const drop = async (title: string) => {
    db.remove(title);
    const old = entries.get(title);
    if (!old) return;
    await rm(path.join(WIKI_DIR, old.path), { force: true });
    // A guide's images stay until the end, in case it's written again straight away (see pruneQuestFolders).
    if (isQuickGuide(old.folder)) await rm(path.join(WIKI_DIR, path.posix.dirname(old.path), QUEST_FILES.steps), { force: true });
    taken.delete(old.path.toLowerCase());
    entries.delete(title);
    for (const a of old.aliases) if (aliasOf.get(a) === title) aliasOf.delete(a);
  };

  const write = async (page: ApiPage) => {
    const entry = await writePage(WIKI_DIR, page, taken, db, ctx);
    if (!entry) return;
    entries.set(entry.title, entry);
    for (const a of entry.aliases) aliasOf.set(a, entry.title);
  };

  // A redirect that was deleted, now points elsewhere or became a page is no longer the old page's alias.
  const unalias = (title: string, owner: string | null) => {
    db.removeAlias(title, owner);
    const held = aliasOf.get(title);
    if (!held || held === owner) return;
    aliasOf.delete(title);
    const entry = entries.get(held);
    if (entry) entries.set(held, { ...entry, aliases: entry.aliases.filter((a) => a !== title) });
  };

  try {
    for (const title of gone) {
      await drop(title);
      unalias(title, null);
    }
    progress({ mode: "incremental", phase: "Updating changed pages", done: 0, total: titles.length });
    for (let i = 0; i < titles.length; i += 50) {
      const batch = titles.slice(i, i + 50);
      // redirects=1 swaps each redirect for the page it points to, so a new alias refreshes that page.
      const fetched: ApiPage[] = [];
      for await (const { pages } of queryPages({ titles: batch.join("|"), redirects: "1", ...PAGE_PROPS })) fetched.push(...pages);

      // A mirrored page that came back as something else has become a redirect. Drop it before writing
      // the batch: if only the case of its title changed, the new file has the same name on Windows.
      const returned = new Set(fetched.map((p) => p.title));
      for (const title of batch) if (!returned.has(title)) await drop(title);
      const owners = new Map<string, string>();
      for (const page of fetched) {
        if (!page.missing) owners.set(page.title, page.title);
        for (const r of page.redirects ?? []) owners.set(r.title, page.title);
      }
      for (const title of batch) unalias(title, owners.get(title) ?? null);
      for (const page of fetched) {
        // Rewrite from scratch: the page may have moved folder or been deleted.
        await drop(page.title);
        await write(page);
      }
      const done = Math.min(i + 50, titles.length);
      if (done < titles.length && (i / 50) % SAVE_EVERY === SAVE_EVERY - 1) {
        db.commit();
        await saveIndex(WIKI_DIR, entries, index.syncedAt, revidAtSync(index), index.questFiles);
      }
      progress({ mode: "incremental", phase: "Updating changed pages", done, total: titles.length });
    }
  } catch (err) {
    db.abort();
    throw err;
  }
  db.close();
  await pruneQuestFolders(WIKI_DIR);
  await writePlaces(WIKI_DIR);
  return entries;
}

/** Fetches what the wiki's recent changes say was edited, moved or deleted since the last sync. */
async function incrementalSync(index: WikiIndex, progress: (p: SyncProgress) => void): Promise<SyncResult> {
  const started = new Date().toISOString();
  progress({ mode: "incremental", phase: "Checking what changed", done: 0 });
  const latest = await latestRevid();
  // Always ask the wiki again (maxAge 0); only changes since the last check are fetched.
  const { changes } = await changesSince(index, 0);

  const byTitle = new Map(index.pages.map((e) => [e.title, e]));
  // Pages the mirror already has at their newest revision are skipped.
  const titles = [...changes].filter(([title, change]) => isPending(change, byTitle.get(title))).map(([title]) => title);
  titles.push(...questFilesToRefresh(index).filter((t) => !titles.includes(t)));
  const ctx = newContext();
  const entries = await refetch(index, titles, [], progress, ctx);
  await saveIndex(WIKI_DIR, entries, started, latest);
  return { mode: "incremental", pages: entries.size, fetched: titles.length, ...(await summarise(WIKI_DIR, ctx)) };
}

/**
 * For a copy too old for recent changes: lists every page's latest revision (500 to a request)
 * and fetches only those newer than the copy's.
 */
async function compareSync(index: WikiIndex, progress: (p: SyncProgress) => void): Promise<SyncResult> {
  const started = new Date().toISOString();
  const latest = await latestRevid();
  // Pages edited after the last sync have higher revisions than this.
  const since = revidAtSync(index);
  const byTitle = new Map(index.pages.map((e) => [e.title, e]));

  const titles: string[] = [];
  const listed = new Set<string>();
  let seen = 0;
  progress({ mode: "incremental", phase: "Comparing every page with the wiki", done: 0 });
  for await (const { pages } of queryPages({ generator: "allpages", gapnamespace: "0", gaplimit: "max", prop: "info" })) {
    for (const page of pages) {
      seen++;
      listed.add(page.title);
      const entry = page.redirect ? undefined : byTitle.get(page.title);
      // A changed redirect is fetched too: it resolves to its target, refreshing that page's aliases.
      if ((page.lastrevid ?? 0) > (entry?.revid ?? since)) titles.push(page.title);
    }
    progress({ mode: "incremental", phase: "Comparing every page with the wiki", done: seen });
  }

  // Mirrored pages the wiki no longer has have been deleted.
  const gone = index.pages.filter((p) => !listed.has(p.title)).map((p) => p.title);
  // So have redirects to them, which would otherwise stay aliases of their old pages.
  gone.push(...index.pages.flatMap((p) => p.aliases).filter((a) => !listed.has(a)));
  titles.push(...questFilesToRefresh(index).filter((t) => !titles.includes(t)));
  const ctx = newContext();
  const entries = await refetch(index, titles, gone, progress, ctx);
  await saveIndex(WIKI_DIR, entries, started, latest);
  return { mode: "incremental", pages: entries.size, fetched: titles.length, compared: true, ...(await summarise(WIKI_DIR, ctx)) };
}

/** The newest revision on the wiki when the copy was synced; older copies didn't record it, and their newest page is a close stand-in. */
function revidAtSync(index: WikiIndex): number {
  return index.latestRevid ?? index.pages.reduce((max, p) => Math.max(max, p.revid), 0);
}

const LOCK_FILE = path.join(config.dataDir, "wiki-sync.lock");

function alive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    // EPERM: it exists but belongs to someone else.
    return (err as NodeJS.ErrnoException).code === "EPERM";
  }
}

/** Stops the app and `npm run wiki:sync` from syncing at the same time. */
async function lock(): Promise<() => Promise<void>> {
  await mkdir(config.dataDir, { recursive: true });
  const pid = Number(await readFile(LOCK_FILE, "utf8").catch(() => ""));
  if (pid && pid !== process.pid && alive(pid)) throw new Error(`A wiki sync is already running (process ${pid}).`);
  // No lock, or a stale one left by a process that died mid-sync.
  await writeFile(LOCK_FILE, String(process.pid));
  return () => rm(LOCK_FILE, { force: true });
}

/**
 * Brings the mirror up to date, fetching only what it's missing: finishes an interrupted download,
 * otherwise updates the copy in place. With full, throws everything away and downloads it again.
 */
export async function syncWiki(opts: { full?: boolean; onProgress?: (p: SyncProgress) => void } = {}): Promise<SyncResult> {
  const progress = opts.onProgress ?? (() => {});
  const unlock = await lock();
  try {
    if (opts.full) return await fullSync(progress, true);
    const index = await readIndex();
    // A mirror without a database, or with one from an older version of this app, needs a full sync to build it.
    if (!index || !dbIsCurrent() || (await readCheckpoint())) return await fullSync(progress, false);
    return tooOldForChanges(index) ? await compareSync(index, progress) : await incrementalSync(index, progress);
  } finally {
    await unlock();
  }
}
