/**
 * Checks that incremental syncs keep the mirror (markdown files, index and wiki.db) in step with
 * the wiki: `npm run wiki:test`.
 *
 * Runs the real sync code against a small fake wiki, served by stubbing fetch, in a temporary data
 * folder. After each round of edits, moves, deletions and redirect changes it runs an incremental
 * sync, then a fresh full sync of the same revisions, and fails if the two copies differ.
 */
import { createHash } from "node:crypto";
import { mkdir, mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { DatabaseSync } from "node:sqlite";
import os from "node:os";
import path from "node:path";
import type { ApiPage } from "./api.js";
import type { IndexEntry, WikiIndex } from "./mirror.js";
import type { Player } from "../osrs/player.js";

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
  /** Uploaded files (File: pages) by name, with their content. */
  files = new Map<string, string>();
  /** Image downloads served, by file name. */
  downloads: string[] = [];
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

    if (q.get("prop") === "imageinfo") {
      const pages = q.get("titles")!.split("|").map((title) => {
        const content = this.files.get(title.replace(/^File:/, ""));
        if (content === undefined) return { title, missing: true };
        const url = `https://oldschool.runescape.wiki/images/${encodeURIComponent(title.replace(/^File:/, ""))}`;
        return { title, imageinfo: [{ url, sha1: createHash("sha1").update(content).digest("hex") }] };
      });
      return { batchcomplete: true, query: { pages } };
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
  const url = new URL(String(input));
  if (url.pathname.startsWith("/images/")) {
    const name = decodeURIComponent(url.pathname.slice("/images/".length));
    const content = wiki.files.get(name);
    if (content === undefined) return new Response("no such file", { status: 404 });
    wiki.downloads.push(name);
    return new Response(content);
  }
  const body = wiki.answer(url.searchParams);
  return body === null ? new Response("injected failure", { status: 400 }) : Response.json(body);
}) as typeof fetch;

// --- Fixture pages ---------------------------------------------------------------------------

