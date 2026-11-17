/**
 * Small fixture pages for a fake wiki: a quest with a quick guide, a miniquest with only a page
 * walkthrough, prerequisites nested two deep, a monster with drops, an item, NPCs with and
 * without a map pin, a training guide with an out-of-date rooftop table, the optimal quest
 * guide's table, and a quick guide with the wiki's more awkward lines (a filler step, a choice in
 * an item list, an aside on its own line, a note indented under a step). Not real wiki content.
 *
 * Shared by the offline sync test (test.ts, which also adds a few hundred filler items of its
 * own to exercise paging), the golden-dump tool's `--fake` mode (golden.ts), and the Rust port's
 * parity harness (parity/, #82, which builds the same wiki copy from loadFixtureWiki() below to
 * compare backends on), so all three exercise the same wikitext.
 */
import { createHash } from "node:crypto";
import type { ApiPage } from "./api.js";

export type FixtureEntry =
  | { type: "page"; title: string; content: string; categories: string[] }
  | { type: "redirect"; title: string; target: string }
  | { type: "file"; title: string; content: string };

/** Builders also used directly by test.ts to simulate edits after the initial fixtureEntries() load. */
export const quest = (name: string, requirements: string, requiredFor = "", details = "", walkthrough = "") => `{{Infobox Quest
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

export const monster = (name: string, combat: number, location: string, drops: string[]) => `{{Infobox Monster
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

export const item = (name: string, extra = "") => `{{Infobox Item
|name = ${name}
|members = Yes
|tradeable = Yes${extra}
}}
The '''${name}''' is an item.
`;

export const agilityGuide = (falador: string) => `'''Agility training''' is about obstacle courses.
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

export const questGuideTable = (quests: string[]) => `The '''optimal quest guide''' lists quests in order.
==Guide==
{| class="wikitable"
! Quest !! Quest <br>points !! Total <br>QP !! Additional info !! Location
${quests.map((q) => `|-\n|[[${q}]]\n|1\n|Do it early.\n|[[Lumbridge]]`).join("\n")}
|}
`;

export const npc = (name: string, map: string) => `{{Infobox NPC\n|name = ${name}\n|members = No\n|map = ${map}\n}}\n'''${name}''' is an NPC.\n`;

export const quickGuide = (oziachChat: string, mazeImage = "[[File:Melzar's Maze map.png|thumb|A map of the maze]]") => `{{Quick Guide}}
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

/** The fixture pages, redirects and files, in the order the fake wiki should receive them. */
export function fixtureEntries(): FixtureEntry[] {
  const page = (title: string, content: string, categories: string[] = []): FixtureEntry => ({ type: "page", title, content, categories });
  return [
    page("Dragon Slayer I", quest("Dragon Slayer I", "* {{SCP|Quest|32}} [[quest points]]\n* [[Rune Mysteries]]",
      "* [[DS2]] (completion of [[Monkey Madness I]] may be used instead)",
      "\n|start = Talk to the [[Guildmaster]] in the [[Champions' Guild]].\n|startmap = 3191,3362" +
      "\n|items = *[[Dramen staff|Dramen]] or [[Lunar staff]]\n*2,000 [[coins]]\n*[[Anti-dragon shield]] (obtainable during the quest)" +
      "\n|recommended = *{{SCP|Combat|45|link=yes}}\n|kills = *[[Elvarg]] ''(level 83)''"), ["Quests"]),
    // A miniquest with no quick guide: its steps come from the walkthrough on its own page.
    page("Hidden Path", quest("Hidden Path", "None", "", "", `==Walkthrough==
===Start===
[[File:Oracle chathead.png|left|80px]]
Speak to the [[Oracle]] on [[Ice Mountain]]. She asks you to find a path.

{{Map|name=Oracle|x:3013,y:3501|plane=0}}
Walk north and search the bush.
===End===
Return to the Oracle to finish the miniquest.
`), ["Miniquests"]),
    // Prerequisites of prerequisites are nested under the quest needing them.
    page("Dragon Slayer II", quest("Dragon Slayer II",
      "* {{SCP|Magic|75}}\n* Completion of the following quests:\n** [[DS1]]\n*** [[Cook's Assistant]]\n** [[Lost City]]\n* The ability to defeat [[Elvarg]] with [[Melee]] or [[Magic]]"), ["Quests"]),
    page("Rune Mysteries", quest("Rune Mysteries", "None"), ["Quests"]),
    page("Green dragon", monster("Green dragon", 79, "[[Taverley Dungeon]]", ["Dragon bones", "Green dragonhide", "Whip"]), ["Dragons"]),
    page("Taverley Dungeon", "{{Obsolete|update=Update:Taverley rework}}\n{{Infobox Location\n|name = Taverley Dungeon\n|members = Yes\n}}\nHome to the [[Green dragon]], which can drop a [[Whip]].\n", ["Dungeons"]),
    page("Abyssal whip", item("Abyssal whip", "\n|weight = 0.453"), ["Weapon slot items"]),
    page("Old sword", item("Old sword"), []),
    page("Fishing trawler", "{{Infobox Activity\n|name = Fishing trawler\n|members = Yes\n}}\nA fishing minigame.\n", ["Minigames"]),
    page("Quest points", "'''Quest points''' are earned by completing quests such as [[Dragon Slayer I]].\n", ["Quests"]),
    page("Agility training", agilityGuide("29,000–34,000"), ["Training guides"]),
    page("Optimal quest guide", questGuideTable(["Cook's Assistant", "Rune Mysteries", "Dragon Slayer I"]), ["Guides", "Quests"]),
    page("Oziach", npc("Oziach", "{{Map|name=Oziach|3070,3517|mtype=pin}}"), ["Quest NPCs"]),
    page("Duke Horacio", npc("Duke Horacio", "{{Map|name=Duke Horacio|3210,3222|plane=1|mtype=pin}}"), ["Quest NPCs"]),
    page("Oracle", npc("Oracle", "{{Map|x=3013|y=3501|mtype=pin}}"), ["Quest NPCs"]),
    page("Dragon Slayer I/Quick guide", quickGuide("1Can you sell me a rune platebody?|3A dragon, that sounds like fun."), ["Quick guides"]),
    { type: "file", title: "Melzar's Maze map.png", content: "maze map, version 1" },
    // A second guide, so several quests can be tracked at once.
    page("Rune Mysteries/Quick guide", `{{Quick Guide}}
==Walkthrough==
===Start===
{{Checklist|
*Talk to [[Duke Horacio]] in [[Lumbridge Castle]].
*Take the air talisman to the [[Oracle]].
*'''Congratulations, quest complete!'''
}}
`, ["Quick guides"]),
    // A quick guide with the wiki's awkward lines: a filler step, an item list with a choice and a run of
    // words sharing a noun, an aside on its own line and a note indented under a step.
    page("Golem Trouble/Quick guide", `{{Quick Guide}}
==Walkthrough==
===The golems===
'''Items required:''' ''Tele Grab runes, needle and thread, ranged weapon and ammo OR runes for magic, crush, slash and stab weapon.''
* Take all required items with you.
* Talk to [[Oracle]] on [[Ice Mountain]].
* '''''(You can find a bronze pickaxe south of the cave)'''''
* Kill the golems.
*:'''Note:''' The door can stick.
* ''' Congratulations, quest complete!'''
`, ["Quick guides"]),
    { type: "redirect", title: "DS1", target: "Dragon Slayer I" },
    { type: "redirect", title: "Green dragons", target: "Green dragon" },
    { type: "redirect", title: "Whip", target: "Abyssal whip" },
    { type: "redirect", title: "Lost City", target: "Rune Mysteries" },
  ];
}

/** How many filler pages test.ts adds beyond the fixtures above, to exercise paging through a full sync. */
export const FIXTURE_FILLERS = 600;

/** One filler item's title, e.g. filler(3) -> "Filler item 003". */
export const fillerTitle = (n: number) => `Filler item ${String(n).padStart(3, "0")}`;

/** A filler item's content, for test.ts's FakeWiki (and --fake if it ever wants more volume). */
export const fillerContent = (n: number) => item(fillerTitle(n), `\n|weight = ${n}`);

// --- The fake wiki itself ------------------------------------------------------------------------
// A minimal stand-in for the OSRS Wiki's MediaWiki API, enough of it for the sync (sync.ts, api.ts)
// to run against: test.ts drives it through edits, moves, deletions and injected failures; the
// parity harness (parity/fixtures/build.ts) just loads the fixture pages above and leaves it there.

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

export class FakeWiki {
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

/** Points `globalThis.fetch` at this fake wiki, for api.php queries and File: image downloads. */
export function installFakeFetch(wiki: FakeWiki): void {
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
}

/**
 * Loads fixtureEntries() and `fillers` filler items into a fresh FakeWiki, then clears its change
 * log: the copy starts from a full download, so these pages needn't show up as recent changes.
 */
export function loadFixtureWiki(wiki: FakeWiki, fillers = FIXTURE_FILLERS): void {
  for (const e of fixtureEntries()) {
    if (e.type === "page") wiki.set(e.title, e.content, e.categories);
    else if (e.type === "redirect") wiki.redirect(e.title, e.target);
    else wiki.files.set(e.title, e.content);
  }
  for (let n = 1; n <= fillers; n++) wiki.set(fillerTitle(n), fillerContent(n), ["Fishing"]);
  wiki.changes = [];
}
