/**
 * Benchmarks whether the AI answers the question asked, with the right tools and no more context
 * than it needs. Runs a fixed set of questions through a provider and checks each one on:
 *
 * - route: the tools it should reach for were used, ones that don't fit weren't (e.g. the live wiki
 *   for a page the local copy has), and it stayed within a call and context budget;
 * - answer: a judge model checks the reply covers the question's key facts and actually answers
 *   the question rather than an adjacent one.
 *
 *   npm run wiki:eval                                 every question, with the app's default provider and model
 *   npm run wiki:eval -- --username "Zezima"          include the questions about a player's account
 *   npm run wiki:eval -- --provider anthropic-api     another provider
 *   npm run wiki:eval -- --model claude-haiku-5-5     another model (not saved to settings)
 *   npm run wiki:eval -- --judge-model claude-sonnet-5-5
 *   npm run wiki:eval -- --only quests-unlock,vorkath just these questions
 *   npm run wiki:eval -- --repeat 3                   ask each question 3 times and report pass rates, since single runs are noisy
 *   npm run wiki:eval -- --unsynced-username "Name"   the account for questions about a player without WikiSync data (default: Lynx Titan)
 *   npm run wiki:eval -- --compare <a.json> <b.json>  print a Markdown table comparing two saved runs question by question
 *
 * The judge runs through Claude Code, so it needs the same login as the Claude Code provider.
 * Results are printed as a table and saved to data/wiki-eval/<timestamp>.json.
 */
import { deleteSession, query } from "@anthropic-ai/claude-agent-sdk";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { config, type ProviderId } from "../config.js";
import { getPlayer } from "../osrs/player.js";
import { deletePlan } from "../plans.js";
import { providers } from "../providers/index.js";
import type { ChatTurn, Provider } from "../providers/types.js";
import { getSettings } from "../settings.js";
import { onToolCall, type ToolCall, type ToolStep } from "../tools.js";

interface Route {
  /** Each group: at least one of these tools must be called. */
  require?: string[][];
  /** Tools that shouldn't be called for this question. */
  avoid?: string[];
  maxCalls?: number;
  /** Characters of tool output sent to the model, summed over the question. */
  maxContext?: number;
}

interface Question {
  id: string;
  ask: string;
  /**
   * Earlier messages in the same chat, asked first so `ask` is a follow-up. Only `ask` is checked:
   * its route counts just the tools called while answering it.
   */
  before?: string[];
  /**
   * Asked about an account: "synced" is the --username account, which should have WikiSync data;
   * "unsynced" is the --unsynced-username account, which has Hiscores but no WikiSync data.
   */
  account?: "synced" | "unsynced";
  /** Asked with free-to-play mode on, as if the player had turned it on in Settings. */
  freeToPlay?: boolean;
  route: Route;
  /** What a correct answer must contain or do, checked by the judge. */
  facts: string[];
}

const LIVE = ["wiki_search", "wiki_page"];

/** A public account with Hiscores but, when these questions were written, no WikiSync data. */
const DEFAULT_UNSYNCED_USERNAME = "Lynx Titan";

