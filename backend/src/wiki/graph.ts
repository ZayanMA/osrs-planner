import { existsSync, statSync } from "node:fs";
import { readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { config } from "../config.js";
import { dbPath, SCHEMA_VERSION } from "./db.js";
import { runInWorker } from "./query.js";

/**
 * Read-only views of the wiki database for the app's wiki map: an overview of what the copy holds
 * and how its topics connect, and bounded subgraphs around a page. The whole graph (~22k pages,
 * ~365k links) is far too big to draw, so every subgraph is capped and says when it was cut short.
 */

/**
 * Edge kinds as the map draws them. "requires" points from a page to what it needs: the links table's
 * required_for rows are flipped to match, and only a quest's own requirements count (depth 1), since
 * inherited ones are reachable through the prerequisites they came from.
 */
export const EDGE_KINDS = ["requires", "alternative", "location", "drops", "mentions"] as const;
export type EdgeKind = (typeof EDGE_KINDS)[number];

export interface GraphNode {
  id: string;
  folder: string;
  summary: string | null;
  url: string;
  members: boolean | null;
  /** Quest tree only: skill, quest point and combat levels needed to start. */
  reqs?: { type: string; name: string; level: number }[];
  /** Quest tree only: quest points the quest rewards (0 for miniquests). */
  questPoints?: number;
  /** Quest tree only: the quest series it belongs to, e.g. "Myreque", and its place in it. */
  series?: { name: string; order: number | null } | null;
}

export interface GraphEdge {
  source: string;
  target: string;
  kind: EdgeKind;
  /** Drops: the rarity, e.g. "1/128". */
  label?: string;
}

export interface Subgraph {
  focus: string | null;
  nodes: GraphNode[];
  edges: GraphEdge[];
  /** Some neighbours were left out to stay under the node cap, or a hub had more links than were read. */
  truncated: boolean;
  limit: number;
  /** Quest tree only: quest points rewarded by every quest in the copy, so a player's total can be worked out whatever is shown. */
  questPoints?: Record<string, number>;
}

export const MAX_NODES = 2_000;
/** Links read per step out from the focus; hubs like Coins have tens of thousands. */
const MAX_ROWS_PER_HOP = 25_000;
/** SQLite's limit on bound parameters is far higher, but smaller IN lists keep each query quick. */
const CHUNK = 400;

const topFolder = (folder: string) => folder.split("/")[0];

/** Opens the database read-only for one request; null if there's none, or it's from an older app version. */
function openDb(): DatabaseSync | null {
  if (!existsSync(dbPath())) return null;
  const db = new DatabaseSync(dbPath(), { readOnly: true });
  if ((db.prepare("PRAGMA user_version").get() as { user_version: number }).user_version !== SCHEMA_VERSION) {
    db.close();
    return null;
  }
  return db;
}

/** Runs fn with a read-only connection, closed afterwards so a sync can replace the file. */
function withDb<T>(fn: (db: DatabaseSync) => T): T | null {
  const db = openDb();
  if (!db) return null;
  try {
    return fn(db);
  } finally {
    db.close();
  }
}

function chunks<T>(items: T[], size = CHUNK): T[][] {
  const out: T[][] = [];
  for (let i = 0; i < items.length; i += size) out.push(items.slice(i, i + size));
  return out;
}

const marks = (n: number) => Array(n).fill("?").join(", ");

/** The page a title or redirect names, with the page's own capitalisation; null if it isn't in the copy. */
function resolveTitle(db: DatabaseSync, title: string): string | null {
  const row = db.prepare(`
    SELECT title FROM pages WHERE title = ?
    UNION ALL SELECT p.title FROM aliases a JOIN pages p ON p.title = a.title WHERE a.alias = ?
    LIMIT 1`).get(title, title) as { title: string } | undefined;
  return row?.title ?? null;
}

type PageRow = { title: string; folder: string; summary: string | null; url: string; members: number | null };

function nodeOf(p: PageRow): GraphNode {
  return { id: p.title, folder: p.folder, summary: p.summary, url: p.url, members: p.members === null ? null : !!p.members };
}

function pagesByTitle(db: DatabaseSync, titles: string[]): Map<string, PageRow> {
  const out = new Map<string, PageRow>();
  for (const part of chunks(titles)) {
    const rows = db.prepare(`SELECT title, folder, summary, url, members FROM pages WHERE title IN (${marks(part.length)})`).all(...part) as PageRow[];
    for (const r of rows) out.set(r.title, r);
  }
  return out;
}

/**
 * The edges touching any of titles, both directions, of the given kinds, with both ends resolved to pages
 * in the copy. Stops reading after maxRows and says so.
 */
function edgesTouching(db: DatabaseSync, titles: string[], kinds: Set<EdgeKind>, maxRows: number): { edges: GraphEdge[]; truncated: boolean } {
  const linkKinds = [...kinds].flatMap((k) => (k === "drops" ? [] : k === "requires" ? ["requires", "required_for"] : [k]));
  const edges: GraphEdge[] = [];
  let budget = maxRows;
  let truncated = false;
  const read = (sql: string, params: (string | number)[]) => {
    if (budget <= 0) {
      truncated = true;
      return [];
    }
    const rows = db.prepare(`${sql} LIMIT ${budget + 1}`).all(...params) as { source: string; target: string; kind: string; label?: string | null }[];
    if (rows.length > budget) {
      truncated = true;
      rows.length = budget;
    }
    budget -= rows.length;
    return rows;
  };
  // Typed kinds first, so a hub's mentions can't use up the budget before them.
  const ordered = [...linkKinds.filter((k) => k !== "mentions"), ...linkKinds.filter((k) => k === "mentions")];
  for (const part of chunks(titles)) {
    const ins = marks(part.length);
    for (const kind of ordered) {
      // Source and target come back as the pages' own titles, whatever case the link was written in.
      const typed = "(l.depth IS NULL OR l.depth <= 1)";
      const out = read(`SELECT s.title AS source, t.title AS target, l.kind FROM links l JOIN pages s ON s.title = l.source JOIN pages t ON t.title = l.target
        WHERE l.source IN (${ins}) AND l.kind = ? AND ${typed}`, [...part, kind]);
      const inc = read(`SELECT s.title AS source, t.title AS target, l.kind FROM links l JOIN pages s ON s.title = l.source JOIN pages t ON t.title = l.target
        WHERE l.target IN (${ins}) AND l.kind = ? AND ${typed}`, [...part, kind]);
      for (const r of [...out, ...inc]) {
        edges.push(r.kind === "required_for"
          ? { source: r.target, target: r.source, kind: "requires" }
          : { source: r.source, target: r.target, kind: r.kind as EdgeKind });
      }
    }
    if (kinds.has("drops")) {
      // One edge per monster and item, labelled with its most common rarity; the bare rarity column is max(rate)'s row.
      const drops = "SELECT m.title AS source, i.title AS target, d.rarity AS label, max(d.rate) FROM drops d JOIN pages m ON m.title = d.monster JOIN pages i ON i.title = d.item";
      for (const where of ["d.monster", "d.item"]) {
        for (const r of read(`${drops} WHERE ${where} IN (${ins}) GROUP BY m.title, i.title`, part)) {
          edges.push({ source: r.source, target: r.target, kind: "drops", ...(r.label ? { label: r.label } : {}) });
        }
      }
    }
  }
  return { edges, truncated };
}

const edgeKey = (e: GraphEdge) => `${e.kind}\u0000${e.source}\u0000${e.target}`;

export interface SubgraphOptions {
  focus: string;
  depth: number;
  kinds: EdgeKind[];
  /** Top-level folders whose pages may appear; empty for all. The focus always does. */
  folders: string[];
  limit: number;
}

/**
 * The pages within depth links of focus, over the given kinds of link. When there are more than the
 * limit, the neighbours most tied to what's already there are kept: typed links count for more than
 * mentions, and several links for more than one.
 */
export function subgraph(opts: SubgraphOptions): Subgraph | null | "not-found" {
  return withDb((db) => {
    const focus = resolveTitle(db, opts.focus);
    if (!focus) return "not-found" as const;
    const kinds = new Set(opts.kinds);
    const folders = new Set(opts.folders);
    const limit = Math.max(1, Math.min(opts.limit, MAX_NODES));
    const pages = pagesByTitle(db, [focus]);
    const included = new Set([focus]);
    const edges = new Map<string, GraphEdge>();
    let truncated = false;
    let frontier = [focus];

    for (let hop = 1; hop <= opts.depth && frontier.length; hop++) {
      const found = edgesTouching(db, frontier, kinds, MAX_ROWS_PER_HOP);
      truncated ||= found.truncated;
      const unseen = [...new Set(found.edges.flatMap((e) => [e.source, e.target]))].filter((t) => !pages.has(t));
      for (const [t, p] of pagesByTitle(db, unseen)) pages.set(t, p);

      const score = new Map<string, number>();
      for (const e of found.edges) {
        for (const end of [e.source, e.target]) {
          if (included.has(end)) continue;
          const page = pages.get(end);
          if (!page || (folders.size && !folders.has(topFolder(page.folder)))) continue;
          score.set(end, (score.get(end) ?? 0) + (e.kind === "mentions" ? 1 : 10));
        }
      }
      const ranked = [...score].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).map(([t]) => t);
      const room = limit - included.size;
      if (ranked.length > room) truncated = true;
      frontier = ranked.slice(0, Math.max(room, 0));
      for (const t of frontier) included.add(t);
      for (const e of found.edges) if (included.has(e.source) && included.has(e.target)) edges.set(edgeKey(e), e);
    }

    // Typed links between the outermost pages weren't read above; they're what makes a prerequisite chain
    // or a monster's locations hang together, while mentions between them would mostly add clutter.
    const typed = new Set([...kinds].filter((k) => k !== "mentions"));
    if (typed.size && frontier.length) {
      const closing = edgesTouching(db, frontier, typed, MAX_ROWS_PER_HOP);
      for (const e of closing.edges) if (included.has(e.source) && included.has(e.target)) edges.set(edgeKey(e), e);
    }

    return {
      focus,
      nodes: [...included].map((t) => nodeOf(pages.get(t)!)),
      edges: [...edges.values()],
      truncated,
      limit,
    } satisfies Subgraph;
  });
}

