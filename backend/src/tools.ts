import { z } from "zod";
import { getPlayer } from "./osrs/player.js";
import { findMoneyMakers } from "./osrs/moneyMakers.js";
import { readWikiPage, searchWiki, wikiUrl } from "./osrs/wiki.js";
import { lookupPrice } from "./osrs/prices.js";
import { SCHEMA } from "./wiki/db.js";
import { findWiki, grepWiki, listWiki, mirrorAvailable, readWiki } from "./wiki/local.js";
import { databaseAvailable, queryWikiDb } from "./wiki/query.js";

export interface Source {
  title: string;
  url: string;
}

/** What a tool call did, in a form the UI can show the player. */
export interface ToolStep {
  name: string;
  label: string;
  detail?: string;
  sources: Source[];
  ok: boolean;
}

interface ToolOutcome {
  /** Sent to the model. */
  data: unknown;
  label: string;
  detail?: string;
  sources?: Source[];
}

/**
 * One definition per tool, shared by every provider. Each provider adapts these
 * to its own tool format (Agent SDK MCP tools, Messages API tools, Ollama functions).
 */
export interface PlannerTool<S extends z.ZodObject = z.ZodObject> {
  name: string;
  description: string;
  schema: S;
  /** Needs the local wiki copy; hidden until `npm run wiki:sync` has made one. */
  local?: boolean;
  run: (input: z.infer<S>) => Promise<ToolOutcome>;
}

function defineTool<S extends z.ZodObject>(t: PlannerTool<S>): PlannerTool {
  return t as unknown as PlannerTool;
}

const username = z.string().min(1).max(12).describe("The player's OSRS username (RSN)");

const hiscoresSource = (name: string): Source => ({
  title: `${name} on the OSRS Hiscores`,
  url: `https://secure.runescape.com/m=hiscore_oldschool/hiscorepersonal?user1=${encodeURIComponent(name)}`,
});

const notFound = (name: string): ToolOutcome => ({
  data: { error: `No Hiscores or WikiSync data found for "${name}".` },
  label: `Looked up ${name}`,
  detail: "Player not found",
});