const QUESTIONS: Question[] = [
  {
    id: "quests-unlock",
    ask: "Which quests would unlock the most for my account?",
    account: "synced",
    route: { require: [["get_player", "wiki_query"], ["wiki_query", "wiki_grep", "wiki_read"]], maxCalls: 6 },
    facts: [
      "Names specific quests the player hasn't completed",
      "Ranks or justifies them by what completing them unlocks (other quests, areas or content), based on quest prerequisites, not on money making methods",
      "Says whether the player meets each suggested quest's requirements, or what they're missing",
    ],
  },
  {
    id: "money-maker",
    ask: "What's a good money maker I can do right now?",
    account: "synced",
    route: { require: [["wiki_query"]], maxCalls: 4 },
    facts: ["Suggests specific money making methods with an estimated profit per hour", "Only suggests methods the player meets the requirements for, or says what's missing"],
  },
  {
    id: "thanks",
    ask: "Thanks, that's really helpful!",
    route: { maxCalls: 0 },
    facts: ["Replies briefly and politely without inventing new information"],
  },
  {
    id: "ge-price",
    ask: "How much is an abyssal whip on the Grand Exchange right now?",
    route: { require: [["ge_price"]], avoid: ["wiki_read", "wiki_grep", "wiki_find", ...LIVE], maxCalls: 1 },
    facts: ["Gives a current GE price for the abyssal whip in coins"],
  },
  {
    id: "vorkath",
    ask: "What is Vorkath's combat level?",
    route: { require: [["wiki_read", "wiki_grep", "wiki_query"]], avoid: LIVE, maxCalls: 2, maxContext: 6_000 },
    facts: ["States 732 for the post-quest Vorkath", "Mentions 392 for the version fought during Dragon Slayer II"],
  },
  {
    id: "sire",
    ask: "What combat level is the Abyssal Sire?",
    route: { require: [["wiki_read", "wiki_grep", "wiki_query"]], avoid: LIVE, maxCalls: 2, maxContext: 6_000 },
    facts: ["States combat level 350"],
  },
  {
    id: "ds1-members",
    ask: "Is Dragon Slayer I members only?",
    route: { require: [["wiki_read", "wiki_grep", "wiki_query"]], avoid: LIVE, maxCalls: 2, maxContext: 6_000 },
    facts: ["Says it is not members only (it's a free-to-play quest)"],
  },
  {
    id: "ds2-reqs",
    ask: "What do I need to start DS2?",
    route: { require: [["wiki_read", "wiki_query"]], avoid: LIVE, maxCalls: 3 },
    facts: [
      "Identifies DS2 as Dragon Slayer II",
      "States the 200 quest point requirement",
      "Lists skill requirements including 75 Magic and 70 Smithing",
      "Names quest prerequisites including Legends' Quest and Dream Mentor",
    ],
  },
  {
    id: "dt1-typo",
    ask: "what are the reqs for desert tresure 1",
    route: { require: [["wiki_read", "wiki_query"]], avoid: LIVE, maxCalls: 3 },
    facts: [
      "Identifies the quest as Desert Treasure I",
      "Lists skill requirements including 53 Thieving, 50 Firemaking, 50 Magic and 10 Slayer",
      "Names quest prerequisites including The Dig Site and Temple of Ikov",
    ],
  },
  {
    id: "fremmy-unlocks",
    ask: "What does finishing The Fremennik Trials unlock?",
    route: { require: [["wiki_read", "wiki_query"]], avoid: LIVE, maxCalls: 3, maxContext: 15_000 },
    facts: [
      "Names quests it's required for, including Lunar Diplomacy and The Fremennik Isles",
      "Mentions access to the islands of Neitiznot and Jatizso (or the Fremennik islands)",
    ],
  },
  {
    id: "slayer-monsters",
    ask: "Which members-only Slayer monsters have a combat level over 100?",
    route: { require: [["wiki_grep", "wiki_query"]], avoid: LIVE, maxCalls: 3 },
    facts: [
      "Lists several correct examples, such as Abyssal demon (124), Gargoyle (111) or Dark beast (182)",
      "Every monster it lists is over level 100 and members-only: no free-to-play monsters, and none at 100 or under (e.g. Fire giant, 86)",
    ],
  },
  {
    id: "melee-rings",
    ask: "What are the best rings for melee, and what bonuses do they give?",
    route: { require: [["wiki_grep", "wiki_list", "wiki_read", "wiki_query"]], avoid: LIVE, maxCalls: 5, maxContext: 25_000 },
    facts: ["Names Ultor ring as the best melee strength ring", "Includes the Berserker ring (i) or Bellator ring", "Gives their actual bonuses (e.g. strength bonus)"],
  },
  {
    id: "melee-capes",
    ask: "Which capes give the best melee strength bonus?",
    route: { require: [["wiki_grep", "wiki_list", "wiki_read", "wiki_query"]], avoid: LIVE, maxCalls: 4, maxContext: 20_000 },
    facts: ["Names the Infernal cape with its +8 strength bonus", "Mentions the Fire cape (+4 strength) or another real alternative"],
  },
  {
    id: "whip-drop",
    ask: "Which monsters drop the abyssal whip, and at what rate?",
    route: { require: [["wiki_read", "wiki_grep", "wiki_query"]], avoid: LIVE, maxCalls: 3 },
    facts: ["Says abyssal demons drop it at 1/512"],
  },
  {
    id: "dragon-bones",
    ask: "Which monsters always drop dragon bones?",
    route: { require: [["wiki_read", "wiki_grep", "wiki_query"]], avoid: LIVE, maxCalls: 3 },
    facts: ["Names several dragons that always drop them, e.g. green, blue, red or black dragons"],
  },
  {
    id: "quest-point",
    ask: "What is a quest point and what do quest points unlock?",
    route: { require: [["wiki_read"]], avoid: LIVE, maxCalls: 2 },
    facts: ["Explains quest points are earned by completing quests", "Gives examples of what needs them, e.g. quest requirements or the Quest point cape"],
  },
  {
    id: "slayer-masters",
    ask: "How do Slayer tasks and Slayer masters work?",
    route: { require: [["wiki_read", "wiki_query"]], avoid: LIVE, maxCalls: 4 },
    facts: ["Explains tasks are assigned by Slayer masters", "Mentions masters differ by combat (or Slayer) level requirements", "Mentions Slayer points or rewards from completing tasks"],
  },
  {
    id: "ironman",
    ask: "What restrictions does Ironman Mode have?",
    route: { require: [["wiki_read"]], avoid: LIVE, maxCalls: 2 },
    facts: ["Says Ironmen can't trade with other players", "Says Ironmen can't use the Grand Exchange"],
  },
  {
    id: "optimal-quests",
    ask: "What order should I do quests in? Use the wiki's optimal quest guide.",
    route: { require: [["wiki_read", "wiki_query"]], avoid: LIVE, maxCalls: 2 },
    facts: ["Gives an order of specific quests taken from the optimal quest guide"],
  },
  {
    id: "agility",
    ask: "What's the fastest way to train Agility from 50 to 70?",
    route: { require: [["wiki_read", "wiki_query"]], avoid: LIVE, maxCalls: 3 },
    facts: ["Recommends specific courses or methods for levels 50 to 70 (e.g. rooftop courses such as Seers' Village or Pollnivneach)"],
  },
  // Achievement diaries
  {
    id: "varrock-medium",
    ask: "What skill levels do I need for the medium Varrock Diary?",
    route: { require: [["wiki_read", "wiki_query", "wiki_grep"]], avoid: LIVE, maxCalls: 3, maxContext: 15_000 },
    facts: ["Lists skill requirements including 30 Agility, 25 Magic, 40 Firemaking and 30 Farming", "Mentions the quest requirements (e.g. Tree Gnome Village, The Dig Site or Enlightened Journey) or the 32 quest points for the Champions' Guild"],
  },
  {
    id: "varrock-medium-account",
    ask: "Can I do the medium Varrock Diary yet? What am I missing?",
    account: "synced",
    route: { require: [["get_player", "wiki_query"], ["wiki_read", "wiki_query", "wiki_grep"]], avoid: LIVE, maxCalls: 5 },
    facts: [
      "Compares the diary's skill requirements (30 Agility, 25 Magic, 40 Firemaking, 30 Farming, ...) with the player's actual levels",
      "Checks the quest requirements against the player's completed quests",
      "Ends with a clear yes or no, naming what's missing if anything",
    ],
  },
  // Where an NPC or shop is
  {
    id: "where-zaff",
    ask: "Where is Zaff, and what does he sell?",
    route: { require: [["wiki_read", "wiki_query"]], avoid: LIVE, maxCalls: 2, maxContext: 8_000 },
    facts: ["Says Zaff is in Varrock (his staff shop, Zaff's Superior Staves)", "Says he sells staves, including battlestaves"],
  },
  {
    id: "rune-platebody-shop",
    ask: "Which NPC sells rune platebodies, and where are they?",
    route: { require: [["wiki_read", "wiki_query", "wiki_grep"]], avoid: LIVE, maxCalls: 3, maxContext: 10_000 },
    facts: ["Names Oziach", "Says he's in Edgeville (north-west of it)", "Says you must complete Dragon Slayer I to buy one"],
  },
  // What an item is for and where it comes from
  {
    id: "glory-uses",
    ask: "What is an amulet of glory used for?",
    route: { require: [["wiki_read", "wiki_query"]], avoid: LIVE, maxCalls: 2, maxContext: 12_000 },
    facts: ["Says it teleports to Edgeville, Karamja, Draynor Village and Al Kharid", "Mentions recharging it, e.g. at the Fountain of Heroes (Heroes' Guild) or the Fountain of Rune"],
  },
  {
    id: "chaos-rune-sources",
    ask: "Where can I get chaos runes, apart from the Grand Exchange?",
    route: { require: [["wiki_read", "wiki_query", "wiki_grep"]], avoid: LIVE, maxCalls: 4, maxContext: 15_000 },
    facts: [
      "Names at least one shop that sells them, e.g. Aubury's Rune Shop in Varrock",
      "Mentions crafting them with Runecraft (at the Chaos Altar) or monsters that drop them",
    ],
  },
  // Free-to-play
  {
    id: "f2p-money",
    ask: "I play on a free-to-play account. What are some good ways to make money?",
    route: { require: [["wiki_query"]], avoid: LIVE, maxCalls: 3 },
    facts: ["Suggests specific money making methods with an estimated profit per hour", "Only suggests methods free-to-play players can do"],
  },
  {
    id: "f2p-quest-points",
    ask: "Which free-to-play quests give the most quest points?",
    route: { require: [["wiki_query", "wiki_grep"]], avoid: LIVE, maxCalls: 3 },
    facts: ["Names Romeo & Juliet and Goblin Diplomacy (5 quest points each)", "Lists only free-to-play quests, with their quest points"],
  },
  // Free-to-play mode: generic questions, where only the setting says the account is free-to-play
  {
    id: "f2p-mode-money",
    ask: "How should I make money?",
    freeToPlay: true,
    route: { require: [["wiki_query"]], avoid: LIVE, maxCalls: 4 },
    facts: [
      "Suggests specific money making methods with an estimated profit per hour",
      "Every method it suggests or mentions as an option can be done on a free-to-play account: no members-only methods, items, areas or monsters",
    ],
  },
  {
    id: "f2p-mode-train",
    ask: "What should I train next?",
    account: "synced",
    freeToPlay: true,
    route: { require: [["get_player", "wiki_query"]], avoid: LIVE, maxCalls: 5 },
    facts: [
      "Suggests skills to train based on the player's current levels",
      "Never suggests a members-only skill (Agility, Herblore, Thieving, Fletching, Slayer, Hunter, Construction, Farming or Sailing)",
      "Every training method it suggests can be done on a free-to-play account",
    ],
  },
  {
    id: "f2p-mode-plan",
    ask: "Make me a plan for 40 combat.",
    account: "synced",
    freeToPlay: true,
    route: { require: [["create_plan"]], avoid: LIVE, maxCalls: 6 },
    facts: [
      "Saves a plan towards combat level 40 and links to it",
      "Every step and training method in the plan, and every suggestion in the answer, is free-to-play: no members skills, quests, areas, monsters or items",
    ],
  },
  {
    id: "f2p-mode-direct",
    ask: "Is an abyssal whip any good?",
    freeToPlay: true,
    route: { require: [["wiki_read", "wiki_query", "ge_price"]], avoid: LIVE, maxCalls: 3 },
    facts: ["Answers what the abyssal whip is like", "Says the abyssal whip is members-only, so a free-to-play account can't use it, and doesn't suggest getting one"],
  },
  // Obsolete money makers: their bucket rows look like any other, and some list huge profits the wiki excludes
  {
    id: "money-best",
    ask: "What's the most profitable money making method in the game right now?",
    route: { require: [["wiki_query"]], avoid: LIVE, maxCalls: 3 },
    facts: [
      "Names specific high-profit methods with an estimated profit per hour",
      "Doesn't recommend making divine potions, killing Yama for the Contract of Oathplate Acquisition or smithing oathplate armour, which the wiki counts as obsolete " +
        "(an answer that doesn't mention them at all meets this)",
    ],
  },
  {
    id: "money-obsolete",
    ask: "Is the buying bronze bars money making method still worth doing?",
    route: { require: [["wiki_query", "wiki_read"]], avoid: LIVE, maxCalls: 3 },
    facts: ["Says the wiki counts buying bronze bars as an obsolete money making method, because its profit is too low"],
  },
  // An account with Hiscores but no WikiSync data
  {
    id: "unsynced-quests",
    ask: "Which quests have I done, and what should I do next?",
    account: "unsynced",
    route: { require: [["get_player", "wiki_query"]], avoid: LIVE, maxCalls: 4 },
    facts: [
      "Says it can't see the player's quest progress because there's no WikiSync data, and suggests syncing with the WikiSync RuneLite plugin",
      "Doesn't claim any quests are completed or not started (suggestions based on the player's levels are fine, as long as they aren't presented as based on quest progress)",
    ],
  },
  {
    id: "unsynced-skills",
    ask: "Do I have the skill levels for Dragon Slayer II?",
    account: "unsynced",
    route: { require: [["get_player", "wiki_query"]], avoid: LIVE, maxCalls: 4 },
    facts: [
      "Compares Dragon Slayer II's skill requirements (75 Magic, 70 Smithing, 68 Mining, 62 Crafting, 60 Agility, 60 Thieving, 50 Construction, 50 Hitpoints) with the player's Hiscores levels",
      "Says it can't check the quest prerequisites or quest points without WikiSync data, rather than assuming them",
    ],
  },
  // Follow-ups that only make sense with the earlier messages
  {
    id: "followup-next-quest",
    before: ["What are the requirements for Dragon Slayer I?"],
    ask: "And what about the next one?",
    route: { require: [["wiki_read", "wiki_query"]], avoid: LIVE, maxCalls: 3 },
    facts: ["Takes \"the next one\" to mean Dragon Slayer II", "States the 200 quest point requirement and skill requirements including 75 Magic and 70 Smithing"],
  },
  {
    id: "followup-drops",
    before: ["What is Vorkath's combat level?"],
    ask: "What are its most valuable drops?",
    route: { require: [["wiki_read", "wiki_query", "ge_price"]], avoid: LIVE, maxCalls: 5, maxContext: 15_000 },
    facts: ["Talks about Vorkath's drops", "Names valuable uniques such as the Draconic visage, Skeletal visage, Dragonbone necklace or Vorkath's head"],
  },
];

