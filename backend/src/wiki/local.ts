import { existsSync, statSync } from "node:fs";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { folderCounts, FOLDERS, INDEX_FILE, PARENT_FOLDERS, WIKI_DIR, type IndexEntry, type WikiIndex } from "./mirror.js";
import { sectionsOf, type Section } from "./sections.js";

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
  texts?: Map<string, string>;
  headers?: Map<string, Map<string, string>>;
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

/** Every page's text, read once and kept in memory for searching. */
async function texts(): Promise<Map<string, string>> {
  const l = await load();
  if (!l.texts) {
    const map = new Map<string, string>();
    // In batches: opening ~20k files at once hits the OS limit on open files.
    for (let i = 0; i < l.index.pages.length; i += 64) {
      const batch = l.index.pages.slice(i, i + 64);
      await Promise.all(batch.map(async (p) => map.set(p.path, await readFile(path.join(WIKI_DIR, p.path), "utf8"))));
    }
    l.texts = map;
  }
  return l.texts;
}

/** The "---" block at the top of a page. */
const headerOf = (text: string) => text.slice(0, Math.max(text.indexOf("\n---", 3), 0) + 4);

/** Every page's header fields (infobox fields plus title, url, categories, infobox), parsed once. */
async function headers(): Promise<Map<string, Map<string, string>>> {
  const l = await load();
  if (!l.headers) {
    const all = await texts();
    const map = new Map<string, Map<string, string>>();
    for (const [p, text] of all) {
      const fields = new Map<string, string>();
      for (const line of headerOf(text).split("\n")) {
        const i = line.indexOf(": ");
        if (i > 0) fields.set(line.slice(0, i).toLowerCase(), line.slice(i + 2));
      }
      map.set(p, fields);
    }
    l.headers = map;
  }
  return l.headers;
}

/** The mirror's index, cached until a sync rewrites it; null if there's no mirror yet. */
export async function mirrorIndex(): Promise<WikiIndex | null> {
  return mirrorAvailable() ? (await load()).index : null;
}

const brief = (p: IndexEntry) => ({ title: p.title, path: p.path, summary: p.summary, url: p.url });

const inFolder = (p: IndexEntry, folder?: string) => {
  const f = folder?.replace(/\/$/, "");
  return !f || p.folder === f || p.folder.startsWith(`${f}/`);
};

export async function listWiki(folder?: string, offset = 0) {
  const { index } = await load();
  const counts = folderCounts(index.pages);
  const describe = (name: string) => FOLDERS[name] ?? PARENT_FOLDERS[name] ?? "";
  if (!folder) {
    // Every folder, parents first, with the pages beneath each.
    const names = [...new Set([...Object.keys(PARENT_FOLDERS), ...Object.keys(FOLDERS), ...counts.keys()])].sort();
    return {
      syncedAt: index.syncedAt,
      folders: names.filter((n) => counts.get(n)).map((name) => ({ folder: name, holds: describe(name), pages: counts.get(name) })),
    };
  }
  const f = folder.replace(/\/$/, "");
  const subfolders = [...counts.keys()]
    .filter((n) => n.startsWith(`${f}/`) && !n.slice(f.length + 1).includes("/"))
    .map((name) => ({ folder: name, holds: describe(name), pages: counts.get(name) }));
  const pages = index.pages.filter((p) => p.folder === f).map((p) => p.title);
  const limit = 300;
  return {
    folder: f,
    ...(subfolders.length ? { subfolders } : {}),
    total: pages.length,
    offset,
    titles: pages.slice(offset, offset + limit),
    more: offset + limit < pages.length,
  };
}

/**
 * Ranks pages by how well their title and aliases match the query, then by the words in their
 * categories, infobox type and summary. Only scans the full text when that finds next to nothing.
 */
export async function findWiki(query: string, folder?: string, limit = 10) {
  const { index, byKey, words: wordIndex } = await load();
  const q = key(query);
  const words = [...new Set(tokens(q))];
  const exact = byKey.get(q);

  const scores = new Map<IndexEntry, number>();
  const add = (p: IndexEntry, n: number) => scores.set(p, (scores.get(p) ?? 0) + n);
  for (const p of index.pages) {
    if (!inFolder(p, folder)) continue;
    const title = key(p.title);
    if (p === exact) add(p, 1000);
    if (title.startsWith(q)) add(p, 300);
    else if (title.includes(q)) add(p, 200);
    else if (p.aliases.some((a) => key(a).includes(q))) add(p, 100);
    const inTitle = words.filter((w) => title.includes(w)).length;
    if (inTitle) add(p, inTitle === words.length ? 100 : 25 * inTitle);
  }
  // Keyword hits: a weaker signal, and only once at least half the query's words match.
  const hits = new Map<IndexEntry, number>();
  for (const w of words) for (const p of wordIndex.get(w) ?? []) if (inFolder(p, folder)) hits.set(p, (hits.get(p) ?? 0) + 1);
  for (const [p, n] of hits) if (n * 2 >= words.length) add(p, 5 * n + (n === words.length ? 10 : 0));

  if (scores.size < 3 && words.length) {
    const all = await texts();
    for (const p of index.pages) {
      if (!inFolder(p, folder)) continue;
      const text = all.get(p.path)!.toLowerCase();
      let count = 0;
      for (const w of words) {
        let n = 0;
        for (let i = text.indexOf(w); i !== -1 && n < 25; i = text.indexOf(w, i + w.length)) n++;
        if (n === 0) {
          count = 0;
          break;
        }
        count += n;
      }
      // Every word appears in the text, scaled by how often.
      if (count) add(p, 20 + Math.min(count, 60));
    }
  }

  const ranked = [...scores].sort((a, b) => b[1] - a[1] || a[0].title.length - b[0].title.length).slice(0, limit);
  return { query, results: ranked.map(([p]) => ({ ...brief(p), folder: p.folder })) };
}

