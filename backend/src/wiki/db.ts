import { existsSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import path from "node:path";
import type { PageFacts } from "./facts.js";
import { WIKI_DIR, type IndexEntry } from "./mirror.js";
import type { FieldRow } from "./wikitext.js";

/**
 * The mirror as a SQLite database, for wiki_query: pages are nodes, links are typed edges, and
 * infobox fields, categories, drops and requirements are tables. Written alongside the markdown
 * files by every sync.
 */

export const DB_FILE = "wiki.db";
export const dbPath = (dir = WIKI_DIR) => path.join(dir, DB_FILE);

/** Bump when SCHEMA or what's extracted changes, so the next sync rebuilds the database from scratch. */
const SCHEMA_VERSION = 2;

/** Whether the mirror has a database an incremental sync can update. */
export function dbIsCurrent(dir = WIKI_DIR): boolean {
  if (!existsSync(dbPath(dir))) return false;
  // Not read-only: if a sync was killed mid-write, opening it has to roll back the unfinished transaction.
  const db = new DatabaseSync(dbPath(dir));
  try {
    return (db.prepare("PRAGMA user_version").get() as { user_version: number }).user_version === SCHEMA_VERSION;
  } finally {
    db.close();
  }
}

/** Shown to the model in wiki_query's description, so keep it accurate and short. */
export const SCHEMA = `
CREATE TABLE pages (title TEXT PRIMARY KEY COLLATE NOCASE, folder TEXT, url TEXT, summary TEXT, infobox TEXT, members INTEGER, variant TEXT);
CREATE TABLE aliases (alias TEXT COLLATE NOCASE, title TEXT COLLATE NOCASE);
CREATE TABLE fields (title TEXT COLLATE NOCASE, field TEXT COLLATE NOCASE, version TEXT, value TEXT, num REAL);
CREATE TABLE categories (title TEXT COLLATE NOCASE, category TEXT COLLATE NOCASE);
CREATE TABLE links (source TEXT COLLATE NOCASE, target TEXT COLLATE NOCASE, kind TEXT);
CREATE TABLE drops (monster TEXT COLLATE NOCASE, version TEXT, item TEXT COLLATE NOCASE, quantity TEXT, rarity TEXT, rate REAL);
CREATE TABLE requirements (title TEXT COLLATE NOCASE, type TEXT, name TEXT COLLATE NOCASE, level INTEGER, boostable INTEGER);
`.trim();

const INDEXES = `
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
`;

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
}

export class WikiDbWriter {
  private db: DatabaseSync;

  private constructor(file: string, create: boolean) {
    this.db = new DatabaseSync(file);
    if (create) this.db.exec(`${SCHEMA}\n${INDEXES}\nPRAGMA user_version = ${SCHEMA_VERSION};`);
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

  remove(title: string) {
    for (const [table, col] of [["pages", "title"], ["aliases", "title"], ["fields", "title"], ["categories", "title"], ["links", "source"], ["drops", "monster"], ["requirements", "title"]]) {
      this.db.prepare(`DELETE FROM ${table} WHERE ${col} = ?`).run(title);
    }
  }

  write({ entry, fields, facts }: PageRecord) {
    const t = entry.title;
    const members = fields.find((f) => f.field === "members")?.value;
    this.db.prepare("INSERT OR REPLACE INTO pages VALUES (?, ?, ?, ?, ?, ?, ?)").run(
      t, entry.folder, entry.url, entry.summary, entry.infobox ?? null,
      members === undefined ? null : /^y/i.test(members) ? 1 : /^n/i.test(members) ? 0 : null,
      variantOf(t, new Set(entry.categories ?? [])),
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
    const link = this.db.prepare("INSERT INTO links VALUES (?, ?, ?)");
    for (const l of facts.links) link.run(t, l.target, l.kind);
    const drop = this.db.prepare("INSERT INTO drops VALUES (?, ?, ?, ?, ?, ?)");
    for (const d of facts.drops) drop.run(t, d.version ?? null, d.item, d.quantity ?? null, d.rarity ?? null, d.rate ?? null);
    const req = this.db.prepare("INSERT INTO requirements VALUES (?, ?, ?, ?, ?)");
    for (const r of facts.requirements) req.run(t, r.type, r.name, r.level, r.boostable === undefined ? null : Number(r.boostable));
  }

  /** Saves what's been written so far, so an interrupted sync can carry on from here. */
  commit() {
    this.db.exec("COMMIT");
    this.db.exec("BEGIN");
  }

  /** Points links and drops written as redirects (e.g. "DS2") at the page they redirect to, then saves. */
  close() {
    const resolve = (table: string, col: string) => this.db.exec(`
      UPDATE ${table} SET ${col} = (SELECT title FROM aliases WHERE alias = ${table}.${col} LIMIT 1)
      WHERE ${col} NOT IN (SELECT title FROM pages) AND ${col} IN (SELECT alias FROM aliases)`);
    resolve("links", "target");
    resolve("drops", "item");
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