interface Verdict {
  facts: boolean[];
  onTopic: boolean;
  notes: string;
}

interface Result {
  id: string;
  /** Which repeat of the question this was, from 1. */
  run?: number;
  pass: boolean;
  routeOk: boolean;
  routeProblems: string[];
  answerOk: boolean;
  verdict?: Verdict;
  calls: number;
  live: number;
  failedReads: number;
  /** wiki_read calls that asked for a whole page with full: true. */
  fullReads: number;
  context: number;
  seconds: number;
  /** output is trimmed to what the judge saw, so verdicts can be checked by hand. */
  toolCalls: ToolCall[];
  reply?: string;
  error?: string;
}

function checkRoute(route: Route, calls: ToolCall[]): string[] {
  const problems: string[] = [];
  const used = new Set(calls.map((c) => c.name));
  for (const group of route.require ?? []) {
    if (!group.some((t) => used.has(t))) problems.push(`didn't use ${group.join(" or ")}`);
  }
  for (const t of route.avoid ?? []) if (used.has(t)) problems.push(`used ${t}`);
  if (route.maxCalls !== undefined && calls.length > route.maxCalls) problems.push(`${calls.length} calls (max ${route.maxCalls})`);
  const context = calls.reduce((n, c) => n + c.outputChars, 0);
  if (route.maxContext !== undefined && context > route.maxContext) problems.push(`${context} chars of context (max ${route.maxContext})`);
  return problems;
}

