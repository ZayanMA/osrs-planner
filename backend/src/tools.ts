import { z } from "zod";
import { config } from "./config.js";
import { FREE_TO_PLAY_QUERY_NOTE, membersFlags, membersNote, membersSteps, membersStepsError } from "./f2p.js";
import { getPlayer } from "./osrs/player.js";
import { readWikiPage, searchWiki, wikiUrl } from "./osrs/wiki.js";
import { lookupPrice } from "./osrs/prices.js";
import { createGroup, doneSteps, getTracking, groupFromPlan, planStepsChanged, QuestError, questGuide, questProgress, tickSteps, trackQuest, untrackQuest, updateGroup } from "./quests.js";
import { Check, createPlan, editPlan, getPlan, listPlanViews, PlanEdit, savePlan, StepInput, viewPlan, type Plan, type PlanView } from "./plans.js";
import { SCHEMA } from "./wiki/db.js";
import { mirrorAvailable, readWiki } from "./wiki/local.js";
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
  /** A plan the call saved or changed, for the UI to link to. */
  plan?: { id: string; title: string };
}

interface ToolOutcome {
  /** Sent to the model. */
  data: unknown;
  label: string;
  detail?: string;
  sources?: Source[];
  plan?: { id: string; title: string };
}

/** What the conversation a tool runs in knows: the player's account and the chat. */
export interface ToolContext {
  username?: string;
  chatId?: string;
  /** Free-to-play mode (Settings): tools hide or flag members content. */
  freeToPlay?: boolean;
}

/**
 * One definition per tool, shared by every provider. Each provider adapts these
 * to its own tool format (Agent SDK MCP tools, Messages API tools, Ollama functions).
 */
export interface PlannerTool<S extends z.ZodObject = z.ZodObject> {
  name: string;
  /** Under MAX_DESCRIPTION_CHARS: Claude Code cuts longer ones off. */
  description: string;
  /** Longer notes than the description has room for, returned instead of running the tool when it's called with help: true. */
  help?: string;
  schema: S;
  /** Needs the local wiki copy; hidden until `npm run wiki:sync` has made one. */
  local?: boolean;
  /** Saves something (only ever under the plans or quest tracking directories); every other tool only reads. */
  writes?: boolean;
  run: (input: z.infer<S>, context: ToolContext) => Promise<ToolOutcome>;
}

/** Claude Code shows the model only this much of an MCP tool's description, so every description must fit. */
export const MAX_DESCRIPTION_CHARS = 4096;

function defineTool<S extends z.ZodObject>(t: PlannerTool<S>): PlannerTool {
  if (t.description.length > MAX_DESCRIPTION_CHARS) {
    console.warn(`${t.name}'s description is ${t.description.length} characters, over the ${MAX_DESCRIPTION_CHARS} Claude Code shows: move some of it to help.`);
  }
  return t as unknown as PlannerTool;
}

