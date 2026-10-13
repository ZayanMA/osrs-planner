import { existsSync, statSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { DatabaseSync } from "node:sqlite";
import path from "node:path";
import { dbPath } from "./db.js";
import { INDEX_FILE, WIKI_DIR, type IndexEntry, type WikiIndex } from "./mirror.js";
import { noticeSections, outOfDateSections, ownText, sectionsOf, type Section } from "./sections.js";
import { OUT_OF_DATE } from "./wikitext.js";

/** Reading the local mirror made by `npm run wiki:sync`. */

const MAX_READ_CHARS = 14_000;
/** What reading sections returns at most, shared between them: enough for a few, not a whole page. */
const MAX_SECTIONS_CHARS = 8_000;
/** Pages up to this long are read whole; longer ones return their intro and outline unless asked for more. */
const SHORT_PAGE_CHARS = 6_000;
const INTRO_CHARS = 1_500;
const indexPath = path.join(WIKI_DIR, INDEX_FILE);

interface Loaded {
  mtime: number;
  index: WikiIndex;
  byKey: Map<string, IndexEntry>;
  /** Word -> pages whose title, aliases, categories, infobox type or summary contain it. */
  words: Map<string, Set<IndexEntry>>;
}

let loaded: Loaded | undefined;

export function mirrorAvailable(): boolean {
  return existsSync(indexPath);
}

const key = (s: string) => s.trim().toLowerCase().replace(/_/g, " ");

const STOP_WORDS = new Set(["the", "of", "a", "an", "and", "or", "for", "to", "in", "on", "is", "what", "how", "best", "with"]);

/** Lowercase words, plus each plural's singular, so "rings" finds "Ring slot items". */
function tokens(text: string): string[] {
  const out: string[] = [];
  for (const w of text.toLowerCase().replace(/['’]/g, "").split(/[^a-z0-9]+/)) {
    if (w.length < 2 || STOP_WORDS.has(w)) continue;
    out.push(w);
    if (w.length > 3 && w.endsWith("s")) out.push(w.slice(0, -1));
  }
  return out;
}

/** The index, reloaded whenever a sync rewrites it. */
async function load(): Promise<Loaded> {
  const mtime = statSync(indexPath).mtimeMs;
  if (loaded?.mtime === mtime) return loaded;
  const index = JSON.parse(await readFile(indexPath, "utf8")) as WikiIndex;
  const byKey = new Map<string, IndexEntry>();
  for (const page of index.pages) for (const k of page.aliases) byKey.set(key(k), page);
  // Real titles and paths win over aliases that happen to match them.
  for (const page of index.pages) {
    // A quest's folder and the paths quest pages and quick guides had before they got one: "quests/Dragon Slayer I",
    // "guides/quick-guides/Dragon Slayer I". Set first, so a page whose path is one of these keeps it.
    const inFolder = /^quests\/([^/]+)\/(overview|guide)\.md$/.exec(page.path);
    if (inFolder) {
      byKey.set(key(`${page.folder}/${inFolder[1]}`), page);
      if (inFolder[2] === "overview") byKey.set(key(`quests/${inFolder[1]}`), page);
    }
  }
  for (const page of index.pages) {
    byKey.set(key(page.title), page);
    byKey.set(key(page.path), page);
  }
  const words = new Map<string, Set<IndexEntry>>();
  for (const page of index.pages) {
    const text = [page.title, ...page.aliases, ...(page.categories ?? []), page.infobox ?? "", page.folder, page.summary].join(" ");
    for (const w of tokens(text)) {
      if (!words.has(w)) words.set(w, new Set());
      words.get(w)!.add(page);
    }
  }
  loaded = { mtime, index, byKey, words };
  return loaded;
}

/** The "---" block at the top of a page. */
const headerOf = (text: string) => text.slice(0, Math.max(text.indexOf("\n---", 3), 0) + 4);

/** The mirror's index, cached until a sync rewrites it; null if there's no mirror yet. */
export async function mirrorIndex(): Promise<WikiIndex | null> {
  return mirrorAvailable() ? (await load()).index : null;
}

/** Pages whose text has every word of the query, best first, from the full-text index of sections in wiki.db. */
function textMatches(query: string, limit: number): string[] {
  // The index stems words itself, so no singulars here. Quoted, so the full-text query syntax can't trip on them.
  const words = query.toLowerCase().replace(/['’"]/g, "").split(/[^a-z0-9]+/).filter((w) => w.length > 1 && !STOP_WORDS.has(w));
  const match = [...new Set(words)].map((w) => `"${w}"`).join(" ");
  if (!match || !existsSync(dbPath())) return [];
  const db = new DatabaseSync(dbPath(), { readOnly: true });
  try {
    // Words in a page's title count for more than in its headings, and both more than in its text. bm25()
    // can't be used in an aggregate, so the best sections are picked first, then grouped by page.
    const rows = db.prepare(`
      SELECT title FROM (SELECT title, bm25(sections_fts, 10, 3, 1) AS score FROM sections_fts WHERE sections_fts MATCH ? ORDER BY score LIMIT 200)
      GROUP BY title ORDER BY min(score) LIMIT ?`).all(match, limit) as { title: string }[];
    return rows.map((r) => r.title);
  } catch {
    return [];
  } finally {
    db.close();
  }
}

/**
 * The pages closest to a page name that matched no title or alias, for wiki_read to suggest. Ranks pages
 * by how well their title and aliases match, then by the words in their categories, infobox type and
 * summary. Only searches the pages' text when that finds next to nothing.
 */
async function closestTitles(query: string, limit = 5): Promise<{ title: string; path: string }[]> {
  const { index, byKey, words: wordIndex } = await load();
  const q = key(query);
  const words = [...new Set(tokens(q))];

  const scores = new Map<IndexEntry, number>();
  const add = (p: IndexEntry, n: number) => scores.set(p, (scores.get(p) ?? 0) + n);
  for (const p of index.pages) {
    const title = key(p.title);
    if (title.startsWith(q)) add(p, 300);
    else if (title.includes(q)) add(p, 200);
    else if (p.aliases.some((a) => key(a).includes(q))) add(p, 100);
    const inTitle = words.filter((w) => title.includes(w)).length;
    if (inTitle) add(p, inTitle === words.length ? 100 : 25 * inTitle);
  }
  // Keyword hits: a weaker signal, and only once at least half the query's words match.
  const hits = new Map<IndexEntry, number>();
  for (const w of words) for (const p of wordIndex.get(w) ?? []) hits.set(p, (hits.get(p) ?? 0) + 1);
  for (const [p, n] of hits) if (n * 2 >= words.length) add(p, 5 * n + (n === words.length ? 10 : 0));

  if (scores.size < 3) {
    textMatches(q, 30).forEach((title, i) => {
      const p = byKey.get(key(title));
      if (p) add(p, 50 - i);
    });
  }

  return [...scores]
    .sort((a, b) => b[1] - a[1] || a[0].title.length - b[0].title.length)
    .slice(0, limit)
    .map(([p]) => ({ title: p.title, path: p.path }));
}

/** A title, alias or path; tolerates a missing ".md" and wrong or made-up folders like "Quests/Dragon Slayer I". */
function resolve(byKey: Map<string, IndexEntry>, page: string): IndexEntry | undefined {
  const bare = page.trim().replace(/\.md$/i, "");
  const parts = bare.split("/");
  const tries = [page, `${bare}.md`, bare, ...parts.slice(1).map((_, i) => parts.slice(i + 1).join("/"))];
  for (const t of tries) {
    const entry = byKey.get(key(t));
    if (entry) return entry;
  }
  return undefined;
}

/** The mirror's entry for a title, alias or path, as wiki_read finds it; undefined if there's no mirror or no such page. */
export async function findPage(page: string): Promise<IndexEntry | undefined> {
  return mirrorAvailable() ? resolve((await load()).byKey, page) : undefined;
}

/** "2,140" -> "2.1k", for the outline. */
const size = (n: number) => (n < 1000 ? String(n) : `${(n / 1000).toFixed(1)}k`);

/**
 * The out-of-date notice on the introduction or a section above s, which reading s alone wouldn't show
 * (one in s or its subsections is in its text already), or undefined.
 */
function inheritedNotice(text: string, sections: Section[], s: Section): string | undefined {
  const n = noticeSections(text, sections).find((n) => n.start < s.start && (n.index === 0 || s.start < n.end));
  return n && new RegExp(`^${OUT_OF_DATE}.*$`, "m").exec(ownText(text, n))?.[0];
}

export interface ReadOptions {
  /** A section number or heading, or several; 0 is the introduction. */
  section?: string | number | (string | number)[];
  /** The whole page, however long. */
  full?: boolean;
  headerOnly?: boolean;
}

export async function readWiki(page: string, { section, full, headerOnly }: ReadOptions = {}) {
  const { byKey } = await load();
  const entry = resolve(byKey, page);
  if (!entry) {
    const guess = page.replace(/\.md$/i, "").split("/").pop()!;
    return { found: false as const, page, suggestions: await closestTitles(guess) };
  }
  const text = await readFile(path.join(WIKI_DIR, entry.path), "utf8");
  const sections = sectionsOf(text);
  const stale = outOfDateSections(text, sections);
  // Each heading with the size of what reading it returns, subsections included.
  const outline = sections.slice(1).map((s) => `${s.index}: ${"  ".repeat(s.level - 2)}${s.heading} (${size(s.end - s.start)}${stale.has(s.index) ? ", out of date" : ""})`);
  const redirectedFrom = key(page) === key(entry.title) || key(page) === key(entry.path) ? undefined : page;
  const { title, url } = entry;
  const header = headerOf(text);

  if (headerOnly) return { found: true as const, title, url, redirectedFrom, header, sections: outline, length: text.length };

  const wanted = (Array.isArray(section) ? section : [section]).filter((s) => s !== undefined && s !== "");
  if (wanted.length) {
    const found: Section[] = [];
    const missing: string[] = [];
    for (const want of wanted) {
      const w = String(want).toLowerCase().trim();
      const s = sections.find((x) => String(x.index) === w) ?? sections.find((x) => x.heading.toLowerCase() === w)
        ?? sections.find((x) => x.heading.toLowerCase().includes(w)) ?? sections.find((x) => x.path.toLowerCase().includes(w));
      if (s) found.push(s);
      else missing.push(String(want));
    }
    // A section's text includes its subsections, so asking for both returns it once.
    const parts = found
      .filter((s, i) => !found.some((o, j) => (o.start < s.start || (o.start === s.start && j < i)) && o.end >= s.end))
      .map((s) => ({ section: s.path || s.heading, content: text.slice(s.start, s.end).trim(), outOfDate: inheritedNotice(text, sections, s) }));
    if (!parts.length) return { found: true as const, title, url, error: `No section ${missing.map((m) => `"${m}"`).join(", ")}.`, sections: outline };
    // Share the limit between the sections asked for.
    const each = Math.floor(MAX_SECTIONS_CHARS / parts.length);
    const truncated = parts.some((p) => p.content.length > each);
    return {
      found: true as const, title, url, redirectedFrom,
      ...(missing.length ? { notFound: missing } : {}),
      truncated,
      ...(truncated ? { note: "Cut to fit. If you need the rest, read fewer sections at once, or their subsections (see the outline)." } : {}),
      parts: parts.map((p) => ({ section: p.section, ...(p.outOfDate ? { outOfDate: p.outOfDate } : {}), content: p.content.slice(0, each) })),
    };
  }

  // Short pages come whole; there's nothing to save by reading them a section at a time.
  if (full || text.length <= SHORT_PAGE_CHARS) {
    return {
      found: true as const, title, url, redirectedFrom,
      ...(text.length > SHORT_PAGE_CHARS ? { sections: outline } : {}),
      truncated: text.length > MAX_READ_CHARS,
      content: text.slice(0, MAX_READ_CHARS),
    };
  }
  const intro = text.slice(sections[0].start, sections[0].end).trim();
  return {
    found: true as const, title, url, redirectedFrom, header,
    intro: intro.length > INTRO_CHARS ? `${intro.slice(0, INTRO_CHARS)}…` : intro,
    sections: outline,
    length: text.length,
    note: "This is the page's introduction and outline. Read the sections you need with section (a number, heading, or list of them), or the whole page with full: true.",
  };
}