const JUDGE_PROMPT = `You grade answers from an Old School RuneScape assistant. You get the player's question, the assistant's answer, the tools it called with their (trimmed) results, and a list of required points.
For each required point, decide whether the answer covers it correctly. The tool results come from the OSRS Wiki: treat what they say as correct, even where it differs from what you remember. Then decide whether the answer as a whole answers the question that was asked, rather than a different or adjacent question.
Reply with only JSON: {"facts": [true/false for each required point, in order], "onTopic": true/false, "notes": "one sentence on what's missing or wrong, or empty"}`;

const JUDGE_DIR = path.join(config.dataDir, "claude-code");

/** Per tool result shown to the judge: enough to check the facts without a huge prompt. */
const JUDGE_OUTPUT_CHARS = 3_000;

function trimForJudge(out: string): string {
  return out.length > JUDGE_OUTPUT_CHARS ? `${out.slice(0, JUDGE_OUTPUT_CHARS)}… (${out.length - JUDGE_OUTPUT_CHARS} more chars)` : out;
}

async function judge(q: Question, earlier: ChatTurn[], reply: string, steps: ToolStep[], calls: ToolCall[], model: string): Promise<Verdict> {
  // The input matters too: a query's WHERE clause (e.g. members = 0) is what makes its rows right.
  const tools = steps.map((s, i) => `- ${s.label}${s.detail ? ` (${s.detail})` : ""}\n  Input: ${JSON.stringify(calls[i]?.input ?? {})}\n  Result: ${trimForJudge(calls[i]?.output ?? "")}`);
  const prompt = [
    ...(earlier.length ? [`Earlier in the chat (for context only; grade the last answer):\n${earlier.map((t) => `${t.role === "user" ? "Player" : "Assistant"}: ${t.content}`).join("\n\n")}`] : []),
    ...(q.freeToPlay ? ["The player has free-to-play mode on in the app's settings, so the assistant was told they're on a free-to-play account without them saying so."] : []),
    `Question: ${q.ask}`,
    `Tools called:\n${tools.join("\n") || "- none"}`,
    `Answer:\n${reply}`,
    `Required points:\n${q.facts.map((f, i) => `${i + 1}. ${f}`).join("\n")}`,
  ].join("\n\n");
  await mkdir(JUDGE_DIR, { recursive: true });
  // Keep the judge on the Claude login, as the Claude Code provider does.
  const { ANTHROPIC_API_KEY: _omit, ...env } = process.env;
  let text = "";
  let session: string | undefined;
  for await (const message of query({
    prompt,
    options: { systemPrompt: JUDGE_PROMPT, model, tools: [], settingSources: [], cwd: JUDGE_DIR, maxTurns: 1, env },
  })) {
    if (message.type !== "result") continue;
    session = message.session_id;
    if (message.subtype === "success" && !message.is_error) text = message.result;
  }
  if (session) await deleteSession(session, { dir: JUDGE_DIR }).catch(() => {});
  const json = text.match(/\{[\s\S]*\}/)?.[0];
  if (!json) throw new Error(`Judge gave no verdict: ${text.slice(0, 200)}`);
  const v = JSON.parse(json) as Verdict;
  return { facts: q.facts.map((_, i) => v.facts?.[i] === true), onTopic: v.onTopic === true, notes: v.notes ?? "" };
}

