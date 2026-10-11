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
 *
 * The judge runs through Claude Code, so it needs the same login as the Claude Code provider.
 * Results are printed as a table and saved to data/wiki-eval/<timestamp>.json.
 */
import { deleteSession, query } from "@anthropic-ai/claude-agent-sdk";
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { config, type ProviderId } from "../config.js";
import { providers } from "../providers/index.js";
import type { Provider } from "../providers/types.js";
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
  /** Asked about the --username account. */
  account?: boolean;
  route: Route;
  /** What a correct answer must contain or do, checked by the judge. */
  facts: string[];
}

const LIVE = ["wiki_search", "wiki_page"];

const QUESTIONS: Question[] = [
  {
    id: "quests-unlock",
    ask: "Which quests would unlock the most for my account?",
    account: true,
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
    account: true,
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
    facts: ["Lists several correct examples, such as Abyssal demon (124), Gargoyle (111) or Dark beast (182)", "Doesn't list free-to-play monsters or monsters under level 100"],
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
    route: { require: [["wiki_read"]], avoid: LIVE, maxCalls: 3 },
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
    route: { require: [["wiki_read"]], avoid: LIVE, maxCalls: 2 },
    facts: ["Gives an order of specific quests taken from the optimal quest guide"],
  },
  {
    id: "agility",
    ask: "What's the fastest way to train Agility from 50 to 70?",
    route: { require: [["wiki_read"]], avoid: LIVE, maxCalls: 3 },
    facts: ["Recommends specific courses or methods for levels 50 to 70 (e.g. rooftop courses such as Seers' Village or Pollnivneach)"],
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
  context: number;
  seconds: number;
  toolCalls: Omit<ToolCall, "output">[];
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

async function judge(q: Question, reply: string, steps: ToolStep[], calls: ToolCall[], model: string): Promise<Verdict> {
  const tools = steps.map((s, i) => {
    const out = calls[i]?.output ?? "";
    const trimmed = out.length > JUDGE_OUTPUT_CHARS ? `${out.slice(0, JUDGE_OUTPUT_CHARS)}… (${out.length - JUDGE_OUTPUT_CHARS} more chars)` : out;
    return `- ${s.label}${s.detail ? ` (${s.detail})` : ""}\n  Result: ${trimmed}`;
  });
  const prompt = [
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
  const providerId = (arg("provider") ?? config.defaultProvider) as ProviderId;
  const provider = providers[providerId];
  if (!provider) throw new Error(`Unknown provider "${providerId}". Use one of: ${Object.keys(providers).join(", ")}`);
  const settings = await getSettings();
  const model = arg("model");
  // getSettings() hands back its cached object, so this changes the model for this run without saving it.
  if (model) Object.assign(settings, { claudeCodeModel: model, anthropicModel: model });
  const modelName = providerId === "claude-code" ? settings.claudeCodeModel : providerId === "anthropic-api" ? settings.anthropicModel : config.ollama.model;
  const judgeModel = arg("judge-model") ?? "claude-haiku-5-5";
  const username = arg("username") ?? process.env.EVAL_USERNAME;
  const repeat = Math.max(1, Number(arg("repeat") ?? 1));

  const only = arg("only")?.split(",");
  const questions = QUESTIONS.filter((q) => (!only || only.includes(q.id)) && (!q.account || username));
  const skipped = QUESTIONS.filter((q) => q.account && !username && (!only || only.includes(q.id)));
  if (skipped.length) console.log(`Skipping ${skipped.map((q) => q.id).join(", ")}: pass --username to include account questions.`);
  console.log(`Running ${questions.length} questions with ${providerId} (${modelName}), judged by ${judgeModel}…\n`);

  const results: Result[] = [];
  for (const q of questions) {
    for (let run = 1; run <= repeat; run++) {
      process.stdout.write(`${(repeat > 1 ? `${q.id} #${run}` : q.id).padEnd(22)} `);
      const result = await runOnce(q, provider, username, judgeModel);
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

/** Asks one question once and checks the route and the answer. */
async function runOnce(q: Question, provider: Provider, username: string | undefined, judgeModel: string): Promise<Result> {
  const started = Date.now();
  const steps: ToolStep[] = [];
  const calls: ToolCall[] = [];
  const stop = onToolCall((c) => calls.push(c));
  let reply: string | undefined;
  let error: string | undefined;
  try {
    const res = await provider.chat([{ role: "user", content: q.ask }], q.account ? username : undefined, (e) => e.type === "step" && steps.push(e.step));
    reply = res.reply;
    if (res.session) await provider.forgetSession?.(res.session);
  } catch (err) {
    error = err instanceof Error ? err.message : String(err);
  } finally {
    stop();
  }

  let verdict: Verdict | undefined;
  if (reply !== undefined) {
    try {
      verdict = await judge(q, reply, steps, calls, judgeModel);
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
    context: calls.reduce((n, c) => n + c.outputChars, 0),
    seconds: (Date.now() - started) / 1000,
    // The outputs were only for the judge; sizes are enough in the saved results.
    toolCalls: calls.map(({ output: _output, ...c }) => c),
    reply,
    error,
  };
  return result;
}

main().catch((err) => {
  console.error(err instanceof Error ? err.message : err);
  process.exit(1);
});