/** Drops u→w when w is also reachable from u through other edges, so each prerequisite shows once, where it's needed first. */
export function transitiveReduction(edges: GraphEdge[]): GraphEdge[] {
  const out = new Map<string, Set<string>>();
  for (const e of edges) {
    if (!out.has(e.source)) out.set(e.source, new Set());
    out.get(e.source)!.add(e.target);
  }
  const reachableAvoiding = (from: string, to: string): boolean => {
    // Is `to` reachable from `from` without using the direct edge?
    const stack = [...(out.get(from) ?? [])].filter((n) => n !== to);
    const seen = new Set(stack);
    while (stack.length) {
      const n = stack.pop()!;
      if (n === to) return true;
      for (const m of out.get(n) ?? []) {
        if (!seen.has(m)) {
          seen.add(m);
          stack.push(m);
        }
      }
    }
    return false;
  };
  return edges.filter((e) => !reachableAvoiding(e.source, e.target));
}

const QUEST_PAGES = "(folder = 'quests' OR folder LIKE 'quests/%')";

/** A quest infobox's series field ("Myreque, #3", "Great Kourend, #3B", "None") as a name and a place in the series. */
export function parseSeries(value: string): GraphNode["series"] {
  const first = value.split(/[;\n]/)[0].trim();
  if (!first || /^none$/i.test(first)) return null;
  const m = /^(.*?),\s*#\s*(\d+)/.exec(first);
  const name = (m ? m[1] : first).replace(/\s+quest series$/i, "").trim();
  return name ? { name, order: m ? Number(m[2]) : null } : null;
}