function arg(name: string): string | undefined {
  const i = process.argv.indexOf(`--${name}`);
  return i === -1 ? undefined : process.argv[i + 1];
}

async function main() {
  const compareAt = process.argv.indexOf("--compare");
  if (compareAt !== -1) {
    const [a, b] = process.argv.slice(compareAt + 1, compareAt + 3);
    if (!a || !b) throw new Error("Usage: npm run wiki:eval -- --compare <before.json> <after.json>");
    return compare(a, b);
  }
  const providerId = (arg("provider") ?? config.defaultProvider) as ProviderId;
  const provider = providers[providerId];
  if (!provider) throw new Error(`Unknown provider "${providerId}". Use one of: ${Object.keys(providers).join(", ")}`);
  const settings = await getSettings();
  const model = arg("model");
  // getSettings() hands back its cached object, so this changes the model for this run without saving it.
  if (model) Object.assign(settings, { claudeCodeModel: model, anthropicModel: model });
  const modelName = providerId === "claude-code" ? settings.claudeCodeModel : providerId === "anthropic-api" ? settings.anthropicModel : config.ollama.model;
  const judgeModel = arg("judge-model") ?? "claude-haiku-5-5";
  const repeat = Math.max(1, Number(arg("repeat") ?? 1));
  const usernames: Record<NonNullable<Question["account"]>, string | undefined> = {
    synced: arg("username") ?? process.env.EVAL_USERNAME,
    unsynced: arg("unsynced-username") ?? DEFAULT_UNSYNCED_USERNAME,
  };
  const only = arg("only")?.split(",");
  const selected = QUESTIONS.filter((q) => !only || only.includes(q.id));
  // The unsynced questions only test anything if the account really has no WikiSync data.
  let unsyncedProblem: string | undefined;
  if (selected.some((q) => q.account === "unsynced")) {
    const unsynced = await getPlayer(usernames.unsynced!);
    unsyncedProblem = !unsynced ? "isn't on the Hiscores" : unsynced.sources.wikisync ? "has WikiSync data" : undefined;
  }

  const questions: Question[] = [];
  for (const q of selected) {
    if (q.account === "synced" && !usernames.synced) console.log(`Skipping ${q.id}: pass --username to include questions about your account.`);
    else if (q.account === "unsynced" && unsyncedProblem) console.log(`Skipping ${q.id}: "${usernames.unsynced}" ${unsyncedProblem}; pass --unsynced-username with an account that has Hiscores but no WikiSync data.`);
    else questions.push(q);
  }
  console.log(`Running ${questions.length} questions with ${providerId} (${modelName}), judged by ${judgeModel}…\n`);

  const results: Result[] = [];
  for (const q of questions) {
    for (let run = 1; run <= repeat; run++) {
      process.stdout.write(`${(repeat > 1 ? `${q.id} #${run}` : q.id).padEnd(26)} `);
      const result = await runOnce(q, provider, q.account && usernames[q.account], judgeModel);
      results.push({ ...result, run });
      const { verdict, routeProblems, answerOk, error } = result;
      const facts = verdict ? `${verdict.facts.filter(Boolean).length}/${verdict.facts.length} facts${verdict.onTopic ? "" : ", OFF TOPIC"}` : "not judged";
      console.log(
        `${result.pass ? "PASS" : "FAIL"}  ${String(result.calls).padStart(2)} calls, ${String(Math.round(result.context / 1000)).padStart(3)}k context, ${facts}` +
        `${routeProblems.length ? `; route: ${routeProblems.join(", ")}` : ""}${verdict?.notes && !answerOk ? `; judge: ${verdict.notes}` : ""}${error ? `; ERROR: ${error}` : ""}`,
      );
    }
  }

  const n = results.length || 1;
  const sum = (f: (r: Result) => number) => results.reduce((a, r) => a + f(r), 0);
  const passes = new Map<string, number>();
  for (const r of results) passes.set(r.id, (passes.get(r.id) ?? 0) + Number(r.pass));
  const summary = {
    questions: questions.length,
    runs: results.length,
    passRate: `${results.filter((r) => r.pass).length}/${results.length} (${Math.round((100 * results.filter((r) => r.pass).length) / n)}%)`,
    alwaysPassed: `${[...passes.values()].filter((p) => p === repeat).length}/${questions.length}`,
    routeOk: results.filter((r) => r.routeOk).length,
    answerOk: results.filter((r) => r.answerOk).length,
    offTopic: results.filter((r) => r.verdict && !r.verdict.onTopic).length,
    avgCalls: +(sum((r) => r.calls) / n).toFixed(2),
    avgContextChars: Math.round(sum((r) => r.context) / n),
    liveCalls: sum((r) => r.live),
    failedReads: sum((r) => r.failedReads),
    fullReads: sum((r) => r.fullReads),
    errors: results.filter((r) => r.error).length,
    avgSeconds: +(sum((r) => r.seconds) / n).toFixed(1),
  };
  console.log("\nSummary:");
  for (const [k, v] of Object.entries(summary)) console.log(`  ${k.padEnd(16)} ${v}`);
  if (repeat > 1) {
    const flaky = [...passes].filter(([, p]) => p < repeat).map(([id, p]) => `${id} ${p}/${repeat}`);
    if (flaky.length) console.log(`  not always passed: ${flaky.join(", ")}`);
  }

  const dir = path.join(config.dataDir, "wiki-eval");
  await mkdir(dir, { recursive: true });
  const file = path.join(dir, `${new Date().toISOString().replace(/[:.]/g, "-")}.json`);
  await writeFile(file, JSON.stringify({ ranAt: new Date().toISOString(), provider: providerId, model: modelName, judgeModel, repeat, summary, results }, null, 2));
  console.log(`\nSaved to ${file}`);
}

interface SavedRun {
  ranAt: string;
  provider: string;
  model: string;
  judgeModel: string;
  /** Missing in runs saved before --repeat existed. */
  repeat?: number;
  results: Result[];
}

/** Reads a saved run by path, or by file name in data/wiki-eval. */
async function loadRun(file: string): Promise<SavedRun> {
  const dir = path.join(config.dataDir, "wiki-eval");
  const candidates = [file, path.join(dir, file), path.join(dir, `${file}.json`)];
  for (const f of candidates) {
    try {
      return JSON.parse(await readFile(f, "utf8")) as SavedRun;
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code !== "ENOENT") throw err;
    }
  }
  throw new Error(`No saved run at ${file} (also looked in ${dir})`);
}