/** SCHEMA without column types, which take room and say little ("Text comparisons ... ignore case" covers the collations). */
const COMPACT_SCHEMA = SCHEMA
  .replace(/^CREATE (VIRTUAL )?TABLE /gm, "")
  .replace(/ (TEXT|INTEGER|REAL)( COLLATE NOCASE| PRIMARY KEY)?(?=[,)])/g, "")
  .replace(/;$/gm, "")
  .replace(/ USING fts5\(((?:\w+, )*\w+), content='(\w+)', content_rowid='(\w+)'.*$/m, " ($1): full-text index of $2 (rowid = $2.$3), words stemmed");

/** Tables wiki_query adds to each query, besides SCHEMA. */
const QUERY_EXTRA_TABLES =
  "With username: player (username, combat_level, total_level, quest_data: 0 if there is no quest data), player_skills (skill, level), " +
  "player_quests (quest, status: 'completed' | 'in progress' | 'not started'), player_diaries (area, tier) for completed tiers.\n" +
  "Always: money_makers (page, url, activity, category, members, intensity, profit_per_hour, requirements: e.g. 'Hunter 57, Magic 54 (optional)', other_requirements, " +
  "missing: with username, the levels and quests the player lacks, null if none; more in help), obsolete_money_makers (same columns; obsolete_reason says why).";

const username = z.string().min(1).max(12).describe("The player's OSRS username (RSN)");

const hiscoresSource = (name: string): Source => ({
  title: `${name} on the OSRS Hiscores`,
  url: `${config.externalApis.hiscoresBaseUrl}/m=hiscore_oldschool/hiscorepersonal?user1=${encodeURIComponent(name)}`,
});

const notFound = (name: string): ToolOutcome => ({
  data: { error: `No Hiscores or WikiSync data found for "${name}".` },
  label: `Looked up ${name}`,
  detail: "Player not found",
});

/**
 * What a wiki_query reads, by the tables it names, most specific first: shown in the chat instead of a bare
 * "queried the database", and rows names what each result row is.
 */
const QUERY_TOPICS: { tables: string[]; topic: string; rows?: string; secondary?: boolean }[] = [
  // Before obsolete_money_makers, so a query looking a method up in both reads as money making guides.
  { tables: ["money_makers", "money_maker_requirements", "members_money_makers"], topic: "money making guides", rows: "guide" },
  { tables: ["obsolete_money_makers"], topic: "obsolete money making guides", rows: "guide" },
  { tables: ["training_methods"], topic: "training methods", rows: "method" },
  { tables: ["quest_order"], topic: "the optimal quest order", rows: "quest" },
  { tables: ["drops"], topic: "drop tables", rows: "drop" },
  { tables: ["sections", "sections_fts"], topic: "wiki page text", rows: "section" },
  { tables: ["requirements", "links"], topic: "quest requirements and unlocks" },
  { tables: ["fields"], topic: "wiki stats" },
  // Usually joined in for another table's sake, so only named when nothing else is.
  { tables: ["player_quests", "player_diaries"], topic: "quest and diary progress", secondary: true },
  { tables: ["pages", "aliases", "categories"], topic: "wiki pages", rows: "page", secondary: true },
];

/** The topics of the tables a query reads (the names after FROM and JOIN), most specific first. */
export function queryTopics(sql: string) {
  const tables = new Set([...sql.matchAll(/\b(?:from|join)\s+(\w+)/gi)].map((m) => m[1].toLowerCase()));
  const used = QUERY_TOPICS.filter((t) => t.tables.some((name) => tables.has(name)));
  const main = used.filter((t) => !t.secondary);
  return main.length ? main : used.slice(0, 1);
}

/** e.g. "Searched money making guides for Zezima", "Searched drop tables and wiki stats". */
export function queryLabel(sql: string, username?: string): string {
  const topics = queryTopics(sql).map((t) => t.topic);
  // A method looked up in both money making tables is one search of the guides.
  const shown = topics[0] === "money making guides" ? topics.filter((t) => t !== "obsolete money making guides") : topics;
  return `Searched ${shown.length ? shown.slice(0, 2).join(" and ") : "the wiki database"}${username ? ` for ${username}` : ""}`;
}

/** Which part of a page wiki_read returned, for its label: " (Rewards)", " (outline)", "" for the whole page. */
function readPart(data: Extract<Awaited<ReturnType<typeof readWiki>>, { found: true }>, headerOnly?: boolean): string {
  if (headerOnly) return " (header)";
  if ("parts" in data) return ` (${data.parts.map((p) => p.section).join(", ")})`;
  return "intro" in data ? " (outline)" : "";
}

export const tools: PlannerTool[] = [
  defineTool({
    name: "get_player",
    description:
      "Get a player's skill levels, combat level, completed/in-progress quests, achievement diaries and boss/minigame counts. " +
      "Quests come from the Quest State Exporter RuneLite plugin's local file (live) or WikiSync, whichever is newer; diaries from WikiSync. Either is null without that data.",
    schema: z.object({ username }),
    run: async ({ username }) => {
      const player = await getPlayer(username);
      if (!player) return notFound(username);
      const sources = [hiscoresSource(player.username)];
      if (player.sources.wikisync) sources.push({ title: player.sources.quests === "wikisync" ? "WikiSync (quests and diaries)" : "WikiSync (diaries)", url: wikiUrl("RuneScape:WikiSync") });
      // The not-started list is for the UI's quest tab; it's long and the model doesn't need it.
      const quests = player.quests && { completed: player.quests.completed, inProgress: player.quests.inProgress };
      return {
        data: { ...player, quests, hiscoresUrl: sources[0].url },
        label: `Looked up ${player.username}'s account`,
        detail: `Combat ${player.combatLevel}, total ${player.totalLevel}${player.quests ? `, ${player.quests.completed.length} quests done` : ", no quest data (no WikiSync or Quest State Exporter)"}`,
        sources,
      };
    },
  }),
  defineTool({
    name: "wiki_query",
    description:
      "Run one read-only SQLite SELECT against a database built from the local OSRS Wiki copy. Returns at most 200 rows / ~10k characters ('more' if cut). " +
      "Covers quests, items, monsters, drops, page text, training methods, the optimal quest order and money makers; with username, the player's account. " +
      "Pages are nodes and links typed edges, so chains can be followed WITH RECURSIVE. Comparisons on titles and names ignore case. Select pages.url for any page you cite. " +
      "sections_fts MATCH finds which section of which page covers something, without reading whole pages. " +
      "help: true (no sql) returns more notes and example queries.\n" +
      `Tables:\n${COMPACT_SCHEMA}\n${QUERY_EXTRA_TABLES}\n` +
      "Notes: pages.folder is e.g. 'quests', 'quests/miniquests', 'bosses', 'items/equipment/ring'. pages.members is 1, 0 or null. pages.variant is null for the normal, current in-game page; add variant IS NULL to leave out LMS, beta, Leagues and other variants. " +
      "out_of_date (pages, sections, training_methods) marks what the wiki warns may be outdated: say so if you use it. " +
      "Never recommend obsolete_money_makers; look a method up in both tables (UNION ALL) and say if it's obsolete and why. " +
      "For a player's money makers, take money_makers WHERE missing IS NULL by profit (LIMIT 40) and favour ones using their best skills; " +
      "'Combat/High' guides need strong combat stats and gear even when requirements lists none. " +
      "fields holds each page's infobox fields (e.g. 'combat', 'slot', 'melee strength', 'high alch'; quests also 'quest points reward', 'difficulty'), " +
      "one row per version on multi-version pages; num is the first number in value. " +
      "Links point from source to target ('Troll Stronghold' requires 'Death Plateau'). " +
      "links.kind is 'requires' (a quest's requirements: depth 1 for its own, 2+ for ones it inherits from those; also non-quest pages, so join pages to keep quests), " +
      "'required_for' (what needs a quest: quests, diaries, other content; join pages with folder LIKE 'quests%' to count only quests), " +
      "'alternative' (an either/or, not needed: e.g. 'The Fremennik Trials' alternative 'Horror from the Deep', which Rag and Bone Man II accepts instead), " +
      "'location' (where an NPC, monster or shop is) or 'mentions' (any other link in the page text); depth is only set on links from requirements. " +
      "To suggest quests for a player, rank their unfinished quests by how many quests require them at depth 1, " +
      "with columns listing each one's missing skills (group_concat over requirements and player_skills) and unfinished depth 1 prerequisite quests, " +
      "and only suggest quests the query checked, saying for each whether the player can start it. " +
      "requirements.type is 'skill', 'quest_points' or 'combat'; boostable is 1, 0 or null. drops.rate is the drop chance as a fraction (1 = always), version is the monster variant or drop table section. " +
      "aliases maps redirects (e.g. 'DS2') to titles.",
    help:
      "sections holds every page's text split at its headings: idx is the wiki_read section number (0 is the introduction), path the headings above it and its own ('Rewards > Experience'), " +
      "text the section's own text without its subsections, chars its length. sections_fts is a full-text index of it (words are stemmed): " +
      "find which section of which page talks about something with sections_fts MATCH, rank by rank, and use snippet(sections_fts, 2, '', '', '…', 30) for a short excerpt " +
      "instead of reading whole pages; then wiki_read that section, or select its text when it's short.\n" +
      "training_methods holds each training guide's methods (guide is the page, skill e.g. 'Agility', 'Melee', 'Cooking'; free-to-play guides are titled 'Free-to-play ... training'): " +
      "levels as written, min_level and max_level (null when open-ended), xp_per_hour as written and xp_rate (its highest number), details (other columns or the start of the section's text). " +
      "quest_order is the wiki's Optimal quest guide in order (position from 1, quest, quest_points, notes, location); it has about 240 rows and long notes, so select only the rows and columns you need; cite the url of the page 'Optimal quest guide'.\n" +
      "With username, the query can also use temporary tables for that player: player (username, combat_level, total_level, quest_data: 0 if there is no quest data), " +
      "player_skills (skill, level), player_quests (quest, status: 'completed' | 'in progress' | 'not started'), player_diaries (area, tier) for completed tiers.\n" +
      "Money making guides are tables too, with profit per hour calculated by the wiki from current prices, assuming efficient play: " +
      "money_makers (page, url, activity, category, members, intensity, profit_per_hour, recurring, profit_per_run, run_minutes, recurrence, " +
      "requirements: skill levels and quests as one line, other_requirements: free text such as items or diaries, " +
      "missing: with username, the required levels and quests the player doesn't have, null if they meet them all; quests are only checked with quest data, otherwise listed as 'quest progress unknown') and " +
      "money_maker_requirements (page, type: 'skill' | 'quest', name: a skill, 'Combat level' or a quest, level, optional: 1 if only recommended), the same requirements a row each. " +
      "A guide's quest field sometimes links items or places too, which appear as quest requirements; missing leaves out names that aren't quests. " +
      "Recurring guides (farm runs, birdhouses: recurring = 1) have profit_per_run, run_minutes per run and recurrence (how often, e.g. '90 minutes') instead of profit_per_hour. " +
      "money_makers holds only guides the wiki counts as worthwhile; the ones it counts as obsolete are in obsolete_money_makers, which has the same columns (so SELECT * from both UNION ALL lines up), with obsolete_reason: " +
      "'low profit: ...' (below the wiki's thresholds at current prices) or 'marked obsolete by the wiki's editors'. Look a method up in both when the player asks about it by name.\n" +
      "out_of_date: sections.out_of_date and training_methods.out_of_date are 1 under a notice the wiki puts on parts of pages an update may have made wrong " +
      "(the notice is in the text, starting 'Out of date:'); pages.out_of_date is 'whole page', the paths of the sections with a notice, or null.\n" +
      "places has where each NPC, monster, shop or location is on the game map, from its infobox: x and y in game tiles, plane 0 for the ground floor, " +
      "map_id set for dungeons and instances that have a map of their own.\n" +
      "Examples:\n" +
      "SELECT f.title, f.value FROM fields f JOIN pages p USING (title) WHERE p.folder = 'items/equipment/ring' AND p.variant IS NULL AND f.field = 'melee strength' ORDER BY f.num DESC LIMIT 10\n" +
      "SELECT monster, version, quantity, rarity FROM drops WHERE item = 'Abyssal whip' ORDER BY rate DESC\n" +
      "SELECT s.title, s.idx, s.path, s.chars, snippet(sections_fts, 2, '', '', '…', 30) AS excerpt FROM sections_fts JOIN sections s ON s.id = sections_fts.rowid " +
      "WHERE sections_fts MATCH 'slayer points' ORDER BY rank LIMIT 8\n" +
      "SELECT method, levels, xp_per_hour FROM training_methods WHERE guide = 'Agility training' AND min_level < 70 AND coalesce(max_level, 99) > 50 ORDER BY xp_rate DESC\n" +
      "SELECT r.name, r.level, s.level AS have FROM requirements r LEFT JOIN player_skills s ON s.skill = r.name WHERE r.title = 'Dragon Slayer II' AND r.type = 'skill'\n" +
      "-- Direct quest prerequisites the player hasn't completed (leave out depth = 1 for the whole tree):\n" +
      "SELECT l.target FROM links l JOIN pages p ON p.title = l.target AND p.folder LIKE 'quests%' WHERE l.source = 'Lunar Diplomacy' AND l.kind = 'requires' AND l.depth = 1 " +
      "AND l.target NOT IN (SELECT quest FROM player_quests WHERE status = 'completed')\n" +
      "-- Which quests unlock the most for a player: unfinished quests ranked by how many quests need them directly, " +
      "with the skills and quests the player is still missing for each (null: none), so every suggestion can say whether they can start it:\n" +
      "SELECT q.title, q.url, (SELECT COUNT(*) FROM links u JOIN pages up ON up.title = u.source AND up.folder LIKE 'quests%' WHERE u.target = q.title AND u.kind = 'requires' AND u.depth = 1) AS unlocks, " +
      "(SELECT group_concat(r.name || ' ' || r.level) FROM requirements r LEFT JOIN player_skills s ON s.skill = r.name WHERE r.title = q.title AND r.type = 'skill' AND coalesce(s.level, 1) < r.level) AS missing_skills, " +
      "(SELECT group_concat(l.target) FROM links l JOIN pages lp ON lp.title = l.target AND lp.folder LIKE 'quests%' WHERE l.source = q.title AND l.kind = 'requires' AND l.depth = 1 " +
      "AND l.target NOT IN (SELECT quest FROM player_quests WHERE status = 'completed')) AS missing_quests " +
      "FROM pages q WHERE q.folder LIKE 'quests%' AND q.title NOT IN (SELECT quest FROM player_quests WHERE status = 'completed') ORDER BY unlocks DESC LIMIT 15\n" +
      "-- Every quest a quest leads to, down the chain (UNION stops cycles):\n" +
      "WITH RECURSIVE leads_to(quest) AS (SELECT target FROM links WHERE source = 'Death Plateau' AND kind = 'required_for' " +
      "UNION SELECT l.target FROM links l JOIN leads_to ON l.source = leads_to.quest WHERE l.kind = 'required_for') " +
      "SELECT quest FROM leads_to JOIN pages p ON p.title = quest WHERE p.folder LIKE 'quests%'",
    schema: z.object({
      sql: z.string().min(1).optional(),
      username: username.optional().describe("Adds the player_* tables for this player"),
      help: z.boolean().optional(),
    }),
    local: true,
    run: async ({ sql, username }, ctx) => {
      if (!sql) return { data: { error: "Give sql, or help: true for notes and examples." }, label: "Queried the wiki database", detail: "No query" };
      if (!databaseAvailable()) return { data: { error: "The wiki database hasn't been built yet: run a full wiki sync." }, label: "Queried the wiki database", detail: "No database" };
      const player = username ? await getPlayer(username) : undefined;
      if (username && !player) return notFound(username);
      const data = await queryWikiDb(sql, player ?? undefined, { freeToPlay: ctx.freeToPlay });
      return {
        data: ctx.freeToPlay && !("error" in data) ? { ...data, freeToPlay: FREE_TO_PLAY_QUERY_NOTE } : data,
        label: queryLabel(sql, player?.username),
        detail: "error" in data ? data.error : `${data.rowCount}${data.more ? "+" : ""} ${queryTopics(sql)[0]?.rows ?? "row"}${data.rowCount === 1 ? "" : "s"}`,
        sources: player ? [hiscoresSource(player.username)] : [],
      };
    },
  }),
  defineTool({
    name: "wiki_read",
    description:
      "Read a page from the local OSRS Wiki copy by title, alias (abbreviations and common misspellings too) or path; case and folder don't need to be exact, and a miss returns the closest titles. " +
      "Short pages come back whole. Longer ones return their header (url, categories, infobox fields), introduction and an outline with each section's size; " +
      "the introduction often answers an overview question by itself. Otherwise pass section (a number or heading, or a list, e.g. [3, 'Rewards']) to read just those; " +
      "a section includes its subsections, so pick the smallest ones that answer the question. " +
      `full: true returns the whole page (up to ${(14_000).toLocaleString("en-GB")} characters); only use it when the question needs all of it. ` +
      "headerOnly returns just the header and outline.",
    schema: z.object({
      page: z.string().min(1).describe("Title, alias or path, e.g. 'Dragon Slayer I', 'DS1', 'Dragon Slayer I/Quick guide' or 'quests/Dragon Slayer I'"),
      section: z.union([z.string(), z.number(), z.array(z.union([z.string(), z.number()])).max(6)]).optional(),
      full: z.boolean().optional(),
      headerOnly: z.boolean().optional(),
    }),
    local: true,
    run: async ({ page, section, full, headerOnly }, ctx) => {
      const data = await readWiki(page, { section, full, headerOnly });
      if (!data.found) {
        return {
          data: { error: `No page "${page}" in the local wiki copy.`, closestTitles: data.suggestions },
          label: `Tried to read "${page}"`,
          detail: "Not in the local copy",
        };
      }
      // In free-to-play mode, say when the page is members-only or unflagged, so the model can't miss it.
      const flag = ctx.freeToPlay ? (await membersFlags([data.title])).get(data.title.toLowerCase()) : undefined;
      const note = flag && membersNote("what this page covers", flag.members);
      return {
        data: note ? { ...data, freeToPlay: note } : data,
        label: `Read "${data.title}"${readPart(data, headerOnly)}`,
        sources: [{ title: `OSRS Wiki: ${data.title}`, url: data.url }],
      };
    },
  }),
  defineTool({
    name: "wiki_search",
    description:
      "Search the live Old School RuneScape Wiki (every page, always current). Returns page titles, urls and snippets. " +
      "The local copy holds the same gameplay pages, converted to markdown: wiki_read finds them by title, alias or misspelling, and wiki_query's pages, aliases and sections_fts search them.",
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
    run: async ({ item }, ctx) => {
      const price = await lookupPrice(item);
      if (!price) return { data: { error: `No GE item matching "${item}".` }, label: `Checked the GE price of ${item}`, detail: "Item not found" };
      const gp = (n: number | null) => (n === null ? "?" : `${n.toLocaleString("en-GB")} gp`);
      const note = ctx.freeToPlay ? membersNote(price.name, price.members) : undefined;
      return {
        data: note ? { ...price, freeToPlay: note } : price,
        label: `Checked the GE price of ${price.name}`,
        detail: `${gp(price.instantBuy)} buy / ${gp(price.instantSell)} sell, ${price.tradedLastHour.toLocaleString("en-GB")} traded in the last hour`,
        sources: [{ title: `${price.name} GE prices`, url: price.url }],
      };
    },
  }),
  defineTool({
    name: "quest_progress",
    description:
      "The player's tracked quests (they can do several at once; tracked in the app's quest guide or with track_quest), in order: " +
      "the ones they can do now first, each with its current step (the first one not ticked off) in full for the first few: dialogue options in order, " +
      "location (coordinates; plane 0 is the ground floor), NPCs, items, its stage's items required and the next steps; then quests whose group is waiting, with what it waits for " +
      "(e.g. a level). Also each quest's group, how many steps are ticked, whether the account shows it started or completed (Quest State Exporter or WikiSync), and which are finished. " +
      "Use it first for \"what do I do next?\": pick across quests, not only within one. quest narrows it to one quest. Cite guideUrl. " +
      "If quests is empty they aren't tracking any: ask which one, or use quest_steps.",
    schema: z.object({
      username: username.optional().describe("Defaults to the player's"),
      quest: z.string().min(1).optional().describe("Just this tracked quest"),
    }),
    local: true,
    run: async ({ username: name, quest }, ctx) => {
      const who = name ?? ctx.username;
      if (!who) return { data: { error: "No username: ask the player for their RSN." }, label: "Checked quest progress", detail: "No username" };
      const progress = await questProgress(who, { upcoming: 3, quest });
      const first = progress.quests[0];
      return {
        data: progress,
        label: quest && first ? `Checked ${who}'s progress in ${first.quest}` : `Checked ${who}'s tracked quests`,
        detail: progress.quests.length
          ? progress.quests.length === 1
            ? `${first.done} / ${first.total} steps ticked${first.current ? `, on step ${first.current.id}` : ""}${first.status ? `; ${first.status} in game` : ""}`
            : `${progress.quests.length} quests on the go${progress.finished.length ? `, ${progress.finished.length} finished` : ""}`
          : progress.finished.length ? "Every tracked quest is finished" : "Not tracking a quest",
        sources: progress.quests.slice(0, 4).map((q) => ({ title: `OSRS Wiki: ${q.quest}/Quick guide`, url: q.guideUrl })),
      };
    },
  }),
  defineTool({
    name: "quest_steps",
    description:
      "A quest's quick guide from the local wiki copy as numbered steps under its stages (headings): each step's text, dialogue options in order (key is what to press), " +
      "location (coordinates of the NPC or place), NPCs, items and images, each stage's items required and recommended, and the quest's start, items, recommended and kills. " +
      "from and count pick a range of steps (default: all of them, which can be long); with username, steps the player has ticked are marked done. " +
      "Quicker and more structured than wiki_read of the quick guide.",
    schema: z.object({
      quest: z.string().min(1).describe("Quest title or alias, e.g. 'Dragon Slayer I' or 'DS1'"),
      from: z.string().optional().describe("First step id to return"),
      count: z.number().int().min(1).max(100).optional(),
      username: username.optional(),
    }),
    local: true,
    run: async ({ quest, from, count, username: name }) => {
      const done = name ? (await getTracking(name)).quests : {};
      const first = await questGuide(quest);
      if (!first) return { data: { error: `There's no quick guide for "${quest}" in the local wiki copy. Try wiki_read for the quest page.` }, label: `Looked for ${quest}'s guide`, detail: "No quick guide" };
      const guide = (await questGuide(quest, new Set(done[first.quest]?.done ?? [])))!;
      const ids = guide.stages.flatMap((s) => s.steps.map((st) => st.id));
      const start = from ? Math.max(ids.indexOf(from), 0) : 0;
      const wanted = new Set(ids.slice(start, count ? start + count : undefined));
      const stages = guide.stages
        .map(({ pins: _pins, itemLinks: _links, ...s }) => ({ ...s, steps: s.steps.filter((st) => wanted.has(st.id)).map(({ links: _l, ...st }) => st) }))
        .filter((s) => s.steps.length);
      return {
        data: {
          quest: guide.quest, url: guide.url, total: guide.total, ...(name ? { done: guide.stages.flatMap((s) => s.steps).filter((s) => s.done).length } : {}),
          // Where to start and what to bring, from the quest page; the steps assume them.
          ...(guide.questDetails ? { start: guide.questDetails.start?.text, items: guide.questDetails.items.map((i) => i.text), recommended: guide.questDetails.recommended.map((i) => i.text), kills: guide.questDetails.kills.map((i) => i.text) } : {}),
          stages,
        },
        label: `Read ${guide.quest}'s quick guide${wanted.size < ids.length ? ` (steps ${[...wanted][0]}–${[...wanted].pop()})` : ""}`,
        detail: `${guide.total} steps in ${guide.stages.length} stages`,
        sources: [{ title: `OSRS Wiki: ${guide.guide}`, url: guide.url }],
      };
    },
  }),
  defineTool({
    name: "track_quest",
    description:
      "Change the player's quest tracking when they ask (\"I'm doing DS1\", \"track Monkey Madness too\", \"I've done the map pieces\", \"skip to the boat\"): " +
      "start tracking a quest (they can track several), stop (untrack: true; ticks are kept), or tick steps off as done (or not done) by their ids from quest_progress or quest_steps; " +
      "ticking also starts tracking. group puts the quest in a group by name (made if it doesn't exist, as a sub-group of parentGroup if given; null takes it out); " +
      "groupConditions sets what the account needs before that group opens, as plan checks (e.g. [{\"type\":\"skill\",\"skill\":\"Attack\",\"level\":60}]). " +
      "Only use groups when the player asks for them or a plan orders quests. Returns that quest's progress as quest_progress does.",
    schema: z.object({
      username: username.optional().describe("Defaults to the player's"),
      quest: z.string().min(1).describe("Quest title or alias"),
      untrack: z.boolean().optional().describe("Stop tracking it"),
      done: z.array(z.string()).max(200).optional().describe("Step ids to tick off in that quest"),
      undone: z.array(z.string()).max(200).optional().describe("Step ids to untick"),
      group: z.string().trim().min(1).max(80).nullable().optional().describe("Group to put it in, by name; null takes it out of its group"),
      parentGroup: z.string().trim().min(1).max(80).optional().describe("For a new group: the group to make it a sub-group of"),
      groupConditions: z.array(Check).max(6).optional().describe("The group's conditions; [] clears them"),
    }),
    local: true,
    writes: true,
    run: async ({ username: name, quest, untrack, done, undone, group, parentGroup, groupConditions }, ctx) => {
      const who = name ?? ctx.username;
      if (!who) return { data: { error: "No username: ask the player for their RSN." }, label: "Tried to track a quest", detail: "No username" };
      let title: string | null;
      try {
        if (untrack) {
          title = await untrackQuest(who, quest);
          const progress = await questProgress(who);
          return {
            data: { untracked: title, ...progress },
            label: title ? `Stopped tracking ${title} for ${who}` : `${quest} wasn't tracked`,
            detail: `${progress.quests.length} quest${progress.quests.length === 1 ? "" : "s"} still tracked`,
          };
        }
        title = await trackQuest(who, quest);
        if (group) {
          const groups = (await getTracking(who)).groups;
          const existing = groups.find((g) => g.name.toLowerCase() === group.toLowerCase());
          if (existing) {
            await trackQuest(who, title, { group: existing.id });
            if (groupConditions) await updateGroup(who, existing.id, { conditions: groupConditions });
          } else {
            await createGroup(who, { name: group, parent: parentGroup, conditions: groupConditions }, [title]);
          }
        } else if (group === null) {
          await trackQuest(who, title, { group: null });
        }
        if (done?.length) await tickSteps(who, title, done, true);
        if (undone?.length) await tickSteps(who, title, undone, false);
      } catch (err) {
        if (err instanceof QuestError) return { data: { error: err.message }, label: "Tried to track a quest", detail: err.message };
        throw err;
      }
      const progress = await questProgress(who, { quest: title });
      const q = progress.quests[0];
      return {
        data: q ? progress : { ...progress, note: `${title} is finished: every step is ticked, or the account shows it completed.` },
        label: done?.length || undone?.length ? `Ticked steps in ${title} for ${who}` : `Tracking ${title} for ${who}`,
        detail: q ? `${q.done} / ${q.total} steps ticked${q.group ? ` · ${q.group}` : ""}` : "Finished",
      };
    },
  }),
  defineTool({
    name: "create_plan",
    description:
      "Save a goal plan to the player's My Plans: a checklist of everything still needed to reach a goal (a quest, boss, money maker, item, unlock). " +
      "Build the steps from the wiki first: wiki_query with username over requirements, money_maker_requirements and the recursive links kind = 'requires' quest tree, " +
      "so you can leave out what the account already has. One step per thing to do: a quest, one skill level target ('Reach 70 Ranged', with a training method in notes), a diary tier, an item to get. " +
      "Give a step a check when the account can show it's done (skill, quest, diary, combat, quest_points): those steps tick themselves. Leave check out for items, POH setup and other things only the player can tick. " +
      "Use exact wiki quest titles in quest checks. Order steps so prerequisites come first (quest_order helps for quests) and set dependsOn to the ids of steps that must be done first. " +
      "Check list_plans first so you don't make a duplicate. When the plan is mostly quests, trackQuests: true also tracks them in the app's quest guide as a group named after the plan, " +
      "split into sub-groups where a level step comes first (by dependsOn, or listed before them). Returns the plan with each step's status and a link to it in the app; link to the plan in your reply.",
    schema: z.object({
      title: z.string().trim().min(1).max(80).describe("Short name, e.g. 'Unlock Vorkath'"),
      goal: z.string().trim().min(1).max(500).describe("What the player asked for"),
      steps: z.array(StepInput).min(1).max(80),
      username: username.optional().describe("The account to track; defaults to the player's"),
      trackQuests: z.boolean().optional().describe("Also track the plan's quests in the quest guide, as a group"),
    }),
    writes: true,
    run: async ({ title, goal, steps, username, trackQuests }, ctx) => {
      const f2p = ctx.freeToPlay ? await membersSteps(steps) : { problems: [], warnings: [] };
      if (f2p.problems.length) return { data: { error: membersStepsError(f2p.problems) }, label: `Didn't save plan: ${title}`, detail: "Needs members content" };
      const { plan, warnings: built } = await createPlan({ title, goal, steps, username: username ?? ctx.username, chatId: ctx.chatId });
      const warnings = [...built, ...f2p.warnings];
      const view = await viewPlan(plan);
      return {
        data: { ...planForModel(view), warnings: warnings.length ? warnings : undefined, ...(trackQuests ? { questGroup: await trackPlanQuests(plan) } : {}) },
        label: `Saved plan: ${plan.title}`,
        detail: progressDetail(view),
        plan: { id: plan.id, title: plan.title },
      };
    },
  }),
  defineTool({
    name: "list_plans",
    description: "List the player's saved plans (My Plans): id, title, tracked username and progress. Use before making a plan, or when the player mentions one.",
    schema: z.object({}),
    run: async () => {
      const plans = await listPlanViews();
      return {
        data: plans.map((p) => ({ id: p.id, title: p.title, goal: p.goal, username: p.username, link: planLink(p.id), progress: p.progress })),
        label: "Checked your plans",
        detail: `${plans.length} plan${plans.length === 1 ? "" : "s"}`,
      };
    },
  }),
  defineTool({
    name: "get_plan",
    description:
      "Read one saved plan with every step's status against its tracked account: done (ticked by hand), auto (the account shows it's done), blocked (waiting on dependsOn), or todo; " +
      "check_unknown says when a check couldn't run (no quest or diary data). Use it for \"what's next on my plan?\".",
    schema: z.object({ id: z.string().describe("Plan id from list_plans") }),
    run: async ({ id }) => {
      const plan = await getPlan(id);
      if (!plan) return { data: { error: `No plan with id ${id}. Use list_plans for ids.` }, label: "Tried to read a plan", detail: "Not found" };
      const view = await viewPlan(plan);
      return {
        data: planForModel(view),
        label: `Read plan: ${plan.title}`,
        detail: progressDetail(view),
        plan: { id: plan.id, title: plan.title },
      };
    },
  }),
  defineTool({
    name: "update_plan",
    description:
      "Change a saved plan when the player asks: rename it, add steps (after a step id, or at the end), edit steps (text, notes, method, group, sources, check, dependsOn, done), remove steps, or reorder them " +
      "(order: every step id). Steps are as in create_plan. Read the plan with get_plan first so you have its step ids. " +
      "Ticking a quest step done also finishes the quest in the quest guide. trackQuests: true tracks the plan's quests in the quest guide as a group, as in create_plan.",
    schema: z.object({ id: z.string().describe("Plan id"), ...PlanEdit.shape, trackQuests: z.boolean().optional() }),
    writes: true,
    run: async ({ id, trackQuests, ...edit }, ctx) => {
      const plan = await getPlan(id);
      if (!plan) return { data: { error: `No plan with id ${id}. Use list_plans for ids.` }, label: "Tried to update a plan", detail: "Not found" };
      // Only what this edit adds or changes is checked: steps saved before the mode was turned on are the player's.
      const f2p = ctx.freeToPlay ? await membersSteps([...(edit.add ?? []), ...(edit.edit ?? [])]) : { problems: [], warnings: [] };
      if (f2p.problems.length) return { data: { error: membersStepsError(f2p.problems) }, label: `Didn't update plan: ${plan.title}`, detail: "Needs members content" };
      const before = doneSteps(plan);
      const warnings = [...(await editPlan(plan, edit)), ...f2p.warnings];
      await savePlan(plan);
      await planStepsChanged(plan, before);
      const view = await viewPlan(plan);
      return {
        data: { ...planForModel(view), warnings: warnings.length ? warnings : undefined, ...(trackQuests ? { questGroup: await trackPlanQuests(plan) } : {}) },
        label: `Updated plan: ${plan.title}`,
        detail: progressDetail(view),
        plan: { id: plan.id, title: plan.title },
      };
    },
  }),
];

/** Tracks a plan's quests as a group in the quest guide, for the model: what was made, or why it couldn't be. */
async function trackPlanQuests(plan: Plan) {
  if (!plan.username) return { error: "The plan doesn't track an account, so its quests can't be tracked." };
  try {
    const made = await groupFromPlan(plan.username, plan);
    return { group: made.group.name, stages: made.stages, skipped: made.skipped.length ? made.skipped : undefined, link: "#quest" };
  } catch (err) {
    if (err instanceof QuestError) return { error: err.message };
    throw err;
  }
}

/** Where a plan opens in the app; the UI handles these links itself. */
const planLink = (id: string) => `#plan/${id}`;

const progressDetail = (v: PlanView) => `${v.progress.done} / ${v.progress.total} steps done${v.username ? `, tracking ${v.username}` : ""}`;

function planForModel(v: PlanView) {
  return {
    id: v.id,
    title: v.title,
    goal: v.goal,
    username: v.username,
    link: planLink(v.id),
    progress: v.progress,
    account: v.account,
    steps: v.steps.map((s) => ({
      id: s.id,
      text: s.text,
      notes: s.notes,
      method: s.method,
      group: s.group,
      check: s.check,
      dependsOn: s.dependsOn,
      status: s.autoDone ? "auto" : s.done ? "done" : s.blockedBy.length ? "blocked" : "todo",
      check_unknown: s.checkStatus === "unknown" ? s.checkNote : undefined,
    })),
  };
}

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
  /** What the model was sent back. */
  output: string;
  ok: boolean;
}