export const tools: PlannerTool[] = [
  defineTool({
    name: "get_player",
    description:
      "Get a player's skill levels, combat level, completed/in-progress quests, achievement diaries and boss/minigame counts. " +
      "Quests and diaries come from the WikiSync RuneLite plugin; they are null if the player hasn't synced with it.",
    schema: z.object({ username }),
    run: async ({ username }) => {
      const player = await getPlayer(username);
      if (!player) return notFound(username);
      const sources = [hiscoresSource(player.username)];
      if (player.sources.wikisync) sources.push({ title: "WikiSync (quests and diaries)", url: wikiUrl("RuneScape:WikiSync") });
      // The not-started list is for the UI's quest tab; it's long and the model doesn't need it.
      const quests = player.quests && { completed: player.quests.completed, inProgress: player.quests.inProgress };
      return {
        data: { ...player, quests, hiscoresUrl: sources[0].url },
        label: `Looked up ${player.username}'s account`,
        detail: `Combat ${player.combatLevel}, total ${player.totalLevel}${player.quests ? `, ${player.quests.completed.length} quests done` : ", no quest data (WikiSync not synced)"}`,
        sources,
      };
    },
  }),
  defineTool({
    name: "find_money_makers",
    description:
      "List OSRS Wiki money making guides this player meets the requirements for, sorted by the wiki's estimated profit per hour. " +
      "Each result has a wiki url. Profit figures use cached wiki prices and assume efficient play. " +
      "'otherRequirements' is free text (items, diaries) that isn't checked against the account. " +
      "includeNearMisses also returns methods the player is 1-2 requirements away from.",
    schema: z.object({
      username,
      category: z.string().optional().describe("Filter by category substring, e.g. 'Skilling', 'Combat', 'Hunter', 'Processing', 'Collecting'"),
      includeNearMisses: z.boolean().optional(),
      membersOnly: z.boolean().optional().describe("Set false for free-to-play accounts"),
      limit: z.number().int().min(1).max(40).optional(),
    }),
    run: async ({ username, ...opts }) => {
      const player = await getPlayer(username);
      if (!player) return notFound(username);
      const result = await findMoneyMakers(player, opts);
      return {
        data: { questDataAvailable: player.quests !== null, ...result },
        label: `Matched ${player.username} against ${result.totalGuides} wiki money making guides${opts.category ? ` (${opts.category})` : ""}`,
        detail: `${result.eligible.length} eligible${opts.includeNearMisses ? `, ${result.nearMisses.length} close` : ""}`,
        sources: [
          { title: "OSRS Wiki: Money making guide", url: wikiUrl("Money making guide") },
          ...[...result.eligible, ...result.nearMisses].map((m) => ({ title: `Money making guide: ${m.activity}`, url: m.url })),
        ],
      };
    },
  }),
  defineTool({
    name: "wiki_query",
    description:
      "Run one read-only SQLite SELECT against a database built from the local OSRS Wiki copy. Returns columns and rows (at most 200 rows / ~15k characters; 'more' says if there were more). " +
      "Pages are nodes and links are typed edges, so requirement and unlock chains can be followed with WITH RECURSIVE. Text comparisons on titles, fields and categories ignore case.\n" +
      `Schema:\n${SCHEMA}\n` +
      "Notes: pages.folder is the wiki_list folder, e.g. 'quests', 'quests/miniquests', 'bosses', 'monsters', 'items/equipment/ring'. pages.members is 1, 0 or null. pages.variant is null for the normal, current in-game page, otherwise why it isn't one ('Last Man Standing', 'beta', 'Leagues', 'Deadman', 'interface', 'unobtainable', 'discontinued', 'Nightmare Zone', ...); add variant IS NULL to leave those out. " +
      "fields holds each page's infobox fields (e.g. 'combat', 'hitpoints', 'slot', 'melee strength', 'ranged strength', 'prayer bonus', 'weight', 'high alch', 'release'; quests also have 'quest points reward', 'difficulty', 'length'), " +
      "one row per version on multi-version pages (version is null otherwise); num is the first number in value, for sorting and comparing. " +
      "links.kind is 'requires' (a quest's requirements; also lists prerequisites of prerequisites, and non-quest pages, so join pages to keep quests), " +
      "'required_for' (what the wiki lists as needing a quest: quests, diaries, other content), 'location' (where an NPC, monster or shop is) or 'mentions' (any other link in the page text). " +
      "requirements.type is 'skill' (name = skill), 'quest_points' or 'combat'; boostable is 1, 0 or null. drops.rate is the drop chance as a fraction (1 = always), version is the monster variant or drop table section. " +
      "aliases maps redirects and abbreviations (e.g. 'DS2') to titles.\n" +
      "With username, the query can also use temporary tables for that player: player (username, combat_level, total_level, quest_data: 0 if WikiSync has no quest data), " +
      "player_skills (skill, level), player_quests (quest, status: 'completed' | 'in progress' | 'not started'), player_diaries (area, tier) for completed tiers.\n" +
      "Examples:\n" +
      "SELECT f.title, f.value FROM fields f JOIN pages p USING (title) WHERE p.folder = 'items/equipment/ring' AND p.variant IS NULL AND f.field = 'melee strength' ORDER BY f.num DESC LIMIT 10\n" +
      "SELECT monster, version, quantity, rarity FROM drops WHERE item = 'Abyssal whip' ORDER BY rate DESC\n" +
      "SELECT r.name, r.level, s.level AS have FROM requirements r LEFT JOIN player_skills s ON s.skill = r.name WHERE r.title = 'Dragon Slayer II' AND r.type = 'skill'",
    schema: z.object({
      sql: z.string().min(1),
      username: username.optional().describe("Adds the player_* tables for this player"),
    }),
    local: true,
    run: async ({ sql, username }) => {
      if (!databaseAvailable()) return { data: { error: "The wiki database hasn't been built yet: run a full wiki sync." }, label: "Queried the wiki database", detail: "No database" };
      const player = username ? await getPlayer(username) : undefined;
      if (username && !player) return notFound(username);
      const data = await queryWikiDb(sql, player ?? undefined);
      return {
        data,
        label: `Queried the wiki database${player ? ` with ${player.username}'s account` : ""}`,
        detail: "error" in data ? data.error : `${data.rowCount}${data.more ? "+" : ""} row${data.rowCount === 1 ? "" : "s"}`,
        sources: player ? [hiscoresSource(player.username)] : [],
      };
    },
  }),
  defineTool({
    name: "wiki_list",
    description:
      "Browse the local copy of the OSRS Wiki, which is organised into topic folders (some nested, e.g. items/equipment/ring) of markdown pages. " +
      "With no folder, lists every folder, what it holds and how many pages are in it and below it. " +
      "With a folder, lists its subfolders and the titles of pages directly in it (300 at a time; use offset for more).",
    schema: z.object({
      folder: z.string().optional().describe("e.g. 'quests', 'bosses', 'concepts', 'items/equipment/ring'"),
      offset: z.number().int().min(0).optional(),
    }),
    local: true,
    run: async ({ folder, offset }) => {
      const data = await listWiki(folder, offset);
      return {
        data,
        label: folder ? `Listed the wiki's ${folder} pages` : "Listed the wiki's folders",
        detail: "total" in data ? `${data.total} pages` : undefined,
      };
    },
  }),
  defineTool({
    name: "wiki_find",
    description:
      "Find pages in the local copy of the OSRS Wiki by title, alias (including common misspellings and abbreviations like 'DS2') or text. " +
      "Returns the best matches with their path, one-line summary and url. Optionally limited to one folder.",
    schema: z.object({
      query: z.string().min(1),
      folder: z.string().optional(),
      limit: z.number().int().min(1).max(30).optional(),
    }),
    local: true,
    run: async ({ query, folder, limit }) => {
      const data = await findWiki(query, folder, limit);
      return {
        data,
        label: `Looked up "${query}" in the wiki${folder ? ` (${folder})` : ""}`,
        detail: data.results.length ? `Best match: ${data.results[0].title}` : "No matches",
      };
    },
  }),
  defineTool({
    name: "wiki_grep",
    description:
      "Search the local OSRS Wiki copy, optionally within one folder (and its subfolders). " +
      "Each page starts with header fields from its infobox, like 'members: Yes', 'difficulty: Experienced' or 'combat: 83'; " +
      "equipment also has its combat bonuses, e.g. 'slot: ring', 'melee strength: +12', 'ranged strength', 'magic damage', 'stab attack', 'slash defence', 'prayer bonus'; " +
      "fields that differ between versions of a monster or item list each value with its version, e.g. 'combat: 732 (Post-quest), 392 (Dragon Slayer II)'. " +
      "pattern is a case-insensitive regular expression matched against every line; returns matching lines with their page, up to 3 per page. " +
      "fields and category filter pages by their header: fields maps a header field to a value it must contain ('Yes'), " +
      "a number comparison any number in it must pass ('>100', '<=50') or an exact value ('=Melee'); category is an exact wiki category name. " +
      "With only filters, each match shows the filtered fields. Also returns how many pages matched in total.",
    schema: z.object({
      pattern: z.string().min(1).optional(),
      fields: z.record(z.string(), z.string()).optional().describe("e.g. { \"members\": \"Yes\", \"combat\": \">100\" }"),
      category: z.string().optional().describe("e.g. 'Slayer monsters'"),
      folder: z.string().optional(),
      limit: z.number().int().min(1).max(100).optional(),
    }),
    local: true,
    run: async ({ pattern, fields, category, folder, limit }) => {
      if (!pattern && !fields && !category) return { data: { error: "Give a pattern, fields or category." }, label: "Searched the wiki", detail: "Nothing to search for" };
      const data = await grepWiki({ pattern, fields, category, folder, limit });
      const what = [
        pattern && `/${pattern}/`,
        category && `category ${category}`,
        ...Object.entries(fields ?? {}).map(([k, v]) => `${k} ${/^[<>=]/.test(v) ? v : `= ${v}`}`),
      ].filter(Boolean).join(", ");
      return {
        data,
        label: `Searched the wiki${folder ? `'s ${folder}` : ""} for ${what}`,
        detail: `${data.pagesMatched} page${data.pagesMatched === 1 ? "" : "s"} matched`,
      };
    },
  }),
  defineTool({
    name: "wiki_read",
    description:
      "Read a page from the local OSRS Wiki copy by title, alias or path (case and folder don't need to be exact). Returns its header (url, categories, infobox fields), " +
      `the page text (up to ${(14_000).toLocaleString("en-GB")} characters) and its section outline. Pass a section number or heading to read just that part, ` +
      "or headerOnly to get just the header, outline and page length. If no page matches, returns the closest titles instead.",
    schema: z.object({
      page: z.string().min(1).describe("Title, alias or path, e.g. 'Dragon Slayer I', 'DS1' or 'quests/Dragon Slayer I.md'"),
      section: z.union([z.string(), z.number()]).optional(),
      headerOnly: z.boolean().optional(),
    }),
    local: true,
    run: async ({ page, section, headerOnly }) => {
      const data = await readWiki(page, section, headerOnly);
      if (!data.found) {
        return {
          data: { error: `No page "${page}" in the local wiki copy.`, closestTitles: data.suggestions },
          label: `Tried to read "${page}"`,
          detail: "Not in the local copy",
        };
      }
      return {
        data,
        label: `Read "${data.title}"${"section" in data && data.section ? ` (${data.section})` : headerOnly ? " (header)" : ""}`,
        sources: [{ title: `OSRS Wiki: ${data.title}`, url: data.url }],
      };
    },
  }),
  defineTool({
    name: "wiki_search",
    description: "Search the live Old School RuneScape Wiki (every page, always current). Returns page titles, urls and snippets. Pages in the local copy hold the same text, converted to markdown.",
    schema: z.object({ query: z.string().min(1) }),
    run: async ({ query }) => {
      const results = await searchWiki(query);
      return {
        data: results,
        label: `Searched the wiki for "${query}"`,
        detail: results.length ? `Top result: ${results[0].title}` : "No results",
      };
    },
  }),
  defineTool({
    name: "wiki_page",
    description:
      "Read a page from the live OSRS Wiki as raw wikitext (truncated to ~15k chars); pages in the local copy hold the same text, converted to markdown. " +
      "Also returns the page's section list; pass a section index to read just that section.",
    schema: z.object({
      title: z.string().min(1).describe("Exact page title, e.g. 'Dragon Slayer I'"),
      section: z.number().int().min(0).optional(),
    }),
    run: async ({ title, section }) => {
      const page = await readWikiPage(title, section);
      const sectionName = section === undefined ? undefined : page.sections.find((s) => s.startsWith(`${section}:`))?.slice(`${section}: `.length);
      return {
        data: page,
        label: `Read "${page.title}" on the wiki`,
        detail: sectionName ? `Section: ${sectionName}` : undefined,
        sources: [{ title: `OSRS Wiki: ${page.title}`, url: page.url }],
      };
    },
  }),
  defineTool({
    name: "ge_price",
    description:
      "Live Grand Exchange price for an item from the OSRS Wiki real-time prices API: instant buy/sell price, items traded in the last hour, and the 4-hour buy limit.",
    schema: z.object({ item: z.string().min(1) }),
    run: async ({ item }) => {
      const price = await lookupPrice(item);
      if (!price) return { data: { error: `No GE item matching "${item}".` }, label: `Checked the GE price of ${item}`, detail: "Item not found" };
      const gp = (n: number | null) => (n === null ? "?" : `${n.toLocaleString("en-GB")} gp`);
      return {
        data: price,
        label: `Checked the GE price of ${price.name}`,
        detail: `${gp(price.instantBuy)} buy / ${gp(price.instantSell)} sell, ${price.tradedLastHour.toLocaleString("en-GB")} traded in the last hour`,
        sources: [{ title: `${price.name} GE prices`, url: price.url }],
      };
    },
  }),
];

