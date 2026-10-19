import { existsSync, statSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import path from "node:path";
import type { PageFacts } from "./facts.js";
import { WIKI_DIR, type IndexEntry } from "./mirror.js";
import { guideSkill, noticeSections, outOfDateSections, ownText, questOrder, sectionsOf, trainingMethods } from "./sections.js";
import type { FieldRow, Place } from "./wikitext.js";

/**
 * The mirror as a SQLite database, for wiki_query: pages are nodes, links are typed edges, and
 * infobox fields, categories, drops and requirements are tables. Written alongside the markdown
 * files by every sync.
 */

export const DB_FILE = "wiki.db";
export const dbPath = (dir = WIKI_DIR) => path.join(dir, DB_FILE);

/** Bump when SCHEMA or what's extracted changes, so the next sync rebuilds the database from scratch. */
export const SCHEMA_VERSION = 7;

/** How long a connection waits for another's lock before failing, in milliseconds. */
export const BUSY_TIMEOUT = 10_000;

/** What every connection gets: waiting for a brief lock rather than failing at once. */
function connect(db: DatabaseSync): DatabaseSync {
  db.exec(`PRAGMA busy_timeout = ${BUSY_TIMEOUT};`);
  return db;
}

/**
 * A connection that only reads the copy. The database is in WAL mode (see WikiDbWriter), so this sees
 * the last committed copy while a sync is writing; the busy timeout outlasts checkpoints and schema changes.
 */
export function readDb(file = dbPath()): DatabaseSync {
  return connect(new DatabaseSync(file, { readOnly: true }));
}

/**
 * A connection that writes the copy, in WAL mode: readers keep seeing the last commit while a sync
 * writes, instead of failing with "database is locked". The mode is stored in the file, so opening an
 * incremental sync's copy this way also converts one made by an older version. Not inside a transaction.
 */
function writeDb(file: string): DatabaseSync {
  const db = connect(new DatabaseSync(file));
  db.exec("PRAGMA journal_mode = WAL;");
  return db;
}

/**
 * When the copy's database last changed, for caches keyed on it. In WAL mode commits can sit in the
 * -wal file until a checkpoint, so that file's time counts too.
 */
export function dbChangedAt(dir = WIKI_DIR): number {
  const mtime = (file: string) => statSync(file, { throwIfNoEntry: false })?.mtimeMs ?? 0;
  return Math.max(mtime(dbPath(dir)), mtime(`${dbPath(dir)}-wal`));
}

/** Whether the mirror has a database an incremental sync can update. */
export function dbIsCurrent(dir = WIKI_DIR): boolean {
  if (!existsSync(dbPath(dir))) return false;
  // Not read-only: if a sync was killed mid-write, opening it has to roll back or recover the unfinished write.
  const db = connect(new DatabaseSync(dbPath(dir)));
  try {
    return (db.prepare("PRAGMA user_version").get() as { user_version: number }).user_version === SCHEMA_VERSION;
  } finally {
    db.close();
  }
}

/** Shown to the model in wiki_query's description, so keep it accurate and short. */
export const SCHEMA = `
CREATE TABLE pages (title TEXT COLLATE NOCASE, folder TEXT, url TEXT, summary TEXT, infobox TEXT, members INTEGER, variant TEXT, out_of_date TEXT);
CREATE TABLE aliases (alias TEXT COLLATE NOCASE, title TEXT COLLATE NOCASE);
CREATE TABLE fields (title TEXT COLLATE NOCASE, field TEXT COLLATE NOCASE, version TEXT, value TEXT, num REAL);
CREATE TABLE categories (title TEXT COLLATE NOCASE, category TEXT COLLATE NOCASE);
CREATE TABLE links (source TEXT COLLATE NOCASE, target TEXT COLLATE NOCASE, kind TEXT, depth INTEGER);
CREATE TABLE drops (monster TEXT COLLATE NOCASE, version TEXT, item TEXT COLLATE NOCASE, quantity TEXT, rarity TEXT, rate REAL);
CREATE TABLE requirements (title TEXT COLLATE NOCASE, type TEXT, name TEXT COLLATE NOCASE, level INTEGER, boostable INTEGER);
CREATE TABLE sections (id INTEGER PRIMARY KEY, title TEXT COLLATE NOCASE, idx INTEGER, heading TEXT, path TEXT, level INTEGER, chars INTEGER, text TEXT, out_of_date INTEGER);
CREATE VIRTUAL TABLE sections_fts USING fts5(title, path, text, content='sections', content_rowid='id', tokenize='porter unicode61');
CREATE TABLE training_methods (guide TEXT COLLATE NOCASE, skill TEXT COLLATE NOCASE, section TEXT, method TEXT, levels TEXT, min_level INTEGER, max_level INTEGER, xp_per_hour TEXT, xp_rate INTEGER, details TEXT, out_of_date INTEGER);
CREATE TABLE quest_order (position INTEGER, quest TEXT COLLATE NOCASE, quest_points INTEGER, notes TEXT, location TEXT);
CREATE TABLE places (title TEXT COLLATE NOCASE, version TEXT, x INTEGER, y INTEGER, plane INTEGER, map_id INTEGER);
`.trim();

const INDEXES = `
CREATE UNIQUE INDEX pages_title_exact ON pages(title COLLATE BINARY);
CREATE INDEX pages_title ON pages(title);
CREATE INDEX pages_folder ON pages(folder);
CREATE INDEX aliases_alias ON aliases(alias);
CREATE INDEX fields_title ON fields(title);
CREATE INDEX fields_field ON fields(field, num);
CREATE INDEX categories_title ON categories(title);
CREATE INDEX categories_category ON categories(category);
CREATE INDEX links_source ON links(source, kind);
CREATE INDEX links_target ON links(target, kind);
CREATE INDEX drops_monster ON drops(monster);
CREATE INDEX drops_item ON drops(item);
CREATE INDEX requirements_title ON requirements(title);
CREATE INDEX sections_title ON sections(title, idx);
CREATE INDEX training_methods_skill ON training_methods(skill, min_level);
CREATE INDEX training_methods_guide ON training_methods(guide);
CREATE INDEX quest_order_position ON quest_order(position);
CREATE INDEX places_title ON places(title);
-- Keeps the full-text index in step with sections, including when a sync deletes a page's rows.
CREATE TRIGGER sections_insert AFTER INSERT ON sections BEGIN
  INSERT INTO sections_fts(rowid, title, path, text) VALUES (new.id, new.title, new.path, new.text);
END;
CREATE TRIGGER sections_delete AFTER DELETE ON sections BEGIN
  INSERT INTO sections_fts(sections_fts, rowid, title, path, text) VALUES ('delete', old.id, old.title, old.path, old.text);
END;
`;

/**
 * Not in SCHEMA, since queries don't need it: the redirect each link target or drop item was
 * written as before close() pointed it at the page, so later syncs can redo that when redirects
 * are deleted, retargeted or turned into pages.
 */
const RESOLVED = "CREATE TABLE resolved (tbl TEXT, row INTEGER, written TEXT, PRIMARY KEY (tbl, row)) WITHOUT ROWID;";

/** The page quest_order is read from. */
const QUEST_GUIDE = "Optimal quest guide";

/** Tables with a column close() resolves redirects in, and the column naming the page each row belongs to. */
const RESOLVABLE = [["links", "target", "source"], ["drops", "item", "monster"]] as const;

/** The first number in a field's text: "+12" -> 12, "1,020" -> 1020, "30 (Magic), 32 (Ranged)" -> 30. */
function numberIn(value: string): number | null {
  const m = /-?\d[\d,]*(?:\.\d+)?/.exec(value);
  return m ? Number(m[0].replace(/,/g, "")) : null;
}

/**
 * Why a page isn't the normal, current in-game version of something, or null if it is:
 * e.g. "Ultor ring (Last Man Standing)" or a Leagues-only reward next to the real item.
 */
function variantOf(title: string, categories: Set<string>): string | null {
  if (categories.has("Last Man Standing") || categories.has("Last Man Standing in-game items")) return "Last Man Standing";
  if (categories.has("Beta items") || / \((beta|RuneScape 2 Beta)\)$/i.test(title)) return "beta";
  if ([...categories].some((c) => / League$|^Leagues/.test(c))) return "Leagues";
  if (categories.has("Deadman seasonal items") || / \(Deadman\)$/.test(title)) return "Deadman";
  if (categories.has("Interface items") || / \((interface|animation) item\)$/.test(title)) return "interface";
  if (categories.has("Unobtainable items")) return "unobtainable";
  if (categories.has("Discontinued content")) return "discontinued";
  const suffix = / \((Nightmare Zone|historical|Realm of Memories|2013 Rare Drops)\)$/.exec(title);
  return suffix ? suffix[1] : null;
}

export interface PageRecord {
  entry: IndexEntry;
  fields: FieldRow[];
  facts: PageFacts;
  /** The page's markdown file, header included. */
  text: string;
  places: Place[];
}

/** Where a page is on the game map, as places.json holds it. */
export interface PlacePoint {
  x: number;
  y: number;
  plane: number;
  mapId?: number;
}

/**
 * Every mirrored page whose infobox has a map, by title, at its first point (the first version's, on
 * multi-version pages): what places.json holds. Read from the database, so a partial sync and a full
 * one write the same file.
 */
export function placesFrom(dir = WIKI_DIR): Record<string, PlacePoint> {
  const db = readDb(dbPath(dir));
  try {
    const rows = db.prepare("SELECT title, x, y, plane, map_id FROM places ORDER BY title COLLATE BINARY, rowid").all() as
      { title: string; x: number; y: number; plane: number; map_id: number | null }[];
    const out: Record<string, PlacePoint> = {};
    for (const r of rows) out[r.title] ??= { x: r.x, y: r.y, plane: r.plane, ...(r.map_id !== null ? { mapId: r.map_id } : {}) };
    return out;
  } finally {
    db.close();
  }
}

export class WikiDbWriter {
  private db: DatabaseSync;

  private constructor(file: string, create: boolean) {
    this.db = writeDb(file);
    if (create) this.db.exec(`${SCHEMA}\n${INDEXES}\n${RESOLVED}\nPRAGMA user_version = ${SCHEMA_VERSION};`);
    this.db.exec("BEGIN");
  }

  /** A new, empty database (full sync). */
  static create(dir: string) {
    return new WikiDbWriter(dbPath(dir), true);
  }

  /** The existing database, to update in place (incremental sync). */
  static open(dir: string) {
    return new WikiDbWriter(dbPath(dir), false);
  }

  /**
   * Deletes a page's rows. Matches the title exactly rather than ignoring case as the columns do:
   * after a move from "Fishing trawler" to "Fishing Trawler", removing the old title must keep the new one.
   */
  remove(title: string) {
    // "col = ?" first, so the case-insensitive index finds the rows.
    const exact = (col: string) => `${col} = ? AND ${col} = ? COLLATE BINARY`;
    for (const [table, , owner] of RESOLVABLE) {
      this.db.prepare(`DELETE FROM resolved WHERE tbl = '${table}' AND row IN (SELECT rowid FROM ${table} WHERE ${exact(owner)})`).run(title, title);
    }
    for (const [table, col] of [["pages", "title"], ["aliases", "title"], ["fields", "title"], ["categories", "title"], ["links", "source"], ["drops", "monster"], ["requirements", "title"],
      ["sections", "title"], ["training_methods", "guide"], ["places", "title"]]) {
      this.db.prepare(`DELETE FROM ${table} WHERE ${exact(col)}`).run(title, title);
    }
    if (title === QUEST_GUIDE) this.db.exec("DELETE FROM quest_order");
  }

  /** Stops a title being an alias of any page but owner's: the redirect was deleted, retargeted or became a page. */
  removeAlias(alias: string, owner: string | null) {
    this.db.prepare("DELETE FROM aliases WHERE alias = ? AND alias = ? COLLATE BINARY AND (? IS NULL OR title != ? COLLATE BINARY)")
      .run(alias, alias, owner, owner);
  }

  write({ entry, fields, facts, text, places }: PageRecord) {
    const t = entry.title;
    const members = fields.find((f) => f.field === "members")?.value;
    const sections = sectionsOf(text);
    const notices = noticeSections(text, sections);
    const stale = outOfDateSections(text, sections);
    this.db.prepare("INSERT OR REPLACE INTO pages VALUES (?, ?, ?, ?, ?, ?, ?, ?)").run(
      t, entry.folder, entry.url, entry.summary, entry.infobox ?? null,
      members === undefined ? null : /^y/i.test(members) ? 1 : /^n/i.test(members) ? 0 : null,
      variantOf(t, new Set(entry.categories ?? [])),
      notices.some((s) => s.index === 0) ? "whole page" : notices.map((s) => s.path).join("; ") || null,
    );
    const alias = this.db.prepare("INSERT INTO aliases VALUES (?, ?)");
    for (const a of entry.aliases) alias.run(a, t);
    const field = this.db.prepare("INSERT INTO fields VALUES (?, ?, ?, ?, ?)");
    const rows: FieldRow[] = [...fields, ...facts.fields];
    for (const f of rows) {
      if (f.field === "versions") continue;
      field.run(t, f.field, f.version ?? null, f.value, numberIn(f.value));
    }
    const category = this.db.prepare("INSERT INTO categories VALUES (?, ?)");
    for (const c of entry.categories ?? []) category.run(t, c);
    const link = this.db.prepare("INSERT INTO links VALUES (?, ?, ?, ?)");
    for (const l of facts.links) link.run(t, l.target, l.kind, l.depth ?? null);
    const drop = this.db.prepare("INSERT INTO drops VALUES (?, ?, ?, ?, ?, ?)");
    for (const d of facts.drops) drop.run(t, d.version ?? null, d.item, d.quantity ?? null, d.rarity ?? null, d.rate ?? null);
    const req = this.db.prepare("INSERT INTO requirements VALUES (?, ?, ?, ?, ?)");
    for (const r of facts.requirements) req.run(t, r.type, r.name, r.level, r.boostable === undefined ? null : Number(r.boostable));
    const section = this.db.prepare("INSERT INTO sections (title, idx, heading, path, level, chars, text, out_of_date) VALUES (?, ?, ?, ?, ?, ?, ?, ?)");
    for (const s of sections) {
      const own = ownText(text, s);
      // Headings with nothing under them but subsections would only add noise to full-text results.
      if (own) section.run(t, s.index, s.heading, s.path, s.level, own.length, own, Number(stale.has(s.index)));
    }
    const skill = entry.folder === "guides/training" ? guideSkill(t) : null;
    if (skill) {
      const method = this.db.prepare("INSERT INTO training_methods VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)");
      for (const m of trainingMethods(text)) {
        method.run(t, skill, m.section, m.method, m.levels, m.minLevel, m.maxLevel, m.xpPerHour, m.xpRate, m.details, Number(m.outOfDate));
      }
    }
    const place = this.db.prepare("INSERT INTO places VALUES (?, ?, ?, ?, ?, ?)");
    for (const p of places) place.run(t, p.version ?? null, p.x, p.y, p.plane, p.mapId ?? null);
    if (t === QUEST_GUIDE) {
      const step = this.db.prepare("INSERT INTO quest_order VALUES (?, ?, ?, ?, ?)");
      for (const q of questOrder(text)) step.run(q.position, q.quest, q.questPoints, q.notes, q.location);
    }
  }

  /** Saves what's been written so far, so an interrupted sync can carry on from here. */
  commit() {
    this.db.exec("COMMIT");
    this.db.exec("BEGIN");
  }

  /** Points links and drops written as redirects (e.g. "DS2") at the page they redirect to, then saves. */
  close() {
    for (const [table, col] of RESOLVABLE) {
      // Undo earlier syncs' resolutions first, since their redirects may have changed.
      this.db.exec(`
        UPDATE ${table} SET ${col} = (SELECT written FROM resolved WHERE tbl = '${table}' AND row = ${table}.rowid)
        WHERE rowid IN (SELECT row FROM resolved WHERE tbl = '${table}');
        DELETE FROM resolved WHERE tbl = '${table}';
        INSERT INTO resolved SELECT '${table}', rowid, ${col} FROM ${table}
        WHERE ${col} NOT IN (SELECT title FROM pages) AND ${col} IN (SELECT alias FROM aliases);
        UPDATE ${table} SET ${col} = (SELECT title FROM aliases WHERE alias = ${table}.${col} LIMIT 1)
        WHERE rowid IN (SELECT row FROM resolved WHERE tbl = '${table}');`);
    }
    // Redirects that differ only in case ("ADDRESS FORM", "Address Form") are one alias here, since the
    // column ignores case; keep one row each so queries joining aliases don't repeat pages.
    this.db.exec("DELETE FROM aliases WHERE rowid NOT IN (SELECT MIN(rowid) FROM aliases GROUP BY alias, title)");
    this.db.exec("COMMIT");
    this.db.exec("ANALYZE");
    this.db.close();
  }

  /** Abandons the changes since open/create. */
  abort() {
    this.db.exec("ROLLBACK");
    this.db.close();
  }
}