const listeners = new Set<(call: ToolCall) => void>();

/** Hears every tool call with its input and output size (for the wiki eval). Returns an unsubscribe function. */
export function onToolCall(listener: (call: ToolCall) => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export async function runTool(name: string, rawInput: unknown, context: ToolContext = {}): Promise<{ ok: boolean; output: string; step: ToolStep }> {
  const result = await execute(name, rawInput, context);
  for (const l of listeners) l({ name, input: rawInput, outputChars: result.output.length, output: result.output, ok: result.ok });
  return result;
}

async function execute(name: string, rawInput: unknown, context: ToolContext): Promise<{ ok: boolean; output: string; step: ToolStep }> {
  const t = activeTools().find((x) => x.name === name);
  const failed = (label: string, output: string) => ({ ok: false, output, step: { name, label, detail: output, sources: [], ok: false } });
  if (!t) return failed(name, `Unknown tool: ${name}`);

  const parsed = t.schema.safeParse(rawInput);
  if (!parsed.success) return failed(name, `Invalid input: ${parsed.error.message}`);
  if (t.help && (parsed.data as { help?: boolean }).help) {
    return { ok: true, output: JSON.stringify({ help: t.help }), step: { name, label: `Read ${name}'s notes`, sources: [], ok: true } };
  }
  try {
    const outcome = await t.run(parsed.data, context);
    return {
      ok: true,
      output: JSON.stringify(outcome.data),
      step: { name, label: outcome.label, detail: outcome.detail, sources: outcome.sources ?? [], ok: true, plan: outcome.plan },
    };
  } catch (err) {
    return failed(name, `Tool failed: ${err instanceof Error ? err.message : String(err)}`);
  }
}
