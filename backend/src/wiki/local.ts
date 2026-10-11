import { existsSync, statSync } from "node:fs";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { folderCounts, FOLDERS, INDEX_FILE, PARENT_FOLDERS, WIKI_DIR, type IndexEntry, type WikiIndex } from "./mirror.js";

/** Reading the local mirror made by `npm run wiki:sync`. */

const MAX_READ_CHARS = 14_000;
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

export async function grepWiki({ pattern, folder, fields, category, limit = 40 }: GrepOptions) {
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

  const matches: { title: string; path: string; line: string }[] = [];
  let pagesMatched = 0;
  for (const p of index.pages) {
    if (!inFolder(p, folder)) continue;
    const head = heads?.get(p.path);
    if (wantCategory && !head?.get("categories")?.toLowerCase().split(", ").includes(wantCategory)) continue;
    if (filters.some(([k, v]) => !fieldMatches(head?.get(k), v))) continue;
    // With only filters, the matching fields stand in for the matched line.
    const lines = re
      ? all.get(p.path)!.split("\n").filter((l) => re.test(l) && !l.startsWith("categories:"))
      : [filters.map(([k]) => `${k}: ${head!.get(k)}`).join("; ") || p.summary];
    if (!lines.length) continue;
    pagesMatched++;
    for (const line of lines.slice(0, 3)) {
      if (matches.length < limit) matches.push({ title: p.title, path: p.path, line: line.trim().slice(0, 240) });
    }
  }
  return { pattern, fields, category, pagesMatched, shown: matches.length, matches };
}

interface Section { index: number; heading: string; level: number; start: number; end: number }

function sectionsOf(text: string): Section[] {
  const sections: Section[] = [];
  const re = /^(#{2,4}) (.+)$/gm;
  for (let m = re.exec(text); m; m = re.exec(text)) {
    sections.push({ index: sections.length + 1, heading: m[2], level: m[1].length, start: m.index, end: text.length });
  }
  // A section runs until the next heading at the same level or above.
  for (const s of sections) {
    const next = sections.find((o) => o.start > s.start && o.level <= s.level);
    if (next) s.end = next.start;
  }
  return sections;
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

export async function readWiki(page: string, section?: string | number, headerOnly = false) {
  const { byKey } = await load();
  const entry = resolve(byKey, page);
  if (!entry) {
    const guess = page.replace(/\.md$/i, "").split("/").pop()!;
    const suggestions = (await findWiki(guess, undefined, 5)).results.map(({ title, path }) => ({ title, path }));
    return { found: false as const, page, suggestions };
  }
  const text = await readFile(path.join(WIKI_DIR, entry.path), "utf8");
  const sections = sectionsOf(text);
  const outline = sections.map((s) => `${s.index}: ${"  ".repeat(s.level - 2)}${s.heading}`);
  const redirectedFrom = key(page) === key(entry.title) || key(page) === key(entry.path) ? undefined : page;

  if (headerOnly) {
    return { found: true as const, ...brief(entry), redirectedFrom, header: headerOf(text), sections: outline, length: text.length };
  }
  if (section !== undefined && section !== "") {
    const want = String(section).toLowerCase();
    const s = sections.find((x) => String(x.index) === want) ?? sections.find((x) => x.heading.toLowerCase() === want)
      ?? sections.find((x) => x.heading.toLowerCase().includes(want));
    if (!s) return { found: true as const, ...brief(entry), error: `No section "${section}".`, sections: outline };
    const body = text.slice(s.start, s.end);
    return { found: true as const, ...brief(entry), section: s.heading, truncated: body.length > MAX_READ_CHARS, content: body.slice(0, MAX_READ_CHARS) };
  }
  return {
    found: true as const,
    ...brief(entry),
    redirectedFrom,
    sections: outline,
    truncated: text.length > MAX_READ_CHARS,
    content: text.slice(0, MAX_READ_CHARS),
  };
}
