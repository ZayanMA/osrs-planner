/**
 * Checks that incremental syncs keep the mirror (markdown files, index and wiki.db) in step with
 * the wiki: `npm run wiki:test`.
 *
 * Runs the real sync code against a small fake wiki, served by stubbing fetch, in a temporary data
 * folder. After each round of edits, moves, deletions and redirect changes it runs an incremental
 * sync, then a fresh full sync of the same revisions, and fails if the two copies differ.
 */
import { mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { DatabaseSync } from "node:sqlite";
import os from "node:os";
import path from "node:path";
import type { ApiPage } from "./api.js";
import type { IndexEntry, WikiIndex } from "./mirror.js";

const tmp = await mkdtemp(path.join(os.tmpdir(), "osrs-wiki-test-"));
// Before the app's modules load: config reads DATA_DIR once, and dotenv doesn't override it.
process.env.DATA_DIR = tmp;
const { syncWiki } = await import("./sync.js");
const { dbIsCurrent, dbPath } = await import("./db.js");
const { WIKI_DIR, INDEX_FILE } = await import("./mirror.js");
const { wikiStatus } = await import("./service.js");

// --- The fake wiki ---------------------------------------------------------------------------

interface FakePage {
  pageid: number;
  revid: number;
  content: string;
  categories: string[];
  /** Set when the page is a redirect. */
  target?: string;
}

interface FakeChange {
  type: "edit" | "new" | "log";
  title: string;
  revid: number;
  timestamp: string;
  redirect?: boolean;
  logparams?: { target_title?: string };
}

class FakeWiki {
  pages = new Map<string, FakePage>();
  changes: FakeChange[] = [];
  /** Fail this many title fetches from now (counting down; the one reaching 0 fails). */
  failIn?: number;
  private nextId = 1;
  private nextRev = 1000;
  // Each change gets its own millisecond, so recent changes sort the way the real feed does.
  private clock = Date.now();

  private stamp() {
    this.clock = Math.max(this.clock + 1, Date.now());
    return new Date(this.clock).toISOString();
  }

  private record(change: Omit<FakeChange, "timestamp">) {
    this.changes.push({ ...change, timestamp: this.stamp() });
  }

  /** Creates or edits a page. */
  set(title: string, content: string, categories: string[] = []) {
    const old = this.pages.get(title);
    const revid = this.nextRev++;
    this.pages.set(title, { pageid: old?.pageid ?? this.nextId++, revid, content, categories });
    this.record({ type: old ? "edit" : "new", title, revid });
  }

  /** Creates a redirect, or points an existing page or redirect somewhere else. */
  redirect(title: string, target: string) {
    const old = this.pages.get(title);
    const revid = this.nextRev++;
    this.pages.set(title, { pageid: old?.pageid ?? this.nextId++, revid, content: `#REDIRECT [[${target}]]`, categories: [], target });
    this.record({ type: old ? "edit" : "new", title, revid, redirect: true });
  }

  /** Moves a page, leaving a redirect behind as the wiki does by default. */
  move(from: string, to: string, leaveRedirect = true) {
    const page = this.pages.get(from)!;
    this.pages.delete(from);
    // A move adds a null revision to the moved page.
    this.pages.set(to, { ...page, revid: this.nextRev++ });
    this.record({ type: "log", title: from, revid: 0, logparams: { target_title: to } });
    if (leaveRedirect) this.pages.set(from, { pageid: this.nextId++, revid: this.nextRev++, content: `#REDIRECT [[${to}]]`, categories: [], target: to });
  }

  delete(title: string) {
    this.pages.delete(title);
    this.record({ type: "log", title, revid: 0 });
  }

  private latest() {
    return Math.max(0, ...[...this.pages.values()].map((p) => p.revid));
  }

  private full(title: string): ApiPage {
    const p = this.pages.get(title)!;
    const redirects = [...this.pages].filter(([, r]) => r.target === title).map(([t]) => ({ title: t }));
    return {
      pageid: p.pageid, title,
      revisions: [{ revid: p.revid, slots: { main: { content: p.content } } }],
      ...(p.categories.length ? { categories: p.categories.map((c) => ({ title: `Category:${c}` })) } : {}),
      ...(redirects.length ? { redirects } : {}),
    };
  }

  /** Answers one api.php query, as much of the API as the sync uses. */
  answer(q: URLSearchParams): unknown {
    if (q.get("list") === "recentchanges") {
      if (q.get("rclimit") === "1") return { query: { recentchanges: [{ revid: this.latest() }] } };
      const since = q.get("rcend")!;
      const recent = this.changes.filter((c) => c.timestamp >= since).reverse();
      return { query: { recentchanges: recent } };
    }
    if (q.get("meta") === "siteinfo") return { query: { statistics: { articles: this.pages.size } } };

    if (q.get("generator") === "allpages") {
      const titles = [...this.pages.keys()].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
      if (q.get("prop") === "info") {
        // Comparing every page's revision: redirects included, no content.
        const pages = titles.map((t) => {
          const p = this.pages.get(t)!;
          return { pageid: p.pageid, title: t, lastrevid: p.revid, ...(p.target ? { redirect: true } : {}) };
        });
        return { batchcomplete: true, query: { pages } };
      }
      // The full download: content pages only, 50 at a time.
      const content = titles.filter((t) => !this.pages.get(t)!.target);
      const from = q.get("gapcontinue");
      const start = from ? content.indexOf(from) : 0;
      const limit = Number(q.get("gaplimit"));
      const next = content[start + limit];
      return {
        batchcomplete: true,
        query: { pages: content.slice(start, start + limit).map((t) => this.full(t)) },
        ...(next ? { continue: { gapcontinue: next, continue: "gapcontinue||" } } : {}),
      };
    }

    if (q.has("titles")) {
      if (this.failIn !== undefined && --this.failIn <= 0) {
        this.failIn = undefined;
        return null;
      }
      const out = new Map<string, ApiPage>();
      for (const title of q.get("titles")!.split("|")) {
        const p = this.pages.get(title);
        // redirects=1 swaps a redirect for the page it points to.
        const resolved = p?.target && q.get("redirects") ? p.target : title;
        if (!this.pages.has(resolved)) out.set(resolved, { title: resolved, missing: true });
        else out.set(resolved, this.full(resolved));
      }
      return { batchcomplete: true, query: { pages: [...out.values()] } };
    }
    throw new Error(`The fake wiki can't answer ${q}`);
  }
}

const wiki = new FakeWiki();
globalThis.fetch = (async (input: string | URL | Request) => {
  const body = wiki.answer(new URL(String(input)).searchParams);
  return body === null ? new Response("injected failure", { status: 400 }) : Response.json(body);
}) as typeof fetch;

// --- Fixture pages ---------------------------------------------------------------------------

const quest = (name: string, requirements: string, requiredFor = "") => `{{Infobox Quest
|name = ${name}
|members = Yes
}}
'''${name}''' is a quest.
{{Quest details
|difficulty = Experienced
|length = Long
|requirements = ${requirements}
}}
==Rewards==
{{Quest rewards
|qp = 2
}}
==Required for completing==
${requiredFor}
`;

const monster = (name: string, combat: number, location: string, drops: string[]) => `{{Infobox Monster
|name = ${name}
|combat = ${combat}
|members = No
|location = ${location}
}}
A '''${name}''' is a monster.
==Drops==
{{DropsTableHead}}
${drops.map((d) => `{{DropsLine|name=${d}|quantity=1|rarity=1/128}}`).join("\n")}
{{DropsTableBottom}}
`;

const item = (name: string, extra = "") => `{{Infobox Item
|name = ${name}
|members = Yes
|tradeable = Yes${extra}
}}
The '''${name}''' is an item.
`;

const FILLERS = 600;
const filler = (n: number) => `Filler item ${String(n).padStart(3, "0")}`;

wiki.set("Dragon Slayer I", quest("Dragon Slayer I", "* {{SCP|Quest|32}} [[quest points]]\n* [[Rune Mysteries]]", "* [[DS2]]"), ["Quests"]);
wiki.set("Dragon Slayer II", quest("Dragon Slayer II", "* {{SCP|Magic|75}}\n* [[DS1]]\n* [[Lost City]]"), ["Quests"]);
wiki.set("Rune Mysteries", quest("Rune Mysteries", "None"), ["Quests"]);
wiki.set("Green dragon", monster("Green dragon", 79, "[[Taverley Dungeon]]", ["Dragon bones", "Green dragonhide", "Whip"]), ["Dragons"]);
wiki.set("Taverley Dungeon", "{{Infobox Location\n|name = Taverley Dungeon\n|members = Yes\n}}\nHome to the [[Green dragon]], which can drop a [[Whip]].\n", ["Dungeons"]);
wiki.set("Abyssal whip", item("Abyssal whip", "\n|weight = 0.453"), ["Weapon slot items"]);
wiki.set("Old sword", item("Old sword"), []);
wiki.set("Fishing trawler", "{{Infobox Activity\n|name = Fishing trawler\n|members = Yes\n}}\nA fishing minigame.\n", ["Minigames"]);
wiki.set("Quest points", "'''Quest points''' are earned by completing quests such as [[Dragon Slayer I]].\n", ["Quests"]);
wiki.redirect("DS1", "Dragon Slayer I");
wiki.redirect("Green dragons", "Green dragon");
wiki.redirect("Whip", "Abyssal whip");
wiki.redirect("Lost City", "Rune Mysteries");
for (let n = 1; n <= FILLERS; n++) wiki.set(filler(n), item(filler(n), `\n|weight = ${n}`), ["Fishing"]);
// The copy starts from a full download, so these needn't show up as recent changes.
wiki.changes = [];

// --- Comparing two copies --------------------------------------------------------------------

const TABLES = ["pages", "aliases", "fields", "categories", "links", "drops", "requirements"];

interface Snapshot {
  files: Map<string, string>;
  index: Map<string, string>;
  tables: Map<string, string[]>;
}

async function snapshot(): Promise<Snapshot> {
  const files = new Map<string, string>();
  for (const entry of await readdir(WIKI_DIR, { recursive: true, withFileTypes: true })) {
    if (!entry.isFile() || !entry.name.endsWith(".md")) continue;
    const file = path.join(entry.parentPath, entry.name);
    files.set(path.relative(WIKI_DIR, file).replace(/\\/g, "/"), await readFile(file, "utf8"));
  }
  const raw = JSON.parse(await readFile(path.join(WIKI_DIR, INDEX_FILE), "utf8")) as WikiIndex;
  // Alias order is whatever the wiki returned and means nothing.
  const index = new Map(raw.pages.map((e) => [e.title, JSON.stringify({ ...e, aliases: [...e.aliases].sort() })]));
  const db = new DatabaseSync(dbPath(), { readOnly: true });
  const tables = new Map(TABLES.map((t) => [t, db.prepare(`SELECT * FROM ${t}`).all().map((r) => JSON.stringify(Object.values(r))).sort()]));
  db.close();
  return { files, index, tables };
}

/** Rows in a but not b, counting duplicates. */
function minus(a: string[], b: string[]): string[] {
  const left = new Map<string, number>();
  for (const r of b) left.set(r, (left.get(r) ?? 0) + 1);
  return a.filter((r) => {
    const n = left.get(r) ?? 0;
    if (n) left.set(r, n - 1);
    return !n;
  });
}

let failures = 0;

function fail(message: string) {
  failures++;
  console.log(`    FAIL ${message}`);
}

function check(ok: boolean, message: string) {
  if (!ok) fail(message);
}

/** Reports every way the incrementally synced copy differs from a fresh full sync. */
function compare(inc: Snapshot, full: Snapshot) {
  const before = failures;
  const show = (rows: string[]) => rows.slice(0, 5).join("\n           ") + (rows.length > 5 ? `\n           …and ${rows.length - 5} more` : "");
  for (const [what, a, b] of [["file", inc.files, full.files], ["index entry", inc.index, full.index]] as const) {
    const extra = [...a.keys()].filter((k) => !b.has(k));
    const missing = [...b.keys()].filter((k) => !a.has(k));
    const differ = [...a.keys()].filter((k) => b.has(k) && a.get(k) !== b.get(k));
    if (extra.length) fail(`${what}s only in the incremental copy:\n           ${show(extra)}`);
    if (missing.length) fail(`${what}s missing from the incremental copy:\n           ${show(missing)}`);
    for (const k of differ.slice(0, 5)) fail(`${what} differs: ${k}\n           incremental: ${a.get(k)!.slice(0, 300)}\n           full:        ${b.get(k)!.slice(0, 300)}`);
  }
  for (const t of TABLES) {
    const extra = minus(inc.tables.get(t)!, full.tables.get(t)!);
    const missing = minus(full.tables.get(t)!, inc.tables.get(t)!);
    if (extra.length) fail(`${t}: rows only in the incremental copy:\n           ${show(extra)}`);
    if (missing.length) fail(`${t}: rows missing from the incremental copy:\n           ${show(missing)}`);
  }
  if (failures === before) console.log("    incremental copy matches a fresh full sync");
}

/** The index, files and database agree on which pages the copy has. */
async function checkConsistent() {
  const { files, index, tables } = await snapshot();
  const entries = [...index.values()].map((e) => JSON.parse(e) as IndexEntry);
  const rows = new Set(tables.get("pages")!.map((r) => (JSON.parse(r) as string[])[0]));
  check(entries.length === rows.size && entries.every((e) => rows.has(e.title)), `index has ${entries.length} pages, database ${rows.size}`);
  check(entries.length === files.size && entries.every((e) => files.has(e.path)), `index has ${entries.length} pages, folders ${files.size} files`);
}

async function incrementalThenFull(label: string) {
  console.log(`  ${label}`);
  const result = await syncWiki();
  check(result.mode === "incremental", `expected an incremental sync, got ${result.mode}`);
  await checkConsistent();
  const inc = await snapshot();
  await syncWiki({ full: true });
  compare(inc, await snapshot());
  return inc;
}

const query = <T>(sql: string, ...params: string[]) => {
  const db = new DatabaseSync(dbPath(), { readOnly: true });
  try {
    return db.prepare(sql).all(...params) as T[];
  } finally {
    db.close();
  }
};

const setSyncedAt = async (iso: string) => {
  const file = path.join(WIKI_DIR, INDEX_FILE);
  const index = JSON.parse(await readFile(file, "utf8")) as WikiIndex;
  await writeFile(file, JSON.stringify({ ...index, syncedAt: iso }));
};

// --- The checks ------------------------------------------------------------------------------

try {
  console.log("Full sync of the fake wiki");
  await syncWiki({ full: true });
  await checkConsistent();
  check(query("SELECT 1 FROM pages").length === 9 + FILLERS, "every content page is in the database");

  console.log("Round 1, from recent changes: edits, a folder move, a page move, a deletion, new and replaced redirects");
  // An edit that changes fields, drops and links.
  wiki.set("Green dragon", monster("Green dragon", 80, "[[Taverley Dungeon]], [[Myths' Guild]]", ["Dragon bones", "Dragon dagger"]), ["Dragons"]);
  // An item that becomes discontinued moves folder.
  wiki.set("Old sword", item("Old sword"), ["Discontinued content"]);
  // A move that only changes case leaves a redirect differing only in case.
  wiki.move("Fishing trawler", "Fishing Trawler");
  wiki.delete("Quest points");
  // A new redirect, which Dragon Slayer I (not re-fetched) already links to.
  wiki.redirect("DS2", "Dragon Slayer II");
  // A redirect replaced by a real page, which Dragon Slayer II (not re-fetched) links to.
  wiki.set("Lost City", quest("Lost City", "* {{SCP|Crafting|31}}"), ["Quests"]);
  const r1 = await incrementalThenFull("incremental sync");
  check(r1.files.has("items/discontinued/Old sword.md") && !r1.files.has("items/other/Old sword.md"), "Old sword moved to items/discontinued");
  check(query<{ variant: string }>("SELECT variant FROM pages WHERE title = 'Old sword'")[0]?.variant === "discontinued", "Old sword's variant is discontinued");
  check(query("SELECT 1 FROM drops WHERE monster = 'Green dragon'").length === 2, "Green dragon's drops were replaced, not added to");

  console.log("Round 2, comparing every page (copy too old for recent changes): deleted and retargeted redirects");
  wiki.delete("Green dragons");
  wiki.redirect("Whip", "Old sword");
  wiki.set("Abyssal whip", item("Abyssal whip", "\n|weight = 0.5"), ["Weapon slot items"]);
  wiki.set("Myths' Guild", "{{Infobox Location\n|name = Myths' Guild\n|members = Yes\n}}\nA guild.\n", ["Guilds", "Dungeons"]);
  wiki.delete("Rune Mysteries");
  await setSyncedAt(new Date(Date.now() - 30 * 86_400_000).toISOString());
  await incrementalThenFull("incremental sync (compare)");

  console.log("Round 3, an incremental sync that fails part way");
  for (let n = 1; n <= FILLERS; n++) wiki.set(filler(n), item(filler(n), `\n|weight = ${n + 0.5}`), ["Fishing"]);
  wiki.set("Dragon Slayer II", quest("Dragon Slayer II", "* {{SCP|Magic|75}}\n* [[DS1]]"), ["Quests"]);
  const tables = (await snapshot()).tables;
  // Batches of 50: fail the second, before anything is saved.
  wiki.failIn = 2;
  await syncWiki().then(() => fail("expected the sync to fail"), () => {});
  const after = (await snapshot()).tables;
  check(TABLES.every((t) => minus(tables.get(t)!, after.get(t)!).length === 0 && minus(after.get(t)!, tables.get(t)!).length === 0), "the database is unchanged after a failure before the first save");
  // Fail the twelfth, after the first ten batches were saved: the index and database still agree.
  wiki.failIn = 12;
  await syncWiki().then(() => fail("expected the sync to fail"), () => {});
  const saved = query<{ n: number }>("SELECT COUNT(*) AS n FROM fields WHERE field = 'weight' AND value LIKE '%.5' AND title LIKE 'Filler item%'")[0].n;
  check(saved === 500, `the first 500 changed pages were saved (got ${saved})`);
  const db = new DatabaseSync(dbPath(), { readOnly: true });
  const titles = new Set((db.prepare("SELECT title FROM pages").all() as { title: string }[]).map((r) => r.title));
  db.close();
  const index = JSON.parse(await readFile(path.join(WIKI_DIR, INDEX_FILE), "utf8")) as WikiIndex;
  check(index.pages.length === titles.size && index.pages.every((e) => titles.has(e.title)), "the index and database agree after the failure");
  await incrementalThenFull("incremental sync after the failures");

  console.log("Out-of-date databases");
  const set = (version: number) => {
    const db = new DatabaseSync(dbPath());
    db.exec(`PRAGMA user_version = ${version}`);
    db.close();
  };
  set(1);
  check(!dbIsCurrent(), "a database from an older schema isn't current");
  check((await wikiStatus()).needsDatabase, "the app says an older database needs a full sync");
  check((await syncWiki()).mode === "full", "a sync rebuilds an older database in full");
  check(dbIsCurrent(), "the rebuilt database is current");
  await rm(dbPath());
  check(!dbIsCurrent(), "a missing database isn't current");
  check((await wikiStatus()).needsDatabase, "the app says a missing database needs a full sync");
  check((await syncWiki()).mode === "full", "a sync rebuilds a missing database in full");
} finally {
  await rm(tmp, { recursive: true, force: true });
}

console.log(failures ? `\n${failures} check${failures === 1 ? "" : "s"} failed` : "\nAll checks passed");
process.exit(failures ? 1 : 0);