/**
 * Quests and their direct quest prerequisites, transitively reduced so it draws as a tree. With a focus,
 * just that quest's prerequisites (all the way down) and the quests that need it directly.
 */
export function questTree(focusTitle: string | null): Subgraph | null | "not-found" {
  return withDb((db) => {
    const quests = new Map((db.prepare(`SELECT title, folder, summary, url, members FROM pages WHERE ${QUEST_PAGES}`).all() as PageRow[]).map((p) => [p.title, p]));
    const rows = db.prepare(`
      SELECT s.title AS source, t.title AS target, l.kind FROM links l JOIN pages s ON s.title = l.source JOIN pages t ON t.title = l.target
      WHERE l.kind IN ('requires', 'required_for') AND (l.depth IS NULL OR l.depth <= 1)
        AND (s.folder = 'quests' OR s.folder LIKE 'quests/%') AND (t.folder = 'quests' OR t.folder LIKE 'quests/%')`).all() as { source: string; target: string; kind: string }[];
    const unique = new Map<string, GraphEdge>();
    for (const r of rows) {
      const e: GraphEdge = r.kind === "required_for" ? { source: r.target, target: r.source, kind: "requires" } : { source: r.source, target: r.target, kind: "requires" };
      if (e.source !== e.target) unique.set(edgeKey(e), e);
    }
    let edges = transitiveReduction([...unique.values()]);

    let focus: string | null = null;
    let keep: Set<string>;
    if (focusTitle) {
      focus = resolveTitle(db, focusTitle);
      if (!focus || !quests.has(focus)) return "not-found" as const;
      keep = new Set([focus]);
      const stack = [focus];
      while (stack.length) {
        const q = stack.pop()!;
        for (const e of edges) {
          if (e.source === q && !keep.has(e.target)) {
            keep.add(e.target);
            stack.push(e.target);
          }
        }
      }
      for (const e of edges) if (e.target === focus) keep.add(e.source);
      edges = edges.filter((e) => keep.has(e.source) && keep.has(e.target));
    } else {
      keep = new Set(quests.keys());
    }

    const reqs = new Map<string, GraphNode["reqs"]>();
    for (const part of chunks([...keep])) {
      const rows = db.prepare(`SELECT title, type, name, level FROM requirements WHERE title IN (${marks(part.length)})`).all(...part) as { title: string; type: string; name: string; level: number }[];
      for (const r of rows) {
        const list = reqs.get(r.title) ?? [];
        list.push({ type: r.type, name: r.name, level: r.level });
        reqs.set(r.title, list);
      }
    }
    // Quest points and series come from each quest's infobox. Series reads like "Myreque, #3" or "None".
    // Every quest is listed, miniquests at 0, so the map doubles as the list of quest titles.
    const questPoints: Record<string, number> = Object.fromEntries([...quests.keys()].map((t) => [t, 0]));
    const series = new Map<string, GraphNode["series"]>();
    const byLower = new Map([...quests.keys()].map((t) => [t.toLowerCase(), t]));
    const fieldRows = db.prepare(`SELECT f.title, f.field, f.value, f.num FROM fields f JOIN pages p ON p.title = f.title
      WHERE f.field IN ('quest points reward', 'series') AND (p.folder = 'quests' OR p.folder LIKE 'quests/%')`).all() as { title: string; field: string; value: string; num: number | null }[];
    for (const r of fieldRows) {
      const title = byLower.get(r.title.toLowerCase());
      if (!title) continue;
      if (r.field === "quest points reward") questPoints[title] = r.num ?? 0;
      else series.set(title, parseSeries(r.value));
    }
    return {
      focus,
      nodes: [...keep].map((t) => ({ ...nodeOf(quests.get(t)!), reqs: reqs.get(t) ?? [], questPoints: questPoints[t] ?? 0, series: series.get(t) ?? null })),
      edges,
      truncated: false,
      limit: keep.size,
      questPoints,
    } satisfies Subgraph;
  });
}