const quest = (name: string, requirements: string, requiredFor = "", details = "", walkthrough = "") => `{{Infobox Quest
|name = ${name}
|members = Yes
}}
'''${name}''' is a quest.
{{Quest details
|difficulty = Experienced
|length = Long
|requirements = ${requirements}${details}
}}
${walkthrough}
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

const agilityGuide = (falador: string) => `'''Agility training''' is about obstacle courses.
==Fastest experience==
===Levels 1–20: Questing===
Do [[The Tourist Trap]] for early levels.
===Levels 47–62: Wilderness Agility Course===
Around 45,000-50,000 experience per hour.
==Rooftop courses==
{{obsolete|Rates changed with the latest update.}}
{| class="wikitable"
! Agility levels !! Course !! Agility XP/h
|-
| 40–50 || [[Canifis]] || 14,000–17,000
|-
| 50–60 || [[Falador]] || ${falador}
|-
| 60–70 || [[Seers' Village]] || Teleport:<br>50,000–56,000
|}
`;

const questGuide = (quests: string[]) => `The '''optimal quest guide''' lists quests in order.
==Guide==
{| class="wikitable"
! Quest !! Quest <br>points !! Total <br>QP !! Additional info !! Location
${quests.map((q) => `|-\n|[[${q}]]\n|1\n|Do it early.\n|[[Lumbridge]]`).join("\n")}
|}
`;

const FILLERS = 600;
const filler = (n: number) => `Filler item ${String(n).padStart(3, "0")}`;

wiki.set("Dragon Slayer I", quest("Dragon Slayer I", "* {{SCP|Quest|32}} [[quest points]]\n* [[Rune Mysteries]]",
  "* [[DS2]] (completion of [[Monkey Madness I]] may be used instead)",
  "\n|start = Talk to the [[Guildmaster]] in the [[Champions' Guild]].\n|startmap = 3191,3362" +
  "\n|items = *[[Dramen staff|Dramen]] or [[Lunar staff]]\n*2,000 [[coins]]\n*[[Anti-dragon shield]] (obtainable during the quest)" +
  "\n|recommended = *{{SCP|Combat|45|link=yes}}\n|kills = *[[Elvarg]] ''(level 83)''"), ["Quests"]);
// A miniquest with no quick guide: its steps come from the walkthrough on its own page.
wiki.set("Hidden Path", quest("Hidden Path", "None", "", "", `==Walkthrough==
===Start===
[[File:Oracle chathead.png|left|80px]]
Speak to the [[Oracle]] on [[Ice Mountain]]. She asks you to find a path.

{{Map|name=Oracle|x:3013,y:3501|plane=0}}
Walk north and search the bush.
===End===
Return to the Oracle to finish the miniquest.
`), ["Miniquests"]);
// Prerequisites of prerequisites are nested under the quest needing them.
wiki.set("Dragon Slayer II", quest("Dragon Slayer II",
  "* {{SCP|Magic|75}}\n* Completion of the following quests:\n** [[DS1]]\n*** [[Cook's Assistant]]\n** [[Lost City]]\n* The ability to defeat [[Elvarg]] with [[Melee]] or [[Magic]]"), ["Quests"]);
wiki.set("Rune Mysteries", quest("Rune Mysteries", "None"), ["Quests"]);
wiki.set("Green dragon", monster("Green dragon", 79, "[[Taverley Dungeon]]", ["Dragon bones", "Green dragonhide", "Whip"]), ["Dragons"]);
wiki.set("Taverley Dungeon", "{{Obsolete|update=Update:Taverley rework}}\n{{Infobox Location\n|name = Taverley Dungeon\n|members = Yes\n}}\nHome to the [[Green dragon]], which can drop a [[Whip]].\n", ["Dungeons"]);
wiki.set("Abyssal whip", item("Abyssal whip", "\n|weight = 0.453"), ["Weapon slot items"]);
wiki.set("Old sword", item("Old sword"), []);
wiki.set("Fishing trawler", "{{Infobox Activity\n|name = Fishing trawler\n|members = Yes\n}}\nA fishing minigame.\n", ["Minigames"]);
wiki.set("Quest points", "'''Quest points''' are earned by completing quests such as [[Dragon Slayer I]].\n", ["Quests"]);
wiki.set("Agility training", agilityGuide("29,000–34,000"), ["Training guides"]);
wiki.set("Optimal quest guide", questGuide(["Cook's Assistant", "Rune Mysteries", "Dragon Slayer I"]), ["Guides", "Quests"]);
const npc = (name: string, map: string) => `{{Infobox NPC\n|name = ${name}\n|members = No\n|map = ${map}\n}}\n'''${name}''' is an NPC.\n`;
wiki.set("Oziach", npc("Oziach", "{{Map|name=Oziach|3070,3517|mtype=pin}}"), ["Quest NPCs"]);
wiki.set("Duke Horacio", npc("Duke Horacio", "{{Map|name=Duke Horacio|3210,3222|plane=1|mtype=pin}}"), ["Quest NPCs"]);
wiki.set("Oracle", npc("Oracle", "{{Map|x=3013|y=3501|mtype=pin}}"), ["Quest NPCs"]);
const quickGuide = (oziachChat: string, mazeImage = "[[File:Melzar's Maze map.png|thumb|A map of the maze]]") => `{{Quick Guide}}
==Details==
{{Quest details page|Dragon Slayer I}}

==Walkthrough==
===Beginning===
'''Recommended:''' ''[[Amulet of glory]] (members)''

{{Checklist|
*Talk to the [[Guildmaster]] in the [[Champions' Guild]]. {{Chat option|2Can I have a quest?}}
*Talk to [[Oziach]] in [[Edgeville]]. {{Chat option|${oziachChat}}}
*Speak to [[Duke Horacio]] on the {{FloorNumber|uk=1}} of [[Lumbridge Castle]]. Then talk to the Guildmaster again.
**''(Optional)'' Bring an [[anti-dragon shield]].
}}

===Map pieces===
'''Items required:''' ''[[Silk]], [[lobster pot]], 2,000 coins, and [[Wizard's mind bomb]]''
${mazeImage}
{{Checklist|
*Talk to [[Oracle]] on [[Ice Mountain]]. {{Chat option|1I seek a piece of the map.|accept}}
*'''Congratulations, quest complete!'''
}}

==Rewards==
{{Quest rewards page|Dragon Slayer I}}
`;
wiki.set("Dragon Slayer I/Quick guide", quickGuide("1Can you sell me a rune platebody?|3A dragon, that sounds like fun."), ["Quick guides"]);
wiki.files.set("Melzar's Maze map.png", "maze map, version 1");
// A second guide, so several quests can be tracked at once.
wiki.set("Rune Mysteries/Quick guide", `{{Quick Guide}}
==Walkthrough==
===Start===
{{Checklist|
*Talk to [[Duke Horacio]] in [[Lumbridge Castle]].
*Take the air talisman to the [[Oracle]].
*'''Congratulations, quest complete!'''
}}
`, ["Quick guides"]);
// A quick guide with the wiki's awkward lines: a filler step, an item list with a choice and a run of
// words sharing a noun, an aside on its own line and a note indented under a step.
wiki.set("Golem Trouble/Quick guide", `{{Quick Guide}}
==Walkthrough==
===The golems===
'''Items required:''' ''Tele Grab runes, needle and thread, ranged weapon and ammo OR runes for magic, crush, slash and stab weapon.''
* Take all required items with you.
* Talk to [[Oracle]] on [[Ice Mountain]].
* '''''(You can find a bronze pickaxe south of the cave)'''''
* Kill the golems.
*:'''Note:''' The door can stick.
* ''' Congratulations, quest complete!'''
`, ["Quick guides"]);
wiki.redirect("DS1", "Dragon Slayer I");
wiki.redirect("Green dragons", "Green dragon");
wiki.redirect("Whip", "Abyssal whip");
wiki.redirect("Lost City", "Rune Mysteries");
for (let n = 1; n <= FILLERS; n++) wiki.set(filler(n), item(filler(n), `\n|weight = ${n}`), ["Fishing"]);
// The copy starts from a full download, so these needn't show up as recent changes.
wiki.changes = [];

// --- Comparing two copies --------------------------------------------------------------------

const TABLES = ["pages", "aliases", "fields", "categories", "links", "drops", "requirements", "sections", "training_methods", "quest_order"];
/** Columns to compare, where not all of them: section ids depend on the order rows were written. */
const COLUMNS: Record<string, string> = { sections: "title, idx, heading, path, level, chars, text, out_of_date" };

interface Snapshot {
  files: Map<string, string>;
  index: Map<string, string>;
  tables: Map<string, string[]>;
}

async function snapshot(): Promise<Snapshot> {
  const files = new Map<string, string>();
  for (const entry of await readdir(WIKI_DIR, { recursive: true, withFileTypes: true })) {
    if (!entry.isFile() || entry.name === INDEX_FILE || entry.name.startsWith("wiki.db")) continue;
    const file = path.join(entry.parentPath, entry.name);
    files.set(path.relative(WIKI_DIR, file).replace(/\\/g, "/"), await readFile(file, "utf8"));
  }
  const raw = JSON.parse(await readFile(path.join(WIKI_DIR, INDEX_FILE), "utf8")) as WikiIndex;
  // Alias order is whatever the wiki returned and means nothing.
  const index = new Map(raw.pages.map((e) => [e.title, JSON.stringify({ ...e, aliases: [...e.aliases].sort() })]));
  const db = new DatabaseSync(dbPath(), { readOnly: true });
  const tables = new Map(TABLES.map((t) => [t, db.prepare(`SELECT ${COLUMNS[t] ?? "*"} FROM ${t}`).all().map((r) => JSON.stringify(Object.values(r))).sort()]));
  // The full-text index must match the sections it indexes, however the rows got there.
  db.close();
  const rw = new DatabaseSync(dbPath());
  try {
    rw.exec("INSERT INTO sections_fts(sections_fts, rank) VALUES ('integrity-check', 1)");
  } catch (err) {
    fail(`the full-text index is out of step with sections: ${err instanceof Error ? err.message : err}`);
  } finally {
    rw.close();
  }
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
  const pages = [...files.keys()].filter((f) => f.endsWith(".md"));
  const rows = new Set(tables.get("pages")!.map((r) => (JSON.parse(r) as string[])[0]));
  check(entries.length === rows.size && entries.every((e) => rows.has(e.title)), `index has ${entries.length} pages, database ${rows.size}`);
  check(entries.length === pages.length && entries.every((e) => files.has(e.path)), `index has ${entries.length} pages, folders ${pages.length} markdown files`);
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
  check(query("SELECT 1 FROM pages").length === 18 + FILLERS, "every content page is in the database");
  const methods = query<{ method: string; min_level: number; max_level: number | null; xp_rate: number | null }>(
    "SELECT method, min_level, max_level, xp_rate FROM training_methods WHERE skill = 'Agility' ORDER BY min_level, method");
  check(methods.length === 5, `Agility training has 5 methods (got ${methods.length})`);
  check(methods.some((m) => m.method === "Wilderness Agility Course" && m.min_level === 47 && m.max_level === 62 && m.xp_rate === 50_000), "a method from a 'Levels 47–62' heading, with its XP/h from the text");
  check(methods.some((m) => m.method === "Seers' Village" && m.xp_rate === 56_000), "a method from a table row, with a line break in its XP/h cell");
  const order = query<{ position: number; quest: string; quest_points: number; location: string }>("SELECT position, quest, quest_points, location FROM quest_order ORDER BY position");
  check(order.map((q) => q.quest).join(",") === "Cook's Assistant,Rune Mysteries,Dragon Slayer I", "the optimal quest guide's order is in quest_order");
  check(order.every((q) => q.quest_points === 1 && q.location === "Lumbridge"), "quest_order lines up columns despite the missing Total QP cells");
  const links = (source: string, kind: string) =>
    query<{ target: string; depth: number | null }>("SELECT target, depth FROM links WHERE source = ? AND kind = ? ORDER BY target", source, kind)
      .map((l) => (l.depth === null ? l.target : `${l.target}@${l.depth}`)).join(",");
  check(links("Dragon Slayer II", "requires") === "Cook's Assistant@2,Dragon Slayer I@1,Elvarg@1,Melee@1,Rune Mysteries@1",
    `direct requirements have depth 1 and nested ones 2 (got ${links("Dragon Slayer II", "requires")})`);
  check(links("Dragon Slayer II", "alternative") === "Magic@1", "a requirement after 'or' is an alternative, not a requirement");
  check(links("Dragon Slayer I", "required_for") === "DS2" && links("Dragon Slayer I", "alternative") === "Monkey Madness I",
    "a quest that 'may be used instead' is an alternative, not something this quest is required for");
  const intro = query<{ path: string }>("SELECT s.path FROM sections_fts JOIN sections s ON s.id = sections_fts.rowid WHERE sections_fts MATCH 'tourist trap'");
  check(intro.length === 1 && intro[0].path === "Fastest experience > Levels 1–20: Questing", "full-text search finds the section and its heading path");
  const stale = query<{ method: string }>("SELECT method FROM training_methods WHERE out_of_date = 1 ORDER BY method").map((m) => m.method).join(",");
  check(stale === "Canifis,Falador,Seers' Village", `methods under an out-of-date notice are flagged, and only those (got ${stale})`);
  check(query<{ out_of_date: string }>("SELECT out_of_date FROM pages WHERE title = 'Agility training'")[0]?.out_of_date === "Rooftop courses", "a page names its out-of-date sections");
  check(query<{ out_of_date: string }>("SELECT out_of_date FROM pages WHERE title = 'Taverley Dungeon'")[0]?.out_of_date === "whole page"
    && query("SELECT 1 FROM sections WHERE title = 'Taverley Dungeon' AND out_of_date = 0").length === 0, "a notice in the introduction covers the whole page");
  check(query("SELECT 1 FROM pages WHERE out_of_date IS NOT NULL").length === 2, "pages without a notice aren't out of date");
  const { readWiki } = await import("./local.js");
  const rooftops = await readWiki("Agility training", { section: "Rooftop courses" });
  check("parts" in rooftops && /^Out of date: the wiki warns .*Reason: Rates changed/m.test(rooftops.parts[0].content), "the notice is in the section's text");

  console.log("Quest folders, quick guide steps, places and images");
  const read = (file: string) => readFile(path.join(WIKI_DIR, file), "utf8");
  const questDir = "quests/Dragon Slayer I";
  const guideMd = await read(`${questDir}/guide.md`);
  check((await read(`${questDir}/overview.md`)).includes("title: Dragon Slayer I\n"), "a quest's page is overview.md in its own folder");
  check(guideMd.includes('(options: 2 → "Can I have a quest?")') && guideMd.includes('(options: 1 → "Can you sell me a rune platebody?", 3 → "A dragon, that sounds like fun.")'),
    "dialogue options read as numbered options");
  const { chatOptions, chatText } = await import("./wikitext.js");
  check(chatText(chatOptions(["1", "2", "1"])) === "(options: 1, 2, 1)", "options the wiki gives only as numbers read as numbers, without empty quotes");
  check(guideMd.includes("on the 1st floor (UK) / 2nd floor (US) of [Lumbridge Castle](<Lumbridge Castle>)"), "a floor number names the floor in UK and US terms");
  check(guideMd.includes("[Oziach](<Oziach>)") && guideMd.includes("[Duke Horacio](<Duke Horacio>)") && guideMd.includes("[Oracle](<Oracle>)"), "the guide keeps its links");
  check(guideMd.includes("![A map of the maze](<images/Melzar's Maze map.png>)"), "an image is shown from the quest's images folder");
  check(guideMd.includes("[Dragon Slayer I](overview.md)"), "the details point to the quest's overview");
  const steps = JSON.parse(await read(`${questDir}/steps.json`)) as import("./questGuide.js").QuestSteps;
  const stepList = steps.stages.flatMap((st) => st.steps);
  check(stepList.map((st) => st.id).join() === "1,2,3,4,5", `steps are numbered through the guide (got ${stepList.map((st) => st.id).join()})`);
  check(JSON.stringify(stepList[1].chat) === JSON.stringify([{ key: "1", text: "Can you sell me a rune platebody?" }, { key: "3", text: "A dragon, that sounds like fun." }]) && !stepList[1].text.includes("options"),
    "a step's dialogue options are kept in order, out of its text");
  check(stepList[2].links.join() === "Duke Horacio,Lumbridge Castle,Anti-dragon shield,Guildmaster" && stepList[2].details[0] === "*(Optional)* Bring an anti-dragon shield.",
    `a step has its links, sub-points and the pages it names again without a link (got ${stepList[2].links.join()})`);
  check(stepList[3].chat.map((c) => c.key).join("") === "1✓", "accepting a quest is an option of its own");
  check(steps.stages[1].itemsRequired.join("|") === "Silk|lobster pot|2,000 coins|Wizard's mind bomb" && steps.stages[1].images[0]?.path === "images/Melzar's Maze map.png",
    `a stage has its items and images (got ${steps.stages[1].itemsRequired.join("|")})`);
  check(await read(`${questDir}/images/Melzar's Maze map.png`) === "maze map, version 1" && wiki.downloads.length === 1, "the guide's image is downloaded once");
  const places = JSON.parse(await read("places.json")) as Record<string, { x: number; y: number; plane: number }>;
  check(JSON.stringify(places.Oziach) === JSON.stringify({ x: 3070, y: 3517, plane: 0 }) && places["Duke Horacio"]?.plane === 1 && places.Oracle?.x === 3013,
    `places.json has each NPC's coordinates (got ${JSON.stringify(places)})`);
  check((await read("npcs/quest/Oziach.md")).includes("\nmap: 3070,3517,0\n"), "an NPC page keeps its map coordinates as a field");
  for (const name of ["Dragon Slayer I", "DS1", "quests/Dragon Slayer I", "quests/Dragon Slayer I.md"]) {
    const r = await readWiki(name);
    check(r.found && r.title === "Dragon Slayer I", `wiki_read("${name}") finds the quest`);
  }
  for (const name of ["Dragon Slayer I/Quick guide", "guides/quick-guides/Dragon Slayer I", "quests/Dragon Slayer I/guide.md"]) {
    const r = await readWiki(name);
    check(r.found && r.title === "Dragon Slayer I/Quick guide", `wiki_read("${name}") finds the quick guide`);
  }

  console.log("Quest details, walkthrough steps and awkward guide lines");
  const details = JSON.parse(await read(`${questDir}/details.json`)) as import("./questGuide.js").QuestDetails;
  check(details.start?.text === "Talk to the Guildmaster in the Champions' Guild." && details.start.links.join() === "Guildmaster,Champions' Guild"
    && JSON.stringify(details.start.map) === JSON.stringify({ x: 3191, y: 3362, plane: 0 }), `a quest's start is read with its map point (got ${JSON.stringify(details.start)})`);
  check(details.items.map((i) => `${i.text}${i.obtained ? " [obtained]" : ""}`).join("|") === "Dramen or Lunar staff|2,000 coins|Anti-dragon shield (obtainable during the quest) [obtained]"
    && details.items[0].links.join() === "Dramen staff,Lunar staff", `a quest's items are read, with what's obtained during it (got ${JSON.stringify(details.items)})`);
  check(details.recommended[0]?.text === "45 Combat" && details.kills[0]?.text === "Elvarg (level 83)", `recommended and kills are read (got ${JSON.stringify([details.recommended, details.kills])})`);
  const golem = JSON.parse(await read("quests/Golem Trouble/steps.json")) as import("./questGuide.js").QuestSteps;
  const golemSteps = golem.stages.flatMap((st) => st.steps);
  check(golem.stages[0].itemsRequired.join("|") === "Tele Grab runes|needle|thread|ranged weapon and ammo or runes for magic|crush, slash and stab weapon",
    `an item list keeps a choice and a run of words sharing a noun together (got ${golem.stages[0].itemsRequired.join("|")})`);
  check(golemSteps.map((st) => st.text).join("|") === "Talk to Oracle on Ice Mountain.|Kill the golems.|**Congratulations, quest complete!**",
    `filler, asides and notes aren't steps (got ${golemSteps.map((st) => st.text).join("|")})`);
  check(golemSteps[0].details.join("|") === "You can find a bronze pickaxe south of the cave" && golemSteps[1].details.join("|") === "**Note:** The door can stick.",
    `an aside and a note go with the step before (got ${JSON.stringify(golemSteps.map((st) => st.details))})`);
  const hidden = JSON.parse(await read("quests/Hidden Path/walkthrough.json")) as import("./questGuide.js").QuestSteps;
  check(hidden.stages.map((st) => `${st.heading}:${st.steps.length}`).join() === "Start:2,End:1" && hidden.stages[0].steps[0].links.includes("Oracle"),
    `a quest page's walkthrough becomes steps, a paragraph each (got ${JSON.stringify(hidden.stages.map((st) => st.steps.map((x) => x.text)))})`);
  check(hidden.stages.every((st) => !st.images.length && st.steps.every((x) => !x.images.length)), "a walkthrough's images are left out, since only a quick guide's are downloaded");
  const { questFilesToRefresh, QUEST_FILES_VERSION } = await import("./mirror.js");
  const synced = JSON.parse(await read("index.json")) as WikiIndex;
  check(synced.questFiles === QUEST_FILES_VERSION && questFilesToRefresh(synced).length === 0, "a sync records the version its quest files were written at");
  const older = questFilesToRefresh({ ...synced, questFiles: undefined });
  check(older.includes("Dragon Slayer I") && older.includes("Dragon Slayer I/Quick guide") && older.includes("Hidden Path") && !older.includes("Green dragon"),
    `a copy from an older version fetches its quest pages and quick guides again (got ${older.join()})`);

  console.log("Quest tracking");
  const quests = await import("../quests.js");
  const dsGuide = await quests.questGuide("DS1");
  const horacio = dsGuide?.stages[0].steps[2];
  check(dsGuide?.quest === "Dragon Slayer I" && dsGuide.total === 5, "a guide is found by alias");
  check(dsGuide?.questDetails?.items.length === 3 && !dsGuide.fromWalkthrough, "a guide carries the quest page's details");
  const hiddenGuide = await quests.questGuide("Hidden Path");
  check(hiddenGuide?.fromWalkthrough === true && hiddenGuide.total === 3 && quests.guideTitles().includes("Hidden Path"),
    "a quest with only a walkthrough has a guide, and is listed with the others");
  check(JSON.stringify(horacio?.location) === JSON.stringify({ title: "Duke Horacio", x: 3210, y: 3222, plane: 1 }) && horacio?.npcs.join() === "Duke Horacio",
    `a step's location is its NPC's coordinates (got ${JSON.stringify(horacio?.location)}, npcs ${horacio?.npcs})`);
  check(await quests.trackQuest("Some Player", "DS1") === "Dragon Slayer I", "tracking starts with the quest's title");
  await quests.tickSteps("Some Player", "Dragon Slayer I", ["2", "1"], true);
  await quests.tickSteps("Some Player", "Dragon Slayer I", ["2"], false);
  await quests.tickSteps("some_player", "Dragon Slayer I", ["2"], true);
  await quests.tickSteps("Some Player", "DS1", ["99"], true).then(() => fail("an unknown step is refused"), (err) => check(err instanceof quests.QuestError, "an unknown step is refused"));
  const trackingFile = (name: string) => path.join(tmp, "quest-tracking", `${name}.json`);
  const tracked = JSON.parse(await readFile(trackingFile("some-player"), "utf8")) as import("../quests.js").QuestTracking;
  check(tracked.tracked.map((q) => q.quest).join() === "Dragon Slayer I" && tracked.quests["Dragon Slayer I"].done.join() === "1,2", `ticks are saved in data/, in guide order (got ${JSON.stringify(tracked)})`);
  const { runTool } = await import("../tools.js");
  const toolRun = await runTool("quest_progress", {}, { username: "Some Player" });
  const progress = JSON.parse(toolRun.output) as import("../quests.js").QuestProgress;
  const ds = progress.quests[0];
  check(ds?.current !== null && ds.current.id === "3" && "location" in ds.current && ds.current.location?.title === "Duke Horacio" && ds.upcoming?.[0]?.id === "4" && ds.done === 2,
    `quest_progress gives the first unticked step with its location (got ${toolRun.output.slice(0, 300)})`);

  console.log("Several tracked quests and groups");
  // A file from before several quests could be tracked: its active quest becomes the first tracked one.
  await writeFile(trackingFile("old-timer"), JSON.stringify({ username: "Old Timer", active: "Dragon Slayer I", quests: { "Dragon Slayer I": { done: ["1"], startedAt: "2026-10-01T00:00:00Z", updatedAt: "2026-10-01T00:00:00Z" } } }));
  const migrated = await quests.getTracking("old timer");
  check(migrated.tracked.length === 1 && migrated.tracked[0].quest === "Dragon Slayer I" && migrated.tracked[0].addedAt === "2026-10-01T00:00:00Z" && migrated.groups.length === 0
    && migrated.quests["Dragon Slayer I"].done.join() === "1", `an old file's active quest becomes the first tracked quest, ticks kept (got ${JSON.stringify(migrated)})`);
  await quests.trackQuest("Old Timer", "Rune Mysteries");
  const rewritten = JSON.parse(await readFile(trackingFile("old-timer"), "utf8"));
  check(!("active" in rewritten) && rewritten.tracked.map((q: { quest: string }) => q.quest).join() === "Dragon Slayer I,Rune Mysteries", "the next save writes the new format");
  check(quests.migrateTracking({ username: "x", active: null, quests: {} }).tracked.length === 0, "an old file tracking nothing migrates to an empty list");

  // Two quests at once, each with its own ticks; ticking a quest that isn't tracked starts tracking it.
  await quests.tickSteps("Multi", "Rune Mysteries", ["1"], true);
  await quests.trackQuest("Multi", "DS1");
  await Promise.all([quests.tickSteps("Multi", "DS1", ["1"], true), quests.tickSteps("Multi", "DS1", ["2"], true), quests.tickSteps("Multi", "Rune Mysteries", ["2"], true)]);
  const asAccount = (levels: Record<string, number>, inProgress: string[] = [], completed: string[] = []) =>
    ({ username: "Multi", levels, combatLevel: 3, sources: { quests: "quest-state-exporter" }, quests: { completed, inProgress, notStarted: [] } }) as unknown as Player;
  let view = await quests.trackingOverview("Multi", { player: asAccount({}) });
  check(view.quests.map((q) => `${q.quest}@${q.current?.id}`).join() === "Rune Mysteries@3,Dragon Slayer I@3" && view.groups.length === 0,
    `each tracked quest keeps its own ticks and current step, in the order tracked, even when saved at once (got ${view.quests.map((q) => `${q.quest}@${q.current?.id}`)})`);
  await quests.untrackQuest("Multi", "Rune Mysteries");
  await quests.trackQuest("Multi", "Rune Mysteries");
  view = await quests.trackingOverview("Multi", { player: asAccount({}, ["Rune Mysteries", "Dragon Slayer I", "Cook's Assistant"]) });
  check(view.quests.find((q) => q.quest === "Rune Mysteries")?.done === 2, "untracking keeps a quest's ticks for when it's tracked again");
  check(view.inGame.length === 0 && view.quests.find((q) => q.quest === "Rune Mysteries")?.status === "in progress", "quests started in game and already tracked aren't offered again");
  await quests.untrackQuest("Multi", "Rune Mysteries");
  view = await quests.trackingOverview("Multi", { player: asAccount({}, ["Rune Mysteries", "Cook's Assistant"]) });
  check(view.inGame.join() === "Rune Mysteries", `a quest started in game but not tracked is offered, if it has a guide (got ${view.inGame})`);

  // A group with a sub-group that waits on a level.
  const vorkath = await quests.createGroup("Multi", { name: "Vorkath" }, ["DS1"]);
  const later = await quests.createGroup("Multi", { name: "After 60 Attack", parent: "vorkath", conditions: [{ type: "skill", skill: "Attack", level: 60 }] }, ["Rune Mysteries"]);
  await quests.createGroup("Multi", { name: "Deeper", parent: later.id }).then(() => fail("groups only nest one level"), (err) => check(err instanceof quests.QuestError, "groups only nest one level"));
  view = await quests.trackingOverview("Multi", { player: asAccount({ Attack: 52 }) });
  const sub = view.groups.find((g) => g.id === later.id);
  check(sub?.parent === vorkath.id && sub.state === "waiting" && sub.waitingFor.join() === "60 Attack (52)" && view.groups.find((g) => g.id === vorkath.id)?.state === "open",
    `a sub-group whose condition isn't met waits, with the reason (got ${JSON.stringify(sub)})`);
  view = await quests.trackingOverview("Multi", { player: asAccount({ Attack: 60 }) });
  check(view.groups.every((g) => g.state === "open"), "it opens once the account meets it");
  view = await quests.trackingOverview("Multi", { player: asAccount({ Attack: 60 }, [], ["Rune Mysteries"]) });
  check(view.groups.find((g) => g.id === later.id)?.state === "done" && view.groups.find((g) => g.id === vorkath.id)?.state === "open"
    && view.quests.find((q) => q.quest === "Rune Mysteries")?.finished === true, "a group whose quests are completed in game is done; its parent isn't until all of its quests are");
  const waitingRun = JSON.parse((await runTool("quest_progress", {}, { username: "Multi" })).output) as import("../quests.js").QuestProgress;
  check(waitingRun.quests.length === 2 && waitingRun.quests[0].quest === "Dragon Slayer I" && waitingRun.quests[0].group === "Vorkath" && waitingRun.quests[1].group === "Vorkath > After 60 Attack",
    `quest_progress lists every tracked quest with its group (got ${JSON.stringify(waitingRun.quests.map((q) => [q.quest, q.group, q.waitingFor]))})`);

  // Taking quests out: a removed sub-group's quests move up into its parent, and empty groups go.
  await quests.removeGroup("Multi", later.id);
  let file = await quests.getTracking("Multi");
  check(file.groups.map((g) => g.name).join() === "Vorkath" && file.tracked.every((q) => q.group === vorkath.id), "removing a sub-group moves its quests into the parent");
  await quests.trackQuest("Multi", "DS1", { group: null });
  await quests.trackQuest("Multi", "Rune Mysteries", { group: null });
  file = await quests.getTracking("Multi");
  check(file.groups.length === 0 && file.tracked.length === 2, "a group with nothing left in it goes, leaving the flat list");
  await quests.trackQuest("Multi", "Rune Mysteries", { group: "No such group" }).then(() => fail("an unknown group is refused"), (err) => check(err instanceof quests.QuestError, "an unknown group is refused"));

  // The AI's tool makes a group by name, with a condition.
  const grouped = await runTool("track_quest", { quest: "Rune Mysteries", group: "Later", groupConditions: [{ type: "combat", level: 40 }] }, { username: "Multi" });
  file = await quests.getTracking("Multi");
  check(grouped.ok && file.groups.length === 1 && file.groups[0].name === "Later" && file.groups[0].conditions?.[0].type === "combat"
    && file.tracked.find((q) => q.quest === "Rune Mysteries")?.group === file.groups[0].id, `track_quest puts a quest in a new group with a condition (got ${grouped.output.slice(0, 200)})`);
  const ticked = await runTool("track_quest", { quest: "DS1", done: ["3", "4"] }, { username: "Multi" });
  check(ticked.ok && (await quests.getTracking("Multi")).quests["Dragon Slayer I"].done.join() === "1,2,3,4", "track_quest ticks steps off");
  await runTool("track_quest", { quest: "Rune Mysteries", untrack: true }, { username: "Multi" });
  check((await quests.getTracking("Multi")).tracked.map((q) => q.quest).join() === "Dragon Slayer I", "track_quest stops tracking a quest");

  console.log("Plans and quest groups");
  const plans = await import("../plans.js");
  const { plan } = await plans.createPlan({
    title: "Towards Vorkath", goal: "Vorkath", username: "Planner",
    steps: [
      { id: "rm", text: "Complete Rune Mysteries", check: { type: "quest", quest: "Rune Mysteries" } },
      { id: "def", text: "Reach 20 Defence", check: { type: "skill", skill: "Defence", level: 20 } },
      { id: "att", text: "Reach 60 Attack", check: { type: "skill", skill: "Attack", level: 60 } },
      { id: "ds1", text: "Complete Dragon Slayer I", check: { type: "quest", quest: "DS1" } },
      { id: "cook", text: "Complete Cook's Assistant", check: { type: "quest", quest: "Cook's Assistant" } },
    ],
  });
  const planner = asAccount({ Attack: 52, Defence: 30 });
  const made = await quests.groupFromPlan("Planner", plan, planner);
  check(made.stages.map((s) => `${s.name}: ${s.quests}`).join(" | ") === "First: Rune Mysteries | After 60 Attack: Dragon Slayer I",
    `a plan's quests split into sub-groups at a level the account doesn't have (got ${JSON.stringify(made.stages)})`);
  check(made.stages[1]?.conditions.join() === "60 Attack" && made.stages[1].quests.join() === "Dragon Slayer I" && made.skipped.some((s) => s.quest === "Cook's Assistant"),
    `a met level doesn't split it, and a quest without a guide is left out (got ${JSON.stringify(made)})`);
  view = await quests.trackingOverview("Planner", { player: planner });
  const top = view.groups.find((g) => !g.parent);
  const subs = view.groups.filter((g) => g.parent === top?.id);
  check(top?.name === "Towards Vorkath" && top.plan === plan.id && subs.map((g) => `${g.name}:${g.state}`).join() === "First:open,After 60 Attack:waiting"
    && subs[1].waitingFor.join() === "60 Attack (52)", `the group is named after the plan and its later sub-group waits, with the reason (got ${JSON.stringify(view.groups)})`);
  check(view.quests.every((q) => q.planTitle === "Towards Vorkath" && q.plan?.id === plan.id), "each quest says which plan it came from");
  await quests.groupFromPlan("Planner", plan, planner);
  check((await quests.getTracking("Planner")).groups.length === 3, "making the group again replaces it rather than adding another");
  // A plan whose quests depend on a level step go by dependsOn instead of order.
  const deps = (await plans.createPlan({
    title: "By dependency", goal: "x", username: "Planner",
    steps: [
      { id: "att", text: "Reach 60 Attack", check: { type: "skill", skill: "Attack", level: 60 } },
      { id: "ds1", text: "Complete Dragon Slayer I", check: { type: "quest", quest: "Dragon Slayer I" }, dependsOn: ["att"] },
      { id: "rm", text: "Complete Rune Mysteries", check: { type: "quest", quest: "Rune Mysteries" } },
    ],
  })).plan;
  const byDeps = await quests.groupFromPlan("Planner", deps, planner);
  check(byDeps.stages.map((s) => `${s.name}=${s.quests}`).join("|") === "First=Rune Mysteries|After 60 Attack=Dragon Slayer I", `dependsOn decides what waits, and a quest needing nothing goes first even when listed later (got ${JSON.stringify(byDeps.stages)})`);

  // Finishing the quest in the guide ticks the plan step, and the other way round.
  const dsSteps = ["1", "2", "3", "4", "5"];
  await quests.tickSteps("Planner", "DS1", dsSteps, true);
  check((await plans.getPlan(plan.id))!.steps.find((s) => s.id === "ds1")?.done === true, "ticking a quest's last step in the guide ticks its plan step");
  await quests.tickSteps("Planner", "DS1", ["5"], false);
  check((await plans.getPlan(plan.id))!.steps.find((s) => s.id === "ds1")?.done === false, "unticking a step takes the plan step back");
  const edited = (await plans.getPlan(plan.id))!;
  const before = quests.doneSteps(edited);
  edited.steps.find((s) => s.id === "rm")!.done = true;
  await plans.savePlan(edited);
  await quests.planStepsChanged(edited, before);
  check((await quests.getTracking("Planner")).quests["Rune Mysteries"].done.join() === "1,2,3", "ticking a quest step in the plan ticks every step of its guide");
  const again = (await plans.getPlan(plan.id))!;
  const before2 = quests.doneSteps(again);
  again.steps.find((s) => s.id === "rm")!.done = false;
  await plans.savePlan(again);
  await quests.planStepsChanged(again, before2);
  check((await quests.getTracking("Planner")).quests["Rune Mysteries"].done.join() === "1,2" && (await plans.getPlan(plan.id))!.steps.find((s) => s.id === "rm")?.done === false,
    "unticking it in the plan unticks the guide's last step, and leaves the plan step unticked");
  const viaTool = JSON.parse((await runTool("update_plan", { id: plan.id, edit: [{ id: "ds1", done: true }] }, { username: "Planner" })).output);
  check(!viaTool.error && (await quests.getTracking("Planner")).quests["Dragon Slayer I"].done.length === 5, "update_plan ticking a quest step finishes it in the guide");

  console.log("Free-to-play mode");
  const f2p = await import("../f2p.js");
  const { runInWorker: f2pWorker } = await import("./query.js");
  // In the fixture every quest and the whip are members, Oziach and the green dragon aren't, and Quest points has no infobox flag.
  const rowsOf = async (sql: string, freeToPlay: boolean, moneyMakers?: Parameters<typeof f2pWorker>[0]["moneyMakers"]) => {
    const r = await f2pWorker({ file: dbPath(), sql, freeToPlay, moneyMakers, maxRows: 50 }, 20_000);
    return "error" in r ? `error: ${r.error}` : r.rows.map((row) => row.join(":")).join(",");
  };
  const some = "('Dragon Slayer I', 'Abyssal whip', 'Oziach', 'Green dragon', 'Quest points')";
  check(await rowsOf(`SELECT title FROM pages WHERE title IN ${some} ORDER BY title`, true) === "Green dragon,Oziach,Quest points",
    `pages leaves members pages out, but keeps unflagged ones (got ${await rowsOf(`SELECT title FROM pages WHERE title IN ${some} ORDER BY title`, true)})`);
  check(await rowsOf(`SELECT count(*) FROM main.pages WHERE title IN ${some}`, true) === "5" && await rowsOf(`SELECT count(*) FROM pages WHERE title IN ${some}`, false) === "5",
    "main.pages still has them, and so does pages with the mode off");
  check(await rowsOf("SELECT count(*) FROM fields WHERE title = 'Abyssal whip'", true) === "0" && await rowsOf("SELECT count(*) FROM sections WHERE title = 'Dragon Slayer I'", true) === "0",
    "fields and sections leave members pages out");
  check(await rowsOf("SELECT count(*) FROM drops WHERE monster = 'Green dragon'", true) === "3", "drops keep free-to-play monsters");
  check(await rowsOf("SELECT quest FROM quest_order ORDER BY position", true) === "Cook's Assistant", "quest_order leaves members quests out");
  check(await rowsOf("SELECT count(*) FROM training_methods", true) === "0" && await rowsOf("SELECT count(*) FROM main.training_methods", true) === "5",
    "training_methods only has the free-to-play guides");
  const fts = await rowsOf("SELECT s.title FROM sections_fts JOIN sections s ON s.id = sections_fts.rowid WHERE sections_fts MATCH 'elvarg' ORDER BY s.title", false);
  const ftsF2p = await rowsOf("SELECT s.title FROM sections_fts JOIN sections s ON s.id = sections_fts.rowid WHERE sections_fts MATCH 'elvarg' ORDER BY s.title", true);
  check(fts.includes("Dragon Slayer II") && !ftsF2p.includes("Dragon Slayer II") && !ftsF2p.startsWith("error"), `full-text search joined to sections leaves members pages out (got ${fts} / ${ftsF2p})`);
  const mmGuide = (page: string, members: boolean, obsolete: string | null) => ({
    page, activity: page, category: "Skilling", members, intensity: null, profitPerHour: 500_000, recurring: false,
    profitPerRun: null, runMinutes: null, recurrence: null, obsolete, skills: [], quests: [], otherRequirements: null,
  });
  const guides = [mmGuide("Money making guide/Members", true, null), mmGuide("Money making guide/Members old", true, "marked obsolete"), mmGuide("Money making guide/Free", false, null)];
  check(await rowsOf("SELECT page FROM money_makers", true, guides) === "Money making guide/Free" && await rowsOf("SELECT count(*) FROM obsolete_money_makers", true, guides) === "0",
    "money_makers and obsolete_money_makers only hold free-to-play guides");
  check(await rowsOf("SELECT page FROM members_money_makers ORDER BY page", true, guides) === "Money making guide/Members,Money making guide/Members old",
    "members guides are in members_money_makers, for direct questions");
  check((await rowsOf("SELECT count(*) FROM members_money_makers", false, guides)).startsWith("error"), "members_money_makers only exists in free-to-play mode");
  check(await rowsOf("SELECT page FROM money_makers ORDER BY page", false, guides) === "Money making guide/Free,Money making guide/Members", "with the mode off, money_makers is as before");

  check(f2p.membersSkillIn("Reach 50 Agility") === "Agility" && f2p.membersSkillIn("Thieving level 40 at the stalls") === "Thieving" && f2p.membersSkillIn("slayer 20") === "Slayer",
    "a members skill named with a level is found");
  check(f2p.membersSkillIn("Complete Dragon Slayer I") === null && f2p.membersSkillIn("Dragon Slayer 2") === null && f2p.membersSkillIn("Reach 40 Mining") === null,
    "quests named after a skill and free-to-play skills aren't");
  check(!!f2p.membersNote("the whip", true) && !!f2p.membersNote("a page", null) && f2p.membersNote("a page", 0) === undefined && f2p.membersNote("an item", false) === undefined,
    "members and unflagged things get a note, free-to-play ones don't");

  const before3 = (await plans.listPlans()).length;
  const f2pCtx = { username: "Planner", freeToPlay: true };
  const refused = JSON.parse((await runTool("create_plan", {
    title: "Members stuff", goal: "x",
    steps: [
      { id: "agi", text: "Reach 30 Agility", check: { type: "skill", skill: "agility", level: 30 } },
      { id: "thv", text: "Train Thieving 25 on men" },
      { id: "ds1", text: "Complete Dragon Slayer I", check: { type: "quest", quest: "DS1" } },
      { id: "diary", text: "Varrock easy diary", check: { type: "diary", area: "Varrock", tier: "Easy" } },
      { id: "att", text: "Reach 40 Attack", check: { type: "skill", skill: "Attack", level: 40 } },
    ],
  }, f2pCtx)).output);
  check(typeof refused.error === "string" && ["\"agi\"", "\"thv\"", "Dragon Slayer I is a members quest", "diaries are members-only"].every((t) => refused.error.includes(t)) && !refused.error.includes("\"att\""),
    `create_plan refuses members skills, quests and diaries, naming each step (got ${JSON.stringify(refused)})`);
  check((await plans.listPlans()).length === before3, "and saves nothing");
  const allowed = JSON.parse((await runTool("create_plan", {
    title: "Free stuff", goal: "x",
    steps: [
      { id: "att", text: "Reach 40 Attack", check: { type: "skill", skill: "Attack", level: 40 } },
      { id: "cook", text: "Complete Cook's Assistant", check: { type: "quest", quest: "Cook's Assistant" } },
    ],
  }, f2pCtx)).output);
  check(!allowed.error && allowed.warnings?.some((w: string) => w.includes("couldn't confirm \"Cook's Assistant\"")),
    `free-to-play steps are saved, with a warning for a quest the wiki doesn't flag (got ${JSON.stringify(allowed)})`);
  const addMembers = JSON.parse((await runTool("update_plan", { id: allowed.id, add: [{ text: "Reach 20 Herblore" }] }, f2pCtx)).output);
  check(typeof addMembers.error === "string" && addMembers.error.includes("Herblore") && (await plans.getPlan(allowed.id))!.steps.length === 2,
    "update_plan refuses to add members steps");
  const tick = JSON.parse((await runTool("update_plan", { id: plan.id, edit: [{ id: "ds1", done: false }] }, f2pCtx)).output);
  check(!tick.error, "ticking a members step saved before the mode was on is still allowed");
  const offPlan = JSON.parse((await runTool("create_plan", { title: "Off", goal: "x", steps: [{ text: "Reach 30 Agility", check: { type: "skill", skill: "Agility", level: 30 } }] }, { username: "Planner" })).output);
  check(!offPlan.error, "with the mode off, members steps are fine");

  const readWhip = JSON.parse((await runTool("wiki_read", { page: "Whip" }, { freeToPlay: true })).output);
  const readOziach = JSON.parse((await runTool("wiki_read", { page: "Oziach" }, { freeToPlay: true })).output);
  const readQp = JSON.parse((await runTool("wiki_read", { page: "Quest points" }, { freeToPlay: true })).output);
  const readOff = JSON.parse((await runTool("wiki_read", { page: "Whip" }, {})).output);
  check(/^Members-only/.test(readWhip.freeToPlay ?? "") && readOziach.freeToPlay === undefined && /doesn't flag/.test(readQp.freeToPlay ?? "") && readOff.freeToPlay === undefined,
    `wiki_read flags members and unflagged pages in free-to-play mode only (got ${readWhip.freeToPlay}, ${readOziach.freeToPlay}, ${readQp.freeToPlay})`);
  const queried = JSON.parse((await runTool("wiki_query", { sql: "SELECT title FROM pages WHERE title = 'Abyssal whip'" }, { freeToPlay: true })).output);
  check(queried.rowCount === 0 && typeof queried.freeToPlay === "string", "wiki_query hides members pages and says so");
  const { systemPrompt } = await import("../prompt.js");
  check(systemPrompt({ freeToPlay: true }).includes("free-to-play account") && systemPrompt({ freeToPlay: true }).includes("Agility")
    && !systemPrompt({}).includes("free-to-play"), "the system prompt states the rule only in free-to-play mode");

  console.log("Live tracking, the docked chat, requirements and prices");
  const heard: string[] = [];
  const stopHearing = quests.onTrackingChange("Live Player", () => heard.push("change"));
  const otherHeard: string[] = [];
  const stopOther = quests.onTrackingChange("Someone Else", () => otherHeard.push("change"));
  await runTool("track_quest", { quest: "DS1", done: ["1", "2"] }, { username: "live_player" });
  stopHearing();
  stopOther();
  check(heard.length >= 1 && otherHeard.length === 0, `a change from the AI is heard by that player's listeners only (got ${heard.length}, ${otherHeard.length})`);
  const chatId = await quests.guideChat("Live Player", { quest: "DS1" });
  check(await quests.guideChat("live player", { quest: "Dragon Slayer I" }) === chatId, "a quest keeps one docked chat");
  const { deleteChat } = await import("../chats.js");
  await deleteChat(chatId);
  check(await quests.guideChat("Live Player", { quest: "DS1" }) !== chatId, "a deleted docked chat is made again");
  const focus = await quests.chatFocus("Live Player", { quest: "DS1" });
  check(!!focus && focus.includes("Dragon Slayer I") && focus.includes("on step 3") && focus.includes("Speak to Duke Horacio"), `the docked chat tells the model the quest and step (got ${focus})`);
  const liveGroup = await quests.createGroup("Live Player", { name: "Dragons" }, ["DS1"]);
  const groupFocus = await quests.chatFocus("Live Player", { group: liveGroup.id });
  check(!!groupFocus && groupFocus.includes('"Dragons"') && groupFocus.includes("Dragon Slayer I (step 3 of 5)"), `a group's docked chat tells the model its quests and steps (got ${groupFocus})`);
  const reqs = await quests.questRequirements("DS1");
  check(!!reqs && reqs.some((r) => r.check.type === "quest_points" && r.label === "32 quest points") && reqs.some((r) => r.check.type === "quest" && r.label === "Rune Mysteries" && r.hasGuide === true),
    `a guide's requirements come from the wiki database, prerequisite quests saying whether they have a guide (got ${JSON.stringify(reqs)})`);
  check(reqs!.every((r) => r.status === "unknown"), "without an account they can't be checked");
  check(JSON.stringify(["3 planks", "2,000 coins", "a hammer", "holy symbol''"].map(quests.parseItem))
    === JSON.stringify([{ name: "planks", quantity: 3 }, { name: "coins", quantity: 2000 }, { name: "hammer", quantity: 1 }, { name: "holy symbol", quantity: 1 }]), "an item line's quantity and name are read");
  const realFetch = globalThis.fetch;
  globalThis.fetch = (async (input: string | URL | Request) => {
    const url = String(input);
    if (url.endsWith("/mapping")) return Response.json([{ id: 950, name: "Silk", members: false, value: 30 }, { id: 1, name: "Lobster pot", members: false, value: 20 }]);
    if (url.endsWith("/latest")) return Response.json({ data: { 950: { high: 40, low: 35 }, 1: { high: null, low: 25 } } });
    return realFetch(input);
  }) as typeof fetch;
  const prices = await quests.questItemPrices("DS1");
  globalThis.fetch = realFetch;
  const mapStage = prices?.stages.find((s) => s.heading === "Map pieces");
  check(mapStage?.items.map((i) => `${i.item}×${i.quantity}@${i.price}`).join() === "Silk×1@40,Lobster pot×1@25,Coins×2000@1" && mapStage.total === 2065,
    `a stage's items get GE prices and a total; ones the GE doesn't have are left out (got ${JSON.stringify(mapStage)})`);
  const asPlayer = (completed: string[] | null) => ({ quests: completed && { completed, inProgress: [], notStarted: [] } }) as Player;
  check(quests.questStatus(asPlayer(["Dragon slayer I"]), "Dragon Slayer I") === "completed" && quests.questStatus(asPlayer(null), "Dragon Slayer I") === null,
    "the account's quest data says whether the quest is done");
  const stepsTool = JSON.parse((await runTool("quest_steps", { quest: "Dragon Slayer I", from: "4", count: 1, username: "Some Player" })).output);
  check(stepsTool.stages.length === 1 && stepsTool.stages[0].steps[0].chat[1]?.key === "✓" && stepsTool.done === 2, "quest_steps returns a range of steps, marking ticked ones");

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
  // A quick guide edit: steps.json follows, and its unchanged image isn't downloaded again.
  wiki.set("Dragon Slayer I/Quick guide", quickGuide("1Can you sell me a rune platebody?|2Something else."), ["Quick guides"]);
  // An NPC that moves: places.json follows.
  wiki.set("Oziach", npc("Oziach", "{{Map|name=Oziach|3071,3518|mtype=pin}}"), ["Quest NPCs"]);
  // A guide edit that changes a table row: its sections and training methods are replaced.
  wiki.set("Agility training", agilityGuide("31,000–36,000"), ["Training guides"]);
  const r1 = await incrementalThenFull("incremental sync");
  check(wiki.downloads.length === 1, `an edited guide reuses its unchanged image, and so does the full resync (${wiki.downloads.length} downloads)`);
  check(r1.files.get("quests/Dragon Slayer I/steps.json")!.includes("Something else.") && r1.files.get("places.json")!.includes('"Oziach": {"x":3071,"y":3518,"plane":0}'),
    "steps.json and places.json follow edits");
  check(r1.files.has("items/discontinued/Old sword.md") && !r1.files.has("items/other/Old sword.md"), "Old sword moved to items/discontinued");
  check(query<{ variant: string }>("SELECT variant FROM pages WHERE title = 'Old sword'")[0]?.variant === "discontinued", "Old sword's variant is discontinued");
  check(query("SELECT 1 FROM drops WHERE monster = 'Green dragon'").length === 2, "Green dragon's drops were replaced, not added to");
  check(query("SELECT 1 FROM training_methods WHERE method = 'Falador' AND xp_rate = 36000").length === 1 && query("SELECT 1 FROM training_methods").length === 5,
    "Agility training's methods were replaced, not added to");
  check(query("SELECT 1 FROM sections WHERE title = 'Quest points'").length === 0 && query("SELECT 1 FROM sections_fts WHERE sections_fts MATCH 'earned'").length === 0,
    "a deleted page's sections are gone from the table and the full-text index");

  console.log("Round 2, comparing every page (copy too old for recent changes): deleted and retargeted redirects");
  wiki.delete("Green dragons");
  wiki.redirect("Whip", "Old sword");
  wiki.set("Abyssal whip", item("Abyssal whip", "\n|weight = 0.5"), ["Weapon slot items"]);
  wiki.set("Myths' Guild", "{{Infobox Location\n|name = Myths' Guild\n|members = Yes\n}}\nA guild.\n", ["Guilds", "Dungeons"]);
  wiki.delete("Rune Mysteries");
  // A new version of the image is downloaded with the guide's next edit.
  wiki.files.set("Melzar's Maze map.png", "maze map, version 2");
  wiki.set("Dragon Slayer I/Quick guide", quickGuide("1Can you sell me a rune platebody?"), ["Quick guides"]);
  await setSyncedAt(new Date(Date.now() - 30 * 86_400_000).toISOString());
  wiki.set("Optimal quest guide", questGuide(["Rune Mysteries", "Cook's Assistant"]), ["Guides", "Quests"]);
  await incrementalThenFull("incremental sync (compare)");
  check(query<{ quest: string }>("SELECT quest FROM quest_order ORDER BY position").map((q) => q.quest).join(",") === "Rune Mysteries,Cook's Assistant", "quest_order follows an edited guide");
  check(wiki.downloads.length === 2 && (await read(`${questDir}/images/Melzar's Maze map.png`)) === "maze map, version 2", "a changed image is downloaded again, once");

  console.log("Round 2b: a quick guide that loses its image, then is deleted");
  wiki.set("Dragon Slayer I/Quick guide", quickGuide("1Can you sell me a rune platebody?", ""), ["Quick guides"]);
  const noImage = await incrementalThenFull("incremental sync");
  check(![...noImage.files.keys()].some((f) => f.includes("/images/")), "an image the guide stops showing is removed");
  wiki.delete("Dragon Slayer I/Quick guide");
  wiki.delete("Dragon Slayer I");
  const gone = await incrementalThenFull("incremental sync");
  check(![...gone.files.keys()].some((f) => f.startsWith(`${questDir}/`)), "a deleted quest and guide leave no folder behind");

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
  const index = JSON.parse(await readFile(path.join(WIKI_DIR, INDEX_FILE), "utf8")) as WikiIndex;
  const saved = index.pages.filter((e) => e.revid === wiki.pages.get(e.title)?.revid && (e.title.startsWith("Filler item") || e.title === "Dragon Slayer II")).length;
  check(saved === 500, `the first 500 changed pages were saved (got ${saved})`);
  const titles = new Set(query<{ title: string }>("SELECT title FROM pages").map((r) => r.title));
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

  console.log("Obsolete money makers");
  const { obsoleteReason } = await import("../osrs/moneyMakers.js");
  const guide = (members: boolean, profit: number, hasInputs = false, recurring = false) => ({ members, profit, hasInputs, recurring });
  const low = (g: ReturnType<typeof guide>) => /^low profit: /.test(obsoleteReason(g, false) ?? "");
  check(low(guide(true, 100_000)) && obsoleteReason(guide(true, 100_001), false) === null, "members guides are obsolete at 100k/h or less");
  check(low(guide(false, 20_000, true)) && obsoleteReason(guide(false, 20_000), false) === null, "free-to-play guides with inputs are obsolete at 20k/h or less");
  check(low(guide(false, 15_000)), "any guide is obsolete at 15k/h or less");
  check(obsoleteReason(guide(true, 5_000, false, true), false) === null && low(guide(true, 0, false, true)), "recurring guides are obsolete only without profit");
  check(obsoleteReason(guide(true, 2_000_000), true) === "marked obsolete by the wiki's editors", "a profitable guide in the obsolete category (Exclude) is obsolete");
  const { runInWorker } = await import("./query.js");
  const mm = (page: string, obsolete: string | null) => ({
    page, activity: page, category: "Skilling", members: true, intensity: null, profitPerHour: 500_000, recurring: false,
    profitPerRun: null, runMinutes: null, recurrence: null, obsolete, skills: [], quests: [], otherRequirements: null,
  });
  const worker = async (sql: string) => {
    const r = await runInWorker({ file: dbPath(), sql, moneyMakers: [mm("Money making guide/Good", null), mm("Money making guide/Old", "marked obsolete")], maxRows: 10 }, 20_000);
    return "error" in r ? r.error : r.rows.map((row) => row.join(":")).join(",");
  };
  check(await worker("SELECT page FROM money_makers") === "Money making guide/Good", "money_makers leaves obsolete guides out");
  check(await worker("SELECT page, obsolete_reason FROM money_makers UNION ALL SELECT page, obsolete_reason FROM obsolete_money_makers") === "Money making guide/Good:,Money making guide/Old:marked obsolete", "the two tables line up in a UNION");
  check(await worker("SELECT page, obsolete_reason FROM obsolete_money_makers") === "Money making guide/Old:marked obsolete", "obsolete_money_makers has them, with the reason");

  const { missingFor, requirementsText } = await import("../osrs/moneyMakers.js");
  const foxes = {
    ...mm("Money making guide/Hunting pyre foxes", null),
    skills: [{ name: "Hunter", level: 57, optional: false }, { name: "Magic", level: 54, optional: true }, { name: "Combat level", level: 90, optional: false }],
    quests: [{ name: "Children of the Sun", optional: false }, { name: "Regicide", optional: false }, { name: "Fairy rings", optional: false }, { name: "Lost City", optional: true }],
  };
  const player = (quests: boolean): Player => ({
    username: "Test", levels: { Hunter: 60, Magic: 50 }, combatLevel: 80, totalLevel: 110, sources: { hiscores: true, wikisync: quests, questExport: false, quests: quests ? "wikisync" : null }, diaries: null, activities: [],
    quests: quests ? { completed: ["children of the sun"], inProgress: [], notStarted: ["Regicide", "Lost City"] } : null,
  });
  check(requirementsText(foxes) === "Hunter 57, Magic 54 (optional), Combat level 90, Children of the Sun, Regicide, Fairy rings, Lost City (optional)", "requirements reads as one line");
  check(missingFor(foxes, player(true)) === "Combat level 90 (has 80), Regicide",
    `missing has unmet levels and unfinished quests, not optional ones or links that aren't quests (got ${missingFor(foxes, player(true))})`);
  check(missingFor({ ...foxes, skills: [], quests: [{ name: "Children of the Sun", optional: false }] }, player(true)) === null, "missing is null when the player meets everything");
  check(missingFor({ ...foxes, skills: [] }, player(false)) === "Children of the Sun (quest progress unknown), Regicide (quest progress unknown), Fairy rings (quest progress unknown)",
    "without WikiSync data, quests are unknown rather than guessed");
  const r = await runInWorker({ file: dbPath(), sql: "SELECT page, missing FROM money_makers WHERE missing IS NOT NULL", moneyMakers: [foxes, mm("Money making guide/Good", null)], player: player(true), maxRows: 10 }, 20_000);
  check(!("error" in r) && r.rows.length === 1 && r.rows[0][0] === foxes.page, "money_makers.missing is filled in for the player in queries");

  console.log("Converter leftovers");
  const { convertWikitext } = await import("./wikitext.js");
  const md = convertWikitext([
    "Intro.", "==Drops==", "{{DropsLine|name=Brimstone key|quantity=1|rarity={{Brimstone rarity|732}}}}",
    "{{DropsLine|name=Brimstone key|quantity=1|rarity={{Brimstone rarity|86}}}}",
    "==Treasure Trails==", "{{EmoteClue}}", "==Item sources==", "{{Drop sources|Fake}}",
    "==Changes==", "{{Subject changes|date=1 May 2020|change=* Renamed.}}", "{{Subject changes|change=Value changed.}}",
    "===Gallery (historical)===", "{|", "|[[File:Fake.png]]", "|-", "|2004 – present", "|}",
    "==Notes==", "==References==", "{{Reflist}}",
  ].join("\n")).markdown;
  check(md.includes("Brimstone key × 1 (1/50)") && md.includes("Brimstone key × 1 (1/139)"), "brimstone key rates are worked out from the combat level");
  check(!/Treasure Trails|Item sources|Gallery|Notes|References|2004/.test(md), `empty sections and galleries are dropped (got ${JSON.stringify(md)})`);
  check(md.includes("- 1 May 2020: Renamed.") && md.includes("\n- Value changed."), "changes read cleanly with and without a date");

  // Plain "fairy code CIS" (as some quick guides write it) and the {{Fairycode}} template both read inline.
  const fairy = convertWikitext("Travel to fairy code CKP. Wait here, or use {{Fairycode|dir}} to return. fairy ring DKS stays.").markdown;
  check(fairy.includes("(fairy ring CKP)") && fairy.includes("(fairy ring DIR)"), `a plain "fairy code" and the {{Fairycode}} template render as "(fairy ring XXX)" (got ${JSON.stringify(fairy)})`);
  check(fairy.includes("fairy ring DKS stays") && !fairy.includes("fairy code"), `already-correct "fairy ring DKS" is left alone (got ${JSON.stringify(fairy)})`);
  const bracketed = convertWikitext("Nature Spirit's grotto (fairy code BIP). Mort Myre ( Fairy code: bkr ).").markdown;
  check(bracketed.includes("grotto (fairy ring BIP).") && bracketed.includes("Myre (fairy ring BKR )") && !bracketed.includes("(("), `an already-bracketed "(fairy code BIP)" keeps one pair of brackets (got ${JSON.stringify(bracketed)})`);
  const miscellania = convertWikitext("Travel to Miscellania (Either go to Rellekka middle dock to travel by sailor or fairy code: CIP)").markdown;
  check(miscellania.includes("or fairy ring CIP)") && !miscellania.includes("))"), `a code at the end of a longer bracketed phrase gets no brackets of its own (got ${JSON.stringify(miscellania)})`);
  const openLater = convertWikitext("(fairy code CKR, then run east)").markdown;
  check(openLater === "(fairy ring CKR, then run east)", `an opening bracket that closes later keeps exactly one pair (got ${JSON.stringify(openLater)})`);
  const wholeWord = convertWikitext("Enter the fairy code also shown below.").markdown;
  check(wholeWord.includes("fairy code also") && !wholeWord.includes("fairy ring"), `a word that only starts with code letters isn't matched (got ${JSON.stringify(wholeWord)})`);
  const notCode = convertWikitext("Enter the fairy code and then go. {{Fairycode}} here.").markdown;
  check(notCode.includes("fairy code and then go") && !notCode.includes("fairy ring"), `a word that isn't a code, and an empty {{Fairycode}}, add nothing (got ${JSON.stringify(notCode)})`);

  console.log("Quest State Exporter file");
  const { config } = await import("../config.js");
  const { readQuestExport, watchQuestExport } = await import("../osrs/questExport.js");
  config.runeliteDir = path.join(tmp, "runelite");
  check(await readQuestExport("Some Player") === null, "no export folder means no export, not an error");
  const exportDir = path.join(config.runeliteDir, "quest-state-exporter");
  await mkdir(exportDir, { recursive: true });
  const exportFile = (state: string, at: string) => JSON.stringify({
    schemaVersion: "1.0.0", exportVersion: "1.0.0", timestampIso: at, rsn: "Some Player",
    quests: {
      questPoints: 1,
      entries: [
        { id: "COOKS_ASSISTANT", name: "Cook's Assistant", state: "FINISHED" },
        { id: "DRAGON_SLAYER_I", name: "Dragon Slayer I", state },
        { id: "RFD_EVIL_DAVE", name: "Recipe for Disaster - Evil Dave", state: "NOT_STARTED" },
      ],
    },
  });
  // The plugin writes the in-game name with its non-breaking space swapped for "_".
  await writeFile(path.join(exportDir, "Some_Player.json"), exportFile("NOT_STARTED", "2026-10-12T10:00:00Z"));
  const exp = await readQuestExport("some player");
  check(exp?.quests.completed.join() === "Cook's Assistant" && exp.quests.notStarted.length === 2 && exp.timestamp === "2026-10-12T10:00:00Z",
    `the file is found by a loosely typed name and sorted by state (got ${JSON.stringify(exp)})`);
  const updates: string[] = [];
  const stop = watchQuestExport("Some Player", (e) => updates.push(e.quests.inProgress.join()), 50);
  await new Promise((r) => setTimeout(r, 150));
  check(updates.length === 0, "watching doesn't report the state the caller already has");
  await writeFile(path.join(exportDir, "Some_Player.json"), exportFile("IN_PROGRESS", "2026-10-12T10:01:00Z"));
  await new Promise((r) => setTimeout(r, 300));
  stop();
  check(updates.join("|") === "Dragon Slayer I", `a rewrite is reported once, with the new state (got ${JSON.stringify(updates)})`);
  await writeFile(path.join(exportDir, "Some_Player.json"), JSON.stringify({ schemaVersion: "2.0.0" }));
  check(await readQuestExport("Some Player") === null, "an unknown schema version is skipped rather than misread");
} finally {
  await rm(tmp, { recursive: true, force: true });
}

console.log(failures ? `\n${failures} check${failures === 1 ? "" : "s"} failed` : "\nAll checks passed");
process.exit(failures ? 1 : 0);
