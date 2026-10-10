import { z } from "zod";
import { getPlayer } from "./osrs/player.js";
import { findMoneyMakers } from "./osrs/moneyMakers.js";
import { readWikiPage, searchWiki, wikiUrl } from "./osrs/wiki.js";
import { lookupPrice } from "./osrs/prices.js";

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
      "Quests and diaries come from the WikiSync RuneLite plugin; if the player hasn't synced, quests is null and you must ask them instead of assuming.",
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
      "Each result has a wiki url to cite. Profit figures use cached wiki prices and assume efficient play. " +
      "'otherRequirements' is free text (items, diaries) that you must check yourself. " +
      "Use includeNearMisses to see methods the player is 1-2 requirements away from.",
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
    name: "wiki_search",
    description: "Search the Old School RuneScape Wiki. Returns page titles, urls and snippets.",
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
      "Read an OSRS Wiki page as wikitext (truncated to ~15k chars). Read the real page before giving locations, requirements, drops or step-by-step instructions. " +
      "For long pages, first read without a section to get the section list, then request a section index.",
    schema: z.object({
      title: z.string().min(1).describe("Exact page title, e.g. 'Money making guide/Hunting pyre foxes'"),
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
      "Live Grand Exchange price for an item from the OSRS Wiki real-time prices API: instant buy/sell price, items traded in the last hour, and the 4-hour buy limit. " +
      "Check volume before recommending a method that produces a lot of one item.",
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

export async function runTool(name: string, rawInput: unknown): Promise<{ ok: boolean; output: string; step: ToolStep }> {
  const t = tools.find((x) => x.name === name);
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