/** Pages whose title or a redirect to it matches, for the map's search box: prefix matches first, then titles before redirects. */
export function searchTitles(query: string, limit = 12): { title: string; folder: string; via?: string }[] | null {
  const q = query.trim().replace(/[\\%_]/g, (c) => `\\${c}`);
  if (!q) return [];
  return withDb((db) => {
    const out = new Map<string, { title: string; folder: string; via?: string }>();
    for (const pattern of [`${q}%`, `%${q}%`]) {
      if (out.size >= limit) break;
      const rows = db.prepare(`
        SELECT * FROM (
          SELECT title, folder, NULL AS via FROM pages WHERE title LIKE ? ESCAPE '\\'
          UNION ALL
          SELECT p.title, p.folder, a.alias AS via FROM aliases a JOIN pages p ON p.title = a.title WHERE a.alias LIKE ? ESCAPE '\\')
        ORDER BY via IS NOT NULL, length(coalesce(via, title)) LIMIT ?`).all(pattern, pattern, limit * 2) as { title: string; folder: string; via: string | null }[];
      for (const r of rows) {
        if (out.size >= limit) break;
        if (!out.has(r.title)) out.set(r.title, { title: r.title, folder: r.folder, ...(r.via ? { via: r.via } : {}) });
      }
    }
    return [...out.values()];
  });
}