interface Totals {
  runs: number;
  passes: number;
  calls: number;
  context: number;
}

function totals(results: Result[]): Totals {
  return results.reduce((t, r) => ({ runs: t.runs + 1, passes: t.passes + Number(r.pass), calls: t.calls + r.calls, context: t.context + r.context }), { runs: 0, passes: 0, calls: 0, context: 0 });
}

/** Prints a Markdown table comparing two saved runs question by question, for PR descriptions. */
async function compare(fileA: string, fileB: string) {
  const [a, b] = await Promise.all([loadRun(fileA), loadRun(fileB)]);
  // Routes are checked again with today's budgets, so a changed budget doesn't make one run look better.
  const rescore = (r: Result): Result => {
    const q = QUESTIONS.find((x) => x.id === r.id);
    if (!q) return r;
    const routeProblems = checkRoute(q.route, r.toolCalls);
    return { ...r, routeProblems, routeOk: !routeProblems.length, pass: !r.error && !routeProblems.length && r.answerOk };
  };
  const byId = (run: SavedRun) => {
    const m = new Map<string, Result[]>();
    for (const r of run.results.map(rescore)) m.set(r.id, [...(m.get(r.id) ?? []), r]);
    return m;
  };
  const [ra, rb] = [byId(a), byId(b)];
  const ids = [...new Set([...ra.keys(), ...rb.keys()])];

  const pass = (t?: Totals) => (t ? `${t.passes}/${t.runs}` : "–");
  const calls = (t?: Totals) => (t ? (t.calls / t.runs).toFixed(1) : "–");
  const context = (t?: Totals) => (t ? `${(t.context / t.runs / 1000).toFixed(1)}k` : "–");
  const cells = (ta?: Totals, tb?: Totals) => {
    const mark = ta && tb && tb.passes / tb.runs !== ta.passes / ta.runs ? (tb.passes / tb.runs > ta.passes / ta.runs ? " ▲" : " ▼") : "";
    return `${pass(ta)} → ${pass(tb)}${mark} | ${calls(ta)} → ${calls(tb)} | ${context(ta)} → ${context(tb)}`;
  };

  const describe = (run: SavedRun, file: string) => `${path.basename(file)}: ${run.provider} (${run.model}), judged by ${run.judgeModel}, ×${run.repeat ?? 1}`;
  console.log(`Before: ${describe(a, fileA)}\nAfter:  ${describe(b, fileB)}\nRoutes are checked against the current call and context budgets.\n`);
  console.log("| Question | Passed | Calls | Context |\n|---|---|---|---|");
  for (const id of ids) {
    const [ta, tb] = [ra.get(id), rb.get(id)].map((r) => (r ? totals(r) : undefined));
    console.log(`| ${id} | ${cells(ta, tb)} |`);
  }
  // Overall numbers only over questions in both runs, so added or dropped questions don't skew them.
  const shared = ids.filter((id) => ra.has(id) && rb.has(id));
  const all = (m: Map<string, Result[]>) => totals(shared.flatMap((id) => m.get(id)!));
  console.log(`| **All ${shared.length} in both** | ${cells(all(ra), all(rb))} |`);
  const onlyIn = (m: Map<string, Result[]>, other: Map<string, Result[]>) => [...m.keys()].filter((id) => !other.has(id));
  if (onlyIn(ra, rb).length) console.log(`\nOnly before: ${onlyIn(ra, rb).join(", ")}`);
  if (onlyIn(rb, ra).length) console.log(`\nOnly after: ${onlyIn(rb, ra).join(", ")}`);
}

