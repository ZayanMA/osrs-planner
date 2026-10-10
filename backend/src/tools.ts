import { z } from "zod";
import { getPlayer } from "./osrs/player.js";
import { findMoneyMakers } from "./osrs/moneyMakers.js";
import { readWikiPage, searchWiki } from "./osrs/wiki.js";
import { lookupPrice } from "./osrs/prices.js";

/**
 * One definition per tool, shared by every provider. Each provider adapts these
 * to its own tool format (Agent SDK MCP tools, Messages API tools, Ollama functions).
 */
export interface PlannerTool<S extends z.ZodObject = z.ZodObject> {
  name: string;
  description: string;
  schema: S;
  run: (input: z.infer<S>) => Promise<unknown>;
}

function defineTool<S extends z.ZodObject>(t: PlannerTool<S>): PlannerTool {
  return t as unknown as PlannerTool;
}

const username = z.string().min(1).max(12).describe("The player's OSRS username (RSN)");

export const tools: PlannerTool[] = [
  defineTool({
    name: "get_player",
    description:
      "Get a player's skill levels, combat level, completed/in-progress quests, achievement diaries and boss/minigame counts. " +
      "Quests and diaries come from the WikiSync RuneLite plugin; if the player hasn't synced, quests is null and you must ask them instead of assuming.",
    schema: z.object({ username }),
    run: async ({ username }) => (await getPlayer(username)) ?? { error: `No Hiscores or WikiSync data found for "${username}".` },
  }),
  defineTool({
    name: "find_money_makers",
    description:
      "List OSRS Wiki money making guides this player meets the requirements for, sorted by the wiki's estimated profit per hour. " +
      "Profit figures use cached wiki prices and assume efficient play. 'otherRequirements' is free text (items, diaries) that you must check yourself. " +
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
      if (!player) return { error: `No Hiscores or WikiSync data found for "${username}".` };
      return {
        questDataAvailable: player.quests !== null,
        ...(await findMoneyMakers(player, opts)),
      };
    },
  }),
  defineTool({
    name: "wiki_search",
    description: "Search the Old School RuneScape Wiki. Returns page titles and snippets.",
    schema: z.object({ query: z.string().min(1) }),
    run: async ({ query }) => searchWiki(query),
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
    run: async ({ title, section }) => readWikiPage(title, section),
  }),
  defineTool({
    name: "ge_price",
    description:
      "Live Grand Exchange price for an item from the OSRS Wiki real-time prices API: instant buy/sell price, items traded in the last hour, and the 4-hour buy limit. " +
      "Check volume before recommending a method that produces a lot of one item.",
    schema: z.object({ item: z.string().min(1) }),
    run: async ({ item }) => (await lookupPrice(item)) ?? { error: `No GE item matching "${item}".` },
  }),
];

export async function runTool(name: string, rawInput: unknown): Promise<{ ok: boolean; output: string }> {
  const t = tools.find((x) => x.name === name);
  if (!t) return { ok: false, output: `Unknown tool: ${name}` };
  const parsed = t.schema.safeParse(rawInput);
  if (!parsed.success) return { ok: false, output: `Invalid input: ${parsed.error.message}` };
  try {
    return { ok: true, output: JSON.stringify(await t.run(parsed.data)) };
  } catch (err) {
    return { ok: false, output: `Tool failed: ${err instanceof Error ? err.message : String(err)}` };
  }
}
