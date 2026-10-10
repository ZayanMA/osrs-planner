/**
 * Mirrors the gameplay parts of the OSRS Wiki into backend/data/wiki as markdown files
 * in topic folders, plus an index of titles, aliases and summaries.
 *
 *   npm run wiki:sync            first run downloads everything; later runs fetch only what changed
 *   npm run wiki:sync -- --full  re-download everything
 *
 * Requests go one at a time with the app's User-Agent, as the wiki asks of API users.
 */
import { existsSync } from "node:fs";
import { mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { config } from "../config.js";
import { wikiUrl } from "../osrs/wiki.js";
import { classify, fileName, FOLDERS, INDEX_FILE, WIKI_DIR, type IndexEntry, type WikiIndex } from "./mirror.js";
import { convertWikitext } from "./wikitext.js";

const API = "https://oldschool.runescape.wiki/api.php";
/** Recent changes only go back so far; older mirrors get a full re-download. */
const INCREMENTAL_MAX_AGE_DAYS = 25;

interface ApiPage {
  pageid?: number;
  title: string;
  missing?: boolean;
  redirect?: boolean;
  revisions?: { revid: number; slots: { main: { content: string } } }[];
  categories?: { title: string }[];
  /** Titles that redirect to this page. */
  redirects?: { title: string }[];
}

type Params = Record<string, string>;

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function api<T>(params: Params): Promise<T> {
  const url = `${API}?${new URLSearchParams({ action: "query", format: "json", formatversion: "2", maxlag: "5", ...params })}`;
  for (let attempt = 0; ; attempt++) {
    const res = await fetch(url, { headers: { "User-Agent": config.userAgent } });
    const retryable = res.status === 429 || res.status >= 500;
    if (res.ok) {
      const body = (await res.json()) as T & { error?: { code: string; info: string } };
      if (body.error?.code === "maxlag" && attempt < 6) {
        await sleep(5000);
        continue;
      }
      if (body.error) throw new Error(`Wiki API: ${body.error.info}`);
      return body;
    }
    if (!retryable || attempt >= 5) throw new Error(`Wiki API returned HTTP ${res.status}`);
    await sleep(Number(res.headers.get("retry-after")) * 1000 || 2000 * 2 ** attempt);
  }
}

/**
 * Runs a query and all its continuations, yielding each complete batch of pages.
 * A batch can span several responses when one page's categories spill over.
 */
async function* queryPages(params: Params): AsyncGenerator<ApiPage[]> {
  let cont: Params = {};
  let batch = new Map<number | string, ApiPage>();
  for (;;) {
    const res = await api<{ query?: { pages?: ApiPage[] }; continue?: Params; batchcomplete?: boolean }>({ ...params, ...cont });
    for (const page of res.query?.pages ?? []) {
      const key = page.pageid ?? page.title;
      const seen = batch.get(key);
      if (!seen) batch.set(key, page);
      else {
        seen.categories = [...(seen.categories ?? []), ...(page.categories ?? [])];
        seen.redirects = [...(seen.redirects ?? []), ...(page.redirects ?? [])];
        seen.revisions ??= page.revisions;
      }
    }
    if (res.batchcomplete) {
      yield [...batch.values()];
      batch = new Map();
    }
    if (!res.continue) break;
    cont = res.continue;
    await sleep(150);
  }
  if (batch.size) yield [...batch.values()];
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

/** Writes one page if it belongs in the mirror; returns its index entry, or null if skipped. */
async function writePage(dir: string, page: ApiPage, taken: Set<string>): Promise<IndexEntry | null> {
  const rev = page.revisions?.[0];
  if (page.missing || page.redirect || !rev || page.pageid === undefined) return null;
  const categories = new Set((page.categories ?? []).map((c) => c.title.replace(/^Category:/, "")));
  const converted = convertWikitext(rev.slots.main.content);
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
  return { title: page.title, path: file, folder, url, summary: converted.summary, aliases: (page.redirects ?? []).map((r) => r.title), revid: rev.revid };
}

async function loadIndex(): Promise<WikiIndex | null> {
  try {
    return JSON.parse(await readFile(path.join(WIKI_DIR, INDEX_FILE), "utf8")) as WikiIndex;
  } catch {
    return null;
  }
}

async function saveIndex(dir: string, entries: Map<string, IndexEntry>, syncedAt: string): Promise<void> {
  const index: WikiIndex = { syncedAt, pages: [...entries.values()].sort((a, b) => a.path.localeCompare(b.path)) };
  await writeFile(path.join(dir, INDEX_FILE), JSON.stringify(index));
}

function report(entries: Map<string, IndexEntry>) {
  const counts = new Map<string, number>();
  for (const e of entries.values()) counts.set(e.folder, (counts.get(e.folder) ?? 0) + 1);
  for (const folder of Object.keys(FOLDERS)) console.log(`  ${folder.padEnd(22)} ${counts.get(folder) ?? 0}`);
}

async function fullSync(): Promise<void> {
  const started = new Date().toISOString();
  // Build into a fresh folder and swap it in at the end, so a failed run leaves the old mirror intact.
  const dir = `${WIKI_DIR}.new`;
  await rm(dir, { recursive: true, force: true });
  await mkdir(dir, { recursive: true });

  const entries = new Map<string, IndexEntry>();
  const taken = new Set<string>();
  let seen = 0;
  const params = { generator: "allpages", gapnamespace: "0", gapfilterredir: "nonredirects", gaplimit: "50", ...PAGE_PROPS };
  for await (const pages of queryPages(params)) {
    for (const page of pages) {
      seen++;
      const entry = await writePage(dir, page, taken);
      if (entry) entries.set(entry.title, entry);
    }
    process.stdout.write(`\rRead ${seen} pages, kept ${entries.size}…`);
  }
  console.log();

  await saveIndex(dir, entries, started);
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
  console.log(`Mirrored ${entries.size} pages into ${WIKI_DIR}:`);
  report(entries);
}

async function incrementalSync(index: WikiIndex): Promise<void> {
  const started = new Date().toISOString();
  const changed = new Set<string>();
  let cont: Params = {};
  for (;;) {
    const res = await api<{ query: { recentchanges: { title: string; logparams?: { target_title?: string } }[] }; continue?: Params }>({
      list: "recentchanges", rcnamespace: "0", rcend: index.syncedAt, rcprop: "title|loginfo", rctype: "edit|new|log", rclimit: "max", ...cont,
    });
    for (const rc of res.query.recentchanges) {
      changed.add(rc.title);
      if (rc.logparams?.target_title) changed.add(rc.logparams.target_title);
    }
    if (!res.continue) break;
    cont = res.continue;
    await sleep(150);
  }
  console.log(`${changed.size} pages changed since ${index.syncedAt}.`);

  const entries = new Map(index.pages.map((e) => [e.title, e]));
  const taken = new Set(index.pages.map((e) => e.path.toLowerCase()));
  const titles = [...changed];
  for (let i = 0; i < titles.length; i += 50) {
    const batch = titles.slice(i, i + 50);
    const drop = async (title: string) => {
      const old = entries.get(title);
      if (!old) return;
      await rm(path.join(WIKI_DIR, old.path), { force: true });
      taken.delete(old.path.toLowerCase());
      entries.delete(title);
    };
    // redirects=1 swaps each redirect for the page it points to, so a new alias refreshes that page.
    const returned = new Set<string>();
    for await (const pages of queryPages({ titles: batch.join("|"), redirects: "1", ...PAGE_PROPS })) {
      for (const page of pages) {
        returned.add(page.title);
        // Rewrite from scratch: the page may have moved folder or been deleted.
        await drop(page.title);
        const entry = await writePage(WIKI_DIR, page, taken);
        if (entry) entries.set(entry.title, entry);
      }
    }
    // A mirrored page that came back as something else has become a redirect.
    for (const title of batch) if (!returned.has(title)) await drop(title);
    process.stdout.write(`\rUpdated ${Math.min(i + 50, titles.length)}/${titles.length}…`);
  }
  if (titles.length) console.log();

  await saveIndex(WIKI_DIR, entries, started);
  console.log(`Mirror now has ${entries.size} pages.`);
}

async function main() {
  const index = existsSync(path.join(WIKI_DIR, INDEX_FILE)) ? await loadIndex() : null;
  const ageDays = index ? (Date.now() - Date.parse(index.syncedAt)) / 86_400_000 : Infinity;
  if (index && !process.argv.includes("--full") && ageDays < INCREMENTAL_MAX_AGE_DAYS) await incrementalSync(index);
  else await fullSync();
}

main().catch((err) => {
  console.error(err instanceof Error ? err.message : err);
  process.exit(1);
});