/** The tools to offer right now: the local-wiki ones only once a copy has been synced. */
export function activeTools(): PlannerTool[] {
  const local = mirrorAvailable();
  return tools.filter((t) => local || !t.local);
}

export interface ToolCall {
  name: string;
  input: unknown;
  /** Length of what the model was sent back. */
  outputChars: number;
  ok: boolean;
}

const listeners = new Set<(call: ToolCall) => void>();

/** Hears every tool call with its input and output size (for the wiki eval). Returns an unsubscribe function. */
export function onToolCall(listener: (call: ToolCall) => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export async function runTool(name: string, rawInput: unknown): Promise<{ ok: boolean; output: string; step: ToolStep }> {
  const result = await execute(name, rawInput);
  for (const l of listeners) l({ name, input: rawInput, outputChars: result.output.length, ok: result.ok });
  return result;
}

async function execute(name: string, rawInput: unknown): Promise<{ ok: boolean; output: string; step: ToolStep }> {
  const t = activeTools().find((x) => x.name === name);
  const failed = (label: string, output: string) => ({ ok: false, output, step: { name, label, detail: output, sources: [], ok: false } });
  if (!t) return failed(name, `Unknown tool: ${name}`);

  const parsed = t.schema.safeParse(rawInput);
  if (!parsed.success) return failed(name, `Invalid input: ${parsed.error.message}`);
  try {
    const outcome = await t.run(parsed.data);
    return {
      ok: true,
      output: JSON.stringify(outcome.data),
      step: { name, label: outcome.label, detail: outcome.detail, sources: outcome.sources ?? [], ok: true },
    };
  } catch (err) {
    return failed(name, `Tool failed: ${err instanceof Error ? err.message : String(err)}`);
  }
}
