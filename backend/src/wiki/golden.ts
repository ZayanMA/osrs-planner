/**
 * Dumps, for every page of a wiki copy, its raw wikitext (and the other API fields a sync reads)
 * together with what the current TS parsers produce for it: wikitext.ts's convertWikitext,
 * mirror.ts's classify and pagePath, facts.ts's extractFacts, the page text written to disk and
 * what sections.ts and db.ts derive from it (sectionsOf, noticeSections, outOfDateSections,
 * guideSkill, trainingMethods, questOrder), and questGuide.ts's questSteps, walkthroughSteps and
 * questDetails — each call made with the same arguments and only where sync.ts/db.ts actually
 * make it. The planned Rust port (issue #84) checks its own output against this dump, page by
 * page, instead of trusting that a reimplementation matches by construction.
 *
 * The full dump is wiki content (CC BY-NC-SA) and must never be committed: it's written outside
 * the repo, to backend/data/golden/ (gitignored, like the rest of backend/data/) by default. A
 * small sample built from the fake wiki in fixtures.ts (the same fixtures the offline sync test,
 * test.ts, uses) is committed under golden-sample/ for CI, and is regenerated with --fake.
 *
 * Usage (from backend/):
 *   npm run wiki:golden                    fetch the WHOLE wiki (~22,400 pages; hours) into backend/data/golden/
 *   npm run wiki:golden -- --limit 30      stop after the first 30 pages seen, for a quick smoke test
 *   npm run wiki:golden -- --titles "Dragon Slayer I,Abyssal whip"   fetch just these titles (comma separated)
 *   npm run wiki:golden -- --out DIR       write somewhere other than backend/data/golden/
 *   npm run wiki:golden -- --fake          rebuild the committed CI sample from the fake wiki (no network)
 * An interrupted run can be resumed by rerunning the same command: it skips titles already on disk
 * and, in the default (--limit/whole wiki) mode, continues the wiki's own query continuation
 * rather than starting over from the first page.
 */