export interface WikiMap {
  /** Pages per folder, e.g. { folder: "items/equipment/head", pages: 912 }. */
  folders: { folder: string; pages: number }[];
  /** Links between top-level folders, by kind; requires as drawn (from the page that needs to what it needs). */
  connections: { source: string; target: string; kind: EdgeKind; count: number }[];
}

interface MapCache {
  mtimeMs: number;
  map: WikiMap;
  /** Every page with how many pages link to it, most linked first: the copy's hubs. */
  hubs: { title: string; folder: string; inbound: number }[];
}

let mapCache: MapCache | null = null;
let mapBuilding: Promise<MapCache | null> | null = null;

/** The built overview is saved beside the app's data, so a restart doesn't pay for it again; keyed by the database's mtime. */
const mapCacheFile = () => path.join(config.dataDir, "wiki-map-cache.json");

async function readSavedMap(mtimeMs: number): Promise<MapCache | null> {
  try {
    const saved = JSON.parse(await readFile(mapCacheFile(), "utf8")) as MapCache;
    return saved.mtimeMs === mtimeMs ? saved : null;
  } catch {
    return null;
  }
}

/**
 * Aggregates over the whole links table take a few seconds, so they run in the query worker, are kept
 * until the next sync, and are built ahead of time (warmWikiMap) when the app starts and after a sync.
 */
async function loadMap(): Promise<MapCache | null> {
  if (!existsSync(dbPath()) || !withDb(() => true)) return null;
  const mtimeMs = statSync(dbPath()).mtimeMs;
  if (mapCache?.mtimeMs === mtimeMs) return mapCache;
  if (mapBuilding) return mapBuilding;
  const saved = await readSavedMap(mtimeMs);
  if (saved) return (mapCache = saved);
  if (mapBuilding) return mapBuilding;
  const top = (col: string) => `CASE WHEN instr(${col}, '/') > 0 THEN substr(${col}, 1, instr(${col}, '/') - 1) ELSE ${col} END`;
  const job = (sql: string) => runInWorker({ file: dbPath(), sql, maxRows: 100_000 }, 60_000);
  mapBuilding = (async () => {
    const [folders, connections, hubs] = await Promise.all([
      job("SELECT folder, count(*) AS pages FROM pages GROUP BY folder ORDER BY folder"),
      job(`
        SELECT CASE WHEN l.kind = 'required_for' THEN ${top("t.folder")} ELSE ${top("s.folder")} END AS source,
               CASE WHEN l.kind = 'required_for' THEN ${top("s.folder")} ELSE ${top("t.folder")} END AS target,
               CASE WHEN l.kind = 'required_for' THEN 'requires' ELSE l.kind END AS kind, count(*) AS count
        FROM links l JOIN pages s ON s.title = l.source JOIN pages t ON t.title = l.target
        WHERE l.depth IS NULL OR l.depth <= 1 GROUP BY 1, 2, 3
        UNION ALL
        SELECT ${top("m.folder")}, ${top("i.folder")}, 'drops', count(DISTINCT d.monster || '|' || d.item)
        FROM drops d JOIN pages m ON m.title = d.monster JOIN pages i ON i.title = d.item GROUP BY 1, 2`),
      job(`
        SELECT p.title, p.folder, count(l.source) AS inbound FROM pages p LEFT JOIN links l ON l.target = p.title AND (l.depth IS NULL OR l.depth <= 1)
        GROUP BY p.title ORDER BY inbound DESC`),
    ]);
    for (const r of [folders, connections, hubs]) if ("error" in r) throw new Error(r.error);
    const rows = <T>(r: Awaited<ReturnType<typeof job>>) => {
      const { columns, rows } = r as { columns: string[]; rows: unknown[][] };
      return rows.map((row) => Object.fromEntries(columns.map((c, i) => [c, row[i]])) as T);
    };
    mapCache = {
      mtimeMs,
      map: { folders: rows(folders), connections: rows(connections) },
      hubs: rows(hubs),
    };
    await writeFile(mapCacheFile(), JSON.stringify(mapCache)).catch((err) => console.warn("[wiki map] couldn't save the overview:", err));
    return mapCache;
  })().finally(() => {
    mapBuilding = null;
  });
  return mapBuilding;
}

