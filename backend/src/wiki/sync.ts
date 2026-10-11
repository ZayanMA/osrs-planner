/**
 * Mirrors the gameplay parts of the OSRS Wiki into backend/data/wiki as markdown files
 * in topic folders, plus an index of titles, aliases and summaries.
 *
 * A full sync downloads everything; an incremental one fetches only the pages the wiki's
 * recent changes say were edited, moved or deleted since the last sync. Run it from the app,
 * or with `npm run wiki:sync` (see cli.ts).
 *
 * Requests go one at a time with the app's User-Agent, as the wiki asks of API users.
 */
import { mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { config } from "../config.js";
import { wikiUrl } from "../osrs/wiki.js";
import { queryPages, sleep, type ApiPage, type Params } from "./api.js";
import { changesSince, isPending, needsFullSync } from "./changes.js";
import { dbIsCurrent, WikiDbWriter } from "./db.js";
import { extractFacts } from "./facts.js";
import { classify, fileName, INDEX_FILE, readIndex, WIKI_DIR, type IndexEntry, type WikiIndex } from "./mirror.js";
import { convertWikitext } from "./wikitext.js";

export type SyncMode = "full" | "incremental";

export interface SyncProgress {
  mode: SyncMode;
  phase: string;
  done: number;
  total?: number;
}

export interface SyncResult {
  mode: SyncMode;
  /** Pages in the mirror afterwards. */
  pages: number;
  /** Incremental only: pages re-fetched. */
  fetched?: number;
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
async function writePage(dir: string, page: ApiPage, taken: Set<string>, db: WikiDbWriter): Promise<IndexEntry | null> {
  const rev = page.revisions?.[0];
  if (page.missing || page.redirect || !rev || page.pageid === undefined) return null;
  const categories = new Set((page.categories ?? []).map((c) => c.title.replace(/^Category:/, "")));
  const converted = convertWikitext(rev.slots.main.content, page.title);
  const folder = classify(page.title, categories, converted.infoboxType);
  if (!folder) return null;

  let file = `${folder}/${fileName(page.title, folder)}`;
  // Windows paths ignore case, so "Rune pouch" and "Rune Pouch" would collide.
  if (taken.has(file.toLowerCase())) file = file.replace(/\.md$/, ` (${page.pageid}).md`);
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
  await mkdir(path.join(dir, folder), { recursive: true });
  await writeFile(path.join(dir, file), `${header}\n\n# ${page.title}\n\n${converted.markdown}\n`);
  const entry: IndexEntry = {
    title: page.title, path: file, folder, url, summary: converted.summary,
    aliases: (page.redirects ?? []).map((r) => r.title), revid: rev.revid,
    categories: [...categories], infobox: converted.infoboxType,
  };
  db.write({ entry, fields: converted.fields, facts: extractFacts(rev.slots.main.content) });
  return entry;
}

async function saveIndex(dir: string, entries: Map<string, IndexEntry>, syncedAt: string): Promise<void> {
  const index: WikiIndex = { syncedAt, pages: [...entries.values()].sort((a, b) => a.path.localeCompare(b.path)) };
  // Write then rename, so the app never reads a half-written index.
  const file = path.join(dir, INDEX_FILE);
  await writeFile(`${file}.tmp`, JSON.stringify(index));
  await rename(`${file}.tmp`, file);
}

async function fullSync(progress: (p: SyncProgress) => void): Promise<SyncResult> {
  const started = new Date().toISOString();
  // Build into a fresh folder and swap it in at the end, so a failed run leaves the old mirror intact.
  const dir = `${WIKI_DIR}.new`;
  await rm(dir, { recursive: true, force: true });
  await mkdir(dir, { recursive: true });

  const entries = new Map<string, IndexEntry>();
  const taken = new Set<string>();
  let seen = 0;
  const db = WikiDbWriter.create(dir);
  const params = { generator: "allpages", gapnamespace: "0", gapfilterredir: "nonredirects", gaplimit: "50", ...PAGE_PROPS };
  progress({ mode: "full", phase: "Downloading pages", done: 0 });
  try {
    for await (const pages of queryPages(params)) {
      for (const page of pages) {
        seen++;
        const entry = await writePage(dir, page, taken, db);
        if (entry) entries.set(entry.title, entry);
      }
      progress({ mode: "full", phase: `Downloading pages (kept ${entries.size})`, done: seen });
    }
  } catch (err) {
    db.abort();
    throw err;
  }

  progress({ mode: "full", phase: "Building the database", done: seen });
  db.close();
  await saveIndex(dir, entries, started);
  progress({ mode: "full", phase: "Swapping in the new copy", done: seen });
  await rm(WIKI_DIR, { recursive: true, force: true });
  // Windows refuses to rename a folder something has open (a terminal, antivirus); wait and retry.
  for (let attempt = 1; ; attempt++) {
    try {
      await rename(dir, WIKI_DIR);
      break;
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code !== "EBUSY" && (err as NodeJS.ErrnoException).code !== "EPERM") throw err;
      if (attempt === 10) throw new Error(`Couldn't rename ${dir} to ${WIKI_DIR}: is a terminal or program using that folder? Close it and rename it yourself.`);
      await sleep(3000);
    }
  }
  return { mode: "full", pages: entries.size };
}

async function incrementalSync(index: WikiIndex, progress: (p: SyncProgress) => void): Promise<SyncResult> {
  const started = new Date().toISOString();
  progress({ mode: "incremental", phase: "Checking what changed", done: 0 });
  // Always ask the wiki again (maxAge 0); only changes since the last check are fetched.
  const { changes } = await changesSince(index, 0);

  const entries = new Map(index.pages.map((e) => [e.title, e]));
  const taken = new Set(index.pages.map((e) => e.path.toLowerCase()));
  // Pages the mirror already has at their newest revision are skipped.
  const titles = [...changes].filter(([title, change]) => isPending(change, entries.get(title))).map(([title]) => title);

  const db = WikiDbWriter.open(WIKI_DIR);
  const drop = async (title: string) => {
    db.remove(title);
    const old = entries.get(title);
    if (!old) return;
    await rm(path.join(WIKI_DIR, old.path), { force: true });
    taken.delete(old.path.toLowerCase());
    entries.delete(title);
  };

  progress({ mode: "incremental", phase: "Updating pages", done: 0, total: titles.length });
  try {
    for (let i = 0; i < titles.length; i += 50) {
      const batch = titles.slice(i, i + 50);
      // redirects=1 swaps each redirect for the page it points to, so a new alias refreshes that page.
      const returned = new Set<string>();
      for await (const pages of queryPages({ titles: batch.join("|"), redirects: "1", ...PAGE_PROPS })) {
        for (const page of pages) {
          returned.add(page.title);
          // Rewrite from scratch: the page may have moved folder or been deleted.
          await drop(page.title);
          const entry = await writePage(WIKI_DIR, page, taken, db);
          if (entry) entries.set(entry.title, entry);
        }
      }
      // A mirrored page that came back as something else has become a redirect.
      for (const title of batch) if (!returned.has(title)) await drop(title);
      progress({ mode: "incremental", phase: "Updating pages", done: Math.min(i + 50, titles.length), total: titles.length });
    }
  } catch (err) {
    db.abort();
    throw err;
  }

  db.close();
  await saveIndex(WIKI_DIR, entries, started);
  return { mode: "incremental", pages: entries.size, fetched: titles.length };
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

/** Brings the mirror up to date: incrementally when it can, otherwise (or with full) from scratch. */
export async function syncWiki(opts: { full?: boolean; onProgress?: (p: SyncProgress) => void } = {}): Promise<SyncResult> {
  const progress = opts.onProgress ?? (() => {});
  const unlock = await lock();
  try {
    const index = await readIndex();
    // A mirror without a database, or with one from an older version of this app, needs a full sync to build it.
    if (index && !opts.full && !needsFullSync(index) && dbIsCurrent()) return await incrementalSync(index, progress);
    return await fullSync(progress);
  } finally {
    await unlock();
  }
}
