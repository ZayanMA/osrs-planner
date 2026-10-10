import { existsSync, statSync } from "node:fs";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { FOLDERS, INDEX_FILE, WIKI_DIR, type IndexEntry, type WikiIndex } from "./mirror.js";

/** Reading the local mirror made by `npm run wiki:sync`. */

const MAX_READ_CHARS = 14_000;
const indexPath = path.join(WIKI_DIR, INDEX_FILE);

let loaded: { mtime: number; index: WikiIndex; byKey: Map<string, IndexEntry>; texts?: Map<string, string> } | undefined;

export function mirrorAvailable(): boolean {
  return existsSync(indexPath);
}

const key = (s: string) => s.trim().toLowerCase().replace(/_/g, " ");

/** The index, reloaded whenever a sync rewrites it. */
async function load() {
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
  loaded = { mtime, index, byKey };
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

/** The mirror's index, cached until a sync rewrites it; null if there's no mirror yet. */
export async function mirrorIndex(): Promise<WikiIndex | null> {
  return mirrorAvailable() ? (await load()).index : null;
}

const brief =(p: IndexEntry) => ({ title: p.title, path: p.path, summary: p.summary, url: p.url });

export async function listWiki(folder?: string, offset = 0) {
  const { index } = await load();
  if (!folder) {
    const counts = new Map<string, number>();
    for (const p of index.pages) counts.set(p.folder, (counts.get(p.folder) ?? 0) + 1);
    return {
      syncedAt: index.syncedAt,
      folders: Object.entries(FOLDERS).map(([name, holds]) => ({ folder: name, holds, pages: counts.get(name) ?? 0 })),
    };
  }
  const pages = index.pages.filter((p) => p.folder === folder.replace(/\/$/, "")).map((p) => p.title);
  const limit = 300;
  return { folder, total: pages.length, offset, titles: pages.slice(offset, offset + limit), more: offset + limit < pages.length };
}

/** Ranks pages by how well their title, aliases and text match the query. */
export async function findWiki(query: string, folder?: string, limit = 10) {
  const { index, byKey } = await load();
  const all = await texts();
  const q = key(query);
  const words = q.split(/\s+/).filter((w) => w.length > 1);
  const exact = byKey.get(q);

  const scored = index.pages
    .filter((p) => !folder || p.folder === folder || p.folder.startsWith(`${folder}/`))
    .map((p) => {
      const title = key(p.title);
      let score = p === exact ? 1000 : 0;
      if (title.startsWith(q)) score += 300;
      else if (title.includes(q)) score += 200;
      else if (p.aliases.some((a) => key(a).includes(q))) score += 100;
      if (words.length && words.every((w) => title.includes(w))) score += 100;
      const text = all.get(p.path)!.toLowerCase();
      let hits = 0;
      for (const w of words) {
        let n = 0;
        for (let i = text.indexOf(w); i !== -1 && n < 25; i = text.indexOf(w, i + w.length)) n++;
        if (n === 0) return { p, score };
        hits += n;
      }
      // Every word appears in the text: a weaker signal than the title, scaled by how often.
      return { p, score: score + 20 + Math.min(hits, 60) };
    })
    .filter((s) => s.score > 0)
    .sort((a, b) => b.score - a.score)
    .slice(0, limit);
  return { query, results: scored.map((s) => ({ ...brief(s.p), folder: s.p.folder })) };
}

export async function grepWiki(pattern: string, folder?: string, limit = 40) {
  const { index } = await load();
  const all = await texts();
  let re: RegExp;
  try {
    re = new RegExp(pattern, "i");
  } catch {
    re = new RegExp(pattern.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "i");
  }
  const matches: { title: string; path: string; line: string }[] = [];
  let pagesMatched = 0;
  for (const p of index.pages) {
    if (folder && p.folder !== folder && !p.folder.startsWith(`${folder}/`)) continue;
    const lines = all.get(p.path)!.split("\n").filter((l) => re.test(l) && !l.startsWith("categories:"));
    if (!lines.length) continue;
    pagesMatched++;
    for (const line of lines.slice(0, 3)) {
      if (matches.length < limit) matches.push({ title: p.title, path: p.path, line: line.trim().slice(0, 240) });
    }
  }
  return { pattern, pagesMatched, shown: matches.length, matches };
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

export async function readWiki(page: string, section?: string | number) {
  const { byKey } = await load();
  const entry = byKey.get(key(page)) ?? byKey.get(key(`${page}.md`));
  if (!entry) return null;
  const text = await readFile(path.join(WIKI_DIR, entry.path), "utf8");
  const sections = sectionsOf(text);
  const outline = sections.map((s) => `${s.index}: ${"  ".repeat(s.level - 2)}${s.heading}`);

  if (section !== undefined && section !== "") {
    const want = String(section).toLowerCase();
    const s = sections.find((x) => String(x.index) === want) ?? sections.find((x) => x.heading.toLowerCase() === want)
      ?? sections.find((x) => x.heading.toLowerCase().includes(want));
    if (!s) return { ...brief(entry), error: `No section "${section}".`, sections: outline };
    const body = text.slice(s.start, s.end);
    return { ...brief(entry), section: s.heading, truncated: body.length > MAX_READ_CHARS, content: body.slice(0, MAX_READ_CHARS) };
  }
  return {
    ...brief(entry),
    redirectedFrom: key(page) === key(entry.title) || key(page) === key(entry.path) ? undefined : page,
    sections: outline,
    truncated: text.length > MAX_READ_CHARS,
    content: text.slice(0, MAX_READ_CHARS),
  };
}