/** Builds the overview in the background so the map's first visit doesn't wait for it. Safe to call any time. */
export function warmWikiMap(): void {
  loadMap().catch((err) => console.warn("[wiki map] couldn't build the overview:", err));
}

export interface FolderLink {
  source: string;
  target: string;
  kind: EdgeKind;
  label?: string;
}

/** A sample of the links from pages in one top-level folder to pages in another, for the overview's grid. */
export function linksBetween(from: string, to: string, kinds: EdgeKind[], limit: number): FolderLink[] | null {
  return withDb((db) => {
    const inFolder = (col: string) => `(${col} = ? OR ${col} LIKE ? || '/%')`;
    const out: FolderLink[] = [];
    const linkKinds = kinds.flatMap((k) => (k === "drops" ? [] : k === "requires" ? ["requires", "required_for"] : [k]));
    // A random sample: the first rows would all start with "A". The tables are small enough to shuffle per request.
    for (const kind of linkKinds) {
      if (out.length >= limit) break;
      // required_for rows point the other way, so the folders swap to keep "from needs to".
      const [a, b] = kind === "required_for" ? [to, from] : [from, to];
      const rows = db.prepare(`SELECT s.title AS source, t.title AS target FROM links l JOIN pages s ON s.title = l.source JOIN pages t ON t.title = l.target
        WHERE l.kind = ? AND (l.depth IS NULL OR l.depth <= 1) AND ${inFolder("s.folder")} AND ${inFolder("t.folder")} ORDER BY random() LIMIT ?`)
        .all(kind, a, a, b, b, limit - out.length) as { source: string; target: string }[];
      for (const r of rows) {
        out.push(kind === "required_for" ? { source: r.target, target: r.source, kind: "requires" } : { source: r.source, target: r.target, kind: kind as EdgeKind });
      }
    }
    if (kinds.includes("drops") && out.length < limit) {
      const rows = db.prepare(`SELECT DISTINCT m.title AS source, i.title AS target FROM drops d JOIN pages m ON m.title = d.monster JOIN pages i ON i.title = d.item
        WHERE ${inFolder("m.folder")} AND ${inFolder("i.folder")} ORDER BY random() LIMIT ?`).all(from, from, to, to, limit - out.length) as { source: string; target: string }[];
      for (const r of rows) out.push({ source: r.source, target: r.target, kind: "drops" });
    }
    return out;
  });
}

export async function wikiMap(): Promise<WikiMap | null> {
  return (await loadMap())?.map ?? null;
}

/** The most linked-to pages in a folder (and its subfolders), with summaries. */
export async function hubPages(folder: string, limit: number): Promise<(GraphNode & { inbound: number })[] | null> {
  const cache = await loadMap();
  if (!cache) return null;
  const top = cache.hubs.filter((h) => !folder || h.folder === folder || h.folder.startsWith(`${folder}/`)).slice(0, limit);
  const pages = withDb((db) => pagesByTitle(db, top.map((h) => h.title)));
  if (!pages) return null;
  return top.flatMap((h) => {
    const p = pages.get(h.title);
    return p ? [{ ...nodeOf(p), inbound: h.inbound }] : [];
  });
}