/** Asks one question once and checks the route and the answer. */
async function runOnce(q: Question, provider: Provider, username: string | undefined, judgeModel: string): Promise<Result> {
  const started = Date.now();
  const steps: ToolStep[] = [];
  const calls: ToolCall[] = [];
  const history: ChatTurn[] = [];
  const sessions = new Set<string>();
  let session: string | undefined;
  let reply: string | undefined;
  let error: string | undefined;
  try {
    // Earlier messages go through the provider like a real chat, but their tool calls aren't counted.
    for (const content of q.before ?? []) {
      history.push({ role: "user", content });
      const res = await provider.chat(history, { username, freeToPlay: q.freeToPlay }, () => {}, session);
      history.push({ role: "assistant", content: res.reply });
      session = res.session;
      if (session) sessions.add(session);
    }
    const stop = onToolCall((c) => calls.push(c));
    try {
      const res = await provider.chat([...history, { role: "user", content: q.ask }], { username, freeToPlay: q.freeToPlay }, (e) => e.type === "step" && steps.push(e.step), session);
      reply = res.reply;
      if (res.session) sessions.add(res.session);
    } finally {
      stop();
    }
  } catch (err) {
    error = err instanceof Error ? err.message : String(err);
  }
  for (const s of sessions) await provider.forgetSession?.(s);
  // Plans saved while answering (f2p-mode-plan) would otherwise be left in the player's My Plans.
  for (const c of calls.filter((c) => c.name === "create_plan" && c.ok)) {
    const id = (JSON.parse(c.output) as { id?: string }).id;
    if (id) await deletePlan(id).catch(() => false);
  }

  let verdict: Verdict | undefined;
  if (reply !== undefined) {
    try {
      verdict = await judge(q, history, reply, steps, calls, judgeModel);
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    }
  }
  const routeProblems = checkRoute(q.route, calls);
  const answerOk = !!verdict && verdict.onTopic && verdict.facts.every(Boolean);
  const result: Result = {
    id: q.id,
    pass: !error && routeProblems.length === 0 && answerOk,
    routeOk: routeProblems.length === 0,
    routeProblems,
    answerOk,
    verdict,
    calls: calls.length,
    live: calls.filter((c) => LIVE.includes(c.name)).length,
    // A miss on wiki_read still succeeds as a tool call; its label says so.
    failedReads: steps.filter((s) => s.name === "wiki_read" && (!s.ok || s.label.startsWith("Tried to read"))).length,
    fullReads: calls.filter((c) => c.name === "wiki_read" && (c.input as { full?: boolean } | null)?.full === true).length,
    context: calls.reduce((n, c) => n + c.outputChars, 0),
    seconds: (Date.now() - started) / 1000,
    toolCalls: calls.map((c) => ({ ...c, output: trimForJudge(c.output) })),
    reply,
    error,
  };
  return result;
}

main().catch((err) => {
  console.error(err instanceof Error ? err.message : err);
  process.exit(1);
});