/** "Yes" matches values containing yes; ">100", ">=100", "<50", "<=50" compare any number in the value; "=x" is exact. */
function fieldMatches(actual: string | undefined, want: string): boolean {
  if (actual === undefined) return false;
  const m = /^(>=|<=|>|<|=)\s*(.*)$/.exec(want.trim());
  if (m && m[1] !== "=") {
    const limit = Number(m[2].replace(/,/g, ""));
    const nums = (actual.match(/-?\d[\d,]*(?:\.\d+)?/g) ?? []).map((n) => Number(n.replace(/,/g, "")));
    return nums.some((n) => (m[1] === ">" ? n > limit : m[1] === ">=" ? n >= limit : m[1] === "<" ? n < limit : n <= limit));
  }
  if (m) return actual.trim().toLowerCase() === m[2].trim().toLowerCase();
  return actual.toLowerCase().includes(want.toLowerCase());
}

export interface GrepOptions {
  pattern?: string;
  folder?: string;
  /** Header fields the page must have, e.g. { members: "Yes", combat: ">100" }. */
  fields?: Record<string, string>;
  category?: string;
  limit?: number;
}

/** Default limits: lines for a pattern search, pages for a filter-only one (each a short line). */
const GREP_LINES = 40;
const GREP_PAGES = 30;

export async function grepWiki({ pattern, folder, fields, category, limit }: GrepOptions) {
  const { index } = await load();
  const all = await texts();
  const heads = fields || category ? await headers() : undefined;
  let re: RegExp | undefined;
  if (pattern) {
    try {
      re = new RegExp(pattern, "im");
    } catch {
      re = new RegExp(pattern.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "im");
    }
  }
  const wantCategory = category?.toLowerCase();
  const filters = Object.entries(fields ?? {}).map(([k, v]) => [k.toLowerCase(), v] as const);
  // The filters already pick the pages, so one matching line each says enough.
  const perPage = filters.length || category ? 1 : 3;
  const max = limit ?? (re ? GREP_LINES : GREP_PAGES);

  // Grouped by page, so titles aren't repeated for every line.
  const matches: ({ title: string; url: string; lines: string[] } | string)[] = [];
  let shown = 0;
  let pagesMatched = 0;
  for (const p of index.pages) {
    if (!inFolder(p, folder)) continue;
    const head = heads?.get(p.path);
    if (wantCategory && !head?.get("categories")?.toLowerCase().split(", ").includes(wantCategory)) continue;
    if (filters.some(([k, v]) => !fieldMatches(head?.get(k), v))) continue;
    if (!re) {
      // With only filters, each page is one line of its title, the filtered fields and its url.
      pagesMatched++;
      if (shown < max) {
        matches.push(`${p.title}${filters.length ? ` (${filters.map(([k]) => `${k}: ${head!.get(k)}`).join("; ")})` : ""} ${p.url}`);
        shown++;
      }
      continue;
    }
    const lines = all.get(p.path)!.split("\n").filter((l) => re.test(l) && !l.startsWith("categories:"));
    if (!lines.length) continue;
    pagesMatched++;
    const take = lines.slice(0, Math.min(perPage, max - shown)).map((l) => l.trim().slice(0, 240));
    if (take.length) matches.push({ title: p.title, url: p.url, lines: take });
    shown += take.length;
  }
  return { pattern, fields, category, pagesMatched, shown, matches };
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

/** "2,140" -> "2.1k", for the outline. */
const size = (n: number) => (n < 1000 ? String(n) : `${(n / 1000).toFixed(1)}k`);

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
    const suggestions = (await findWiki(guess, undefined, 5)).results.map(({ title, path }) => ({ title, path }));
    return { found: false as const, page, suggestions };
  }
  const text = await readFile(path.join(WIKI_DIR, entry.path), "utf8");
  const sections = sectionsOf(text);
  // Each heading with the size of what reading it returns, subsections included.
  const outline = sections.slice(1).map((s) => `${s.index}: ${"  ".repeat(s.level - 2)}${s.heading} (${size(s.end - s.start)})`);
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
      .map((s) => ({ section: s.path || s.heading, content: text.slice(s.start, s.end).trim() }));
    if (!parts.length) return { found: true as const, title, url, error: `No section ${missing.map((m) => `"${m}"`).join(", ")}.`, sections: outline };
    // Share the limit between the sections asked for.
    const each = Math.floor(MAX_SECTIONS_CHARS / parts.length);
    const truncated = parts.some((p) => p.content.length > each);
    return {
      found: true as const, title, url, redirectedFrom,
      ...(missing.length ? { notFound: missing } : {}),
      truncated,
      ...(truncated ? { note: "Cut to fit. If you need the rest, read fewer sections at once, or their subsections (see the outline)." } : {}),
      parts: parts.map((p) => ({ section: p.section, content: p.content.slice(0, each) })),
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