import { execSync } from "node:child_process";
import { createWriteStream, type WriteStream } from "node:fs";
import { mkdir, readdir, readFile, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { config } from "../config.js";
import { wikiUrl } from "../osrs/wiki.js";
import { latestRevid, queryPages, type ApiPage, type Params } from "./api.js";
import { SCHEMA_VERSION as DB_SCHEMA_VERSION } from "./db.js";
import { extractFacts, type PageFacts } from "./facts.js";
import { fixtureEntries } from "./fixtures.js";
import { classify, isQuestFolder, isQuickGuide, pagePath, QUEST_FILES_VERSION } from "./mirror.js";
import { questDetails, questSteps, walkthroughSteps, type QuestDetails, type QuestSteps } from "./questGuide.js";
import {
  guideSkill, noticeSections, outOfDateSections, ownText, questOrder, sectionsOf, trainingMethods,
  type QuestStep as OptimalQuestStep, type Section, type TrainingMethod,
} from "./sections.js";
import { convertWikitext, type ConvertedPage, type ConvertOptions } from "./wikitext.js";

/** Bumped when the shape of a GoldenRecord changes, so a consumer can tell dumps apart. */
export const GOLDEN_SCHEMA_VERSION = 1;

const QUEST_ORDER_PAGE = "Optimal quest guide";

/** The raw API fields a sync reads for one page (see sync.ts's PAGE_PROPS), unconverted. */
export interface GoldenInput {
  pageid?: number;
  revid?: number;
  wikitext?: string;
  categories: string[];
  /** Titles that redirect to this page. */
  redirects: string[];
  missing?: boolean;
  redirect?: boolean;
}

/** Every function call a sync (sync.ts, db.ts) makes on one page's content, and what it returned. */
export interface GoldenOutputs {
  convertOptions: ConvertOptions;
  convertWikitext: ConvertedPage;
  classify: string | null;
  /** Only when classify didn't return null: the folder the page is written into. */
  pagePath?: string;
  extractFacts: PageFacts;
  /** The markdown file as written to disk (header, title and body), fed to sections.ts/db.ts below. */
  pageText: string;
  sectionsOf: Section[];
  noticeSectionIndexes: number[];
  outOfDateSectionIndexes: number[];
  /** ownText(pageText, s) for each section in sectionsOf, in the same order. */
  ownText: string[];
  /** Only for pages in guides/training. */
  guideSkill?: string | null;
  trainingMethods?: TrainingMethod[];
  /** Only for the "Optimal quest guide" page itself. */
  questOrder?: OptimalQuestStep[];
  /** Only for guides/quick-guides pages. */
  questSteps?: QuestSteps;
  /** Only for quests/quests-miniquests pages. */
  walkthroughSteps?: QuestSteps | null;
  questDetails?: QuestDetails;
}

export interface GoldenRecord {
  title: string;
  input: GoldenInput;
  /** Set, with no outputs, when the page is skipped exactly as writePage skips it (see sync.ts). */
  skipped?: string;
  outputs?: GoldenOutputs;
}

export interface GoldenManifest {
  schemaVersion: number;
  /** db.ts's SCHEMA_VERSION and mirror.ts's QUEST_FILES_VERSION, so a consumer knows which sync-time
   * behaviour this dump reflects. */
  dbSchemaVersion: number;
  questFilesVersion: number;
  generatedAt: string;
  gitCommit: string | null;
  source: "wiki" | "fake";
  /** The wiki's own newest revision id when this dump started (undefined for --fake). */
  latestRevid?: number;
  args: { limit?: number; titles?: string[] };
  pages: number;
  skipped: number;
  shards: number;
}

/** Builds one page's record, mirroring exactly what writePage (sync.ts) and WikiDbWriter.write (db.ts) call. */
function buildRecord(page: ApiPage): GoldenRecord {
  const input: GoldenInput = {
    pageid: page.pageid,
    revid: page.revisions?.[0]?.revid,
    wikitext: page.revisions?.[0]?.slots.main.content,
    categories: (page.categories ?? []).map((c) => c.title),
    redirects: (page.redirects ?? []).map((r) => r.title),
    missing: page.missing,
    redirect: page.redirect,
  };
  const rev = page.revisions?.[0];
  if (page.missing || page.redirect || !rev || page.pageid === undefined) {
    return { title: page.title, input, skipped: page.missing ? "missing" : page.redirect ? "redirect" : "no revisions" };
  }
  const categories = new Set(input.categories.map((c) => c.replace(/^Category:/, "")));
  const content = rev.slots.main.content;
  const guide = page.title.endsWith("/Quick guide");
  const convertOptions: ConvertOptions = guide ? { links: true, images: true } : {};
  const converted = convertWikitext(content, page.title, convertOptions);
  const folder = classify(page.title, categories, converted.infoboxType);
  if (!folder) {
    return { title: page.title, input, skipped: "not classified (classify returned null)", outputs: { convertOptions, convertWikitext: converted, classify: null } as GoldenOutputs };
  }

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
  const pageText = `${header}\n\n# ${page.title}\n\n${converted.markdown}\n`;

  const outputs: GoldenOutputs = {
    convertOptions,
    convertWikitext: converted,
    classify: folder,
    pagePath: pagePath(page.title, folder),
    extractFacts: extractFacts(content),
    pageText,
    sectionsOf: sectionsOf(pageText),
    noticeSectionIndexes: [],
    outOfDateSectionIndexes: [],
    ownText: [],
  };
  outputs.noticeSectionIndexes = noticeSections(pageText, outputs.sectionsOf).map((s) => s.index);
  outputs.outOfDateSectionIndexes = [...outOfDateSections(pageText, outputs.sectionsOf)].sort((a, b) => a - b);
  outputs.ownText = outputs.sectionsOf.map((s) => ownText(pageText, s));

  if (folder === "guides/training") {
    const skill = guideSkill(page.title);
    outputs.guideSkill = skill;
    if (skill) outputs.trainingMethods = trainingMethods(pageText);
  }
  if (page.title === QUEST_ORDER_PAGE) outputs.questOrder = questOrder(pageText);

  if (isQuickGuide(folder)) outputs.questSteps = questSteps(content, page.title, url);
  if (isQuestFolder(folder)) {
    outputs.questDetails = questDetails(content, page.title);
    outputs.walkthroughSteps = walkthroughSteps(content, page.title, url);
  }

  return { title: page.title, input, outputs };
}

// --- Writing shards ------------------------------------------------------------------------------

const SHARD_SIZE = 500;

class GoldenWriter {
  private dir: string;
  private shardIndex = 0;
  private linesInShard = 0;
  private stream: WriteStream | null = null;
  pages = 0;
  skipped = 0;

  constructor(dir: string, startShard: number, linesInLastShard: number) {
    this.dir = dir;
    this.shardIndex = Math.max(startShard, 0);
    this.linesInShard = linesInLastShard;
  }

  private shardPath(n: number): string {
    return path.join(this.dir, `pages-${String(n).padStart(5, "0")}.jsonl`);
  }

  private open(): WriteStream {
    if (this.stream && this.linesInShard < SHARD_SIZE) return this.stream;
    this.stream?.end();
    if (this.linesInShard >= SHARD_SIZE) {
      this.shardIndex++;
      this.linesInShard = 0;
    }
    this.stream = createWriteStream(this.shardPath(this.shardIndex), { flags: "a" });
    return this.stream;
  }

  write(record: GoldenRecord): void {
    const stream = this.open();
    stream.write(`${JSON.stringify(record)}\n`);
    this.linesInShard++;
    this.pages++;
    if (record.skipped) this.skipped++;
  }

  async close(): Promise<void> {
    await new Promise<void>((resolve) => (this.stream ? this.stream.end(resolve) : resolve()));
  }

  get shardCount(): number {
    return this.shardIndex + 1;
  }
}

/** Titles already dumped in `dir`'s shards, and where the last shard left off, for resuming. */
async function existing(dir: string): Promise<{ titles: Set<string>; shardIndex: number; linesInShard: number; pages: number; skipped: number }> {
  const titles = new Set<string>();
  let shardIndex = -1;
  let linesInShard = 0;
  let pages = 0;
  let skipped = 0;
  let files: string[] = [];
  try {
    files = (await readdir(dir)).filter((f) => /^pages-\d+\.jsonl$/.test(f)).sort();
  } catch {
    return { titles, shardIndex: 0, linesInShard: 0, pages, skipped };
  }
  for (const file of files) {
    const n = Number(/pages-(\d+)\.jsonl/.exec(file)![1]);
    const text = await readFile(path.join(dir, file), "utf8");
    const lines = text.split("\n").filter(Boolean);
    if (n >= shardIndex) {
      shardIndex = n;
      linesInShard = lines.length;
    }
    for (const line of lines) {
      const record = JSON.parse(line) as GoldenRecord;
      titles.add(record.title);
      pages++;
      if (record.skipped) skipped++;
    }
  }
  return { titles, shardIndex: Math.max(shardIndex, 0), linesInShard, pages, skipped };
}

// --- Fetching --------------------------------------------------------------------------------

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

interface Progress {
  next: Params | null;
  seen: number;
}

async function progressFile(dir: string): Promise<string> {
  return path.join(dir, "progress.json");
}

async function readProgress(dir: string): Promise<Progress | null> {
  try {
    return JSON.parse(await readFile(await progressFile(dir), "utf8")) as Progress;
  } catch {
    return null;
  }
}

async function writeProgress(dir: string, progress: Progress): Promise<void> {
  await writeFile(await progressFile(dir), JSON.stringify(progress));
}

const backendRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");

function gitCommit(): string | null {
  try {
    return execSync("git rev-parse HEAD", { cwd: backendRoot, encoding: "utf8" }).trim();
  } catch {
    return null;
  }
}

/**
 * Fetches and dumps the titles the wiki's allpages generator yields, up to `limit` pages seen
 * (undefined for all of them). The API only yields whole batches (50 pages, atomically), so a
 * limit that falls inside one is rounded up to its end rather than losing or duplicating pages
 * on a later resume: the saved continuation always picks up right after the last batch written.
 */
async function dumpAllPages(dir: string, writer: GoldenWriter, limit: number | undefined, resumeFrom: Progress | null): Promise<void> {
  const params = { generator: "allpages", gapnamespace: "0", gapfilterredir: "nonredirects", gaplimit: "50", ...PAGE_PROPS };
  let seen = resumeFrom?.seen ?? 0;
  let batches = 0;
  let exhausted = false;
  for await (const { pages, next } of queryPages(params, resumeFrom?.next ?? {})) {
    for (const page of pages) {
      seen++;
      writer.write(buildRecord(page));
    }
    process.stdout.write(`\rFetched ${seen}${limit !== undefined ? `/${limit}` : ""} pages…`);
    batches++;
    if (!next) {
      exhausted = true;
      break;
    }
    if (limit !== undefined && seen >= limit) {
      // Save the continuation for *after* this batch, so a later run (same or larger limit) picks
      // up here instead of re-fetching (and re-writing) the pages just dumped.
      await writeProgress(dir, { next, seen });
      break;
    }
    if (batches % 10 === 0) await writeProgress(dir, { next, seen });
  }
  if (exhausted) await rm(await progressFile(dir), { force: true });
  process.stdout.write("\n");
}

/** Fetches and dumps exactly the given titles, 50 at a time (as refetch does in sync.ts), skipping titles already dumped. */
async function dumpTitles(writer: GoldenWriter, titles: string[], already: Set<string>): Promise<void> {
  const todo = titles.filter((t) => !already.has(t));
  for (let i = 0; i < todo.length; i += 50) {
    const batch = todo.slice(i, i + 50);
    const fetched: ApiPage[] = [];
    for await (const { pages } of queryPages({ titles: batch.join("|"), redirects: "1", ...PAGE_PROPS })) fetched.push(...pages);
    for (const page of fetched) writer.write(buildRecord(page));
    process.stdout.write(`\rFetched ${Math.min(i + 50, todo.length)}/${todo.length} requested titles…`);
  }
  process.stdout.write("\n");
}

// --- Fake wiki (--fake) ------------------------------------------------------------------------

/** The fixtures from fixtures.ts, as ApiPage records (no network): what the fake wiki would answer. */
function fakePages(): ApiPage[] {
  let pageid = 1;
  let revid = 1000;
  const pages = new Map<string, { pageid: number; revid: number; content: string; categories: string[] }>();
  const redirectsTo = new Map<string, string[]>();
  for (const e of fixtureEntries()) {
    if (e.type === "page") pages.set(e.title, { pageid: pageid++, revid: revid++, content: e.content, categories: e.categories });
    else if (e.type === "redirect") redirectsTo.set(e.target, [...(redirectsTo.get(e.target) ?? []), e.title]);
    // "file" entries (uploaded images) aren't pages; the dump has nothing to do with them.
  }
  return [...pages].map(([title, p]) => ({
    pageid: p.pageid,
    title,
    revisions: [{ revid: p.revid, slots: { main: { content: p.content } } }],
    ...(p.categories.length ? { categories: p.categories.map((c) => ({ title: `Category:${c}` })) } : {}),
    ...(redirectsTo.has(title) ? { redirects: redirectsTo.get(title)!.map((t) => ({ title: t })) } : {}),
  }));
}

// --- CLI ---------------------------------------------------------------------------------------

function parseArgs(argv: string[]) {
  const get = (flag: string) => {
    const i = argv.indexOf(flag);
    return i === -1 ? undefined : argv[i + 1];
  };
  const limitStr = get("--limit");
  return {
    limit: limitStr !== undefined ? Number(limitStr) : undefined,
    titles: get("--titles")?.split(",").map((t) => t.trim()).filter(Boolean),
    out: get("--out"),
    fake: argv.includes("--fake"),
  };
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  const dir = opts.out ?? (opts.fake ? path.resolve("src/wiki/golden-sample") : path.join(config.dataDir, "golden"));
  await mkdir(dir, { recursive: true });

  if (opts.fake) {
    // Deterministic and small: always rebuilt from scratch, not resumed.
    for (const f of await readdir(dir).catch(() => [] as string[])) if (/^pages-\d+\.jsonl$|^progress\.json$/.test(f)) await rm(path.join(dir, f), { force: true });
    const writer = new GoldenWriter(dir, 0, 0);
    for (const page of fakePages()) writer.write(buildRecord(page));
    await writer.close();
    const manifest: GoldenManifest = {
      schemaVersion: GOLDEN_SCHEMA_VERSION, dbSchemaVersion: DB_SCHEMA_VERSION, questFilesVersion: QUEST_FILES_VERSION,
      generatedAt: new Date().toISOString(), gitCommit: gitCommit(), source: "fake",
      args: {}, pages: writer.pages, skipped: writer.skipped, shards: writer.shardCount,
    };
    await writeFile(path.join(dir, "manifest.json"), JSON.stringify(manifest, null, 2));
    console.log(`Wrote ${writer.pages} fake-wiki pages (${writer.skipped} skipped) to ${dir} in ${writer.shardCount} shard(s).`);
    return;
  }

  const latest = await latestRevid().catch(() => undefined);

  const prior = await existing(dir);
  const writer = new GoldenWriter(dir, prior.shardIndex, prior.linesInShard);
  writer.pages = prior.pages;
  writer.skipped = prior.skipped;

  if (opts.titles) {
    await dumpTitles(writer, opts.titles, prior.titles);
  } else {
    await dumpAllPages(dir, writer, opts.limit, await readProgress(dir));
  }
  await writer.close();

  const manifest: GoldenManifest = {
    schemaVersion: GOLDEN_SCHEMA_VERSION, dbSchemaVersion: DB_SCHEMA_VERSION, questFilesVersion: QUEST_FILES_VERSION,
    generatedAt: new Date().toISOString(), gitCommit: gitCommit(), source: "wiki", latestRevid: latest,
    args: { limit: opts.limit, titles: opts.titles }, pages: writer.pages, skipped: writer.skipped, shards: writer.shardCount,
  };
  await writeFile(path.join(dir, "manifest.json"), JSON.stringify(manifest, null, 2));
  console.log(`Wrote ${writer.pages} pages (${writer.skipped} skipped) to ${dir} in ${writer.shardCount} shard(s).`);
}

main().catch((err) => {
  console.error(err instanceof Error ? err.message : err);
  process.exit(1);
});
