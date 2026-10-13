import { randomUUID } from "node:crypto";
import { mkdir, readdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { z } from "zod";
import { config } from "./config.js";
import { getPlayer, type Player } from "./osrs/player.js";
import type { Source } from "./tools.js";
import { databaseAvailable, queryWikiDb } from "./wiki/query.js";

/** Goal plans the AI builds from chat: checklists whose account-checkable steps tick themselves. */

export const SKILLS = [
  "Attack", "Strength", "Defence", "Ranged", "Prayer", "Magic", "Runecraft", "Construction", "Hitpoints",
  "Agility", "Herblore", "Thieving", "Crafting", "Fletching", "Slayer", "Hunter", "Mining", "Smithing",
  "Fishing", "Cooking", "Firemaking", "Woodcutting", "Farming", "Sailing",
];

const TIERS = ["Easy", "Medium", "Hard", "Elite"];

export const Check = z.discriminatedUnion("type", [
  z.object({ type: z.literal("skill"), skill: z.string().min(1), level: z.number().int().min(1).max(99) }),
  z.object({ type: z.literal("quest"), quest: z.string().min(1) }),
  z.object({ type: z.literal("diary"), area: z.string().min(1), tier: z.string().min(1) }),
  z.object({ type: z.literal("combat"), level: z.number().int().min(3).max(126) }),
  z.object({ type: z.literal("quest_points"), points: z.number().int().min(1).max(500) }),
]);
export type Check = z.infer<typeof Check>;

const STEP_ID = /^[\w-]{1,40}$/;

export interface PlanStep {
  id: string;
  text: string;
  notes?: string;
  /** For skill steps: the suggested training method, shown next to the level bar. */
  method?: string;
  /** The heading the step is listed under when it has no check (checked steps group by kind), e.g. "Gear and supplies". */
  group?: string;
  sources?: Source[];
  check?: Check;
  /** Ticked by hand. */
  done: boolean;
  dependsOn?: string[];
}

export interface Plan {
  id: string;
  title: string;
  goal: string;
  /** The account whose progress the automatic checks read. */
  username?: string;
  /** The chat the plan was made in. */
  chatId?: string;
  createdAt: string;
  updatedAt: string;
  steps: PlanStep[];
  /** Auto-done step ids the player has already been shown, so newly auto-done ones can be pointed out. */
  seenAutoDone: string[];
}

/** What the account says about a step's check: met, not yet, or can't tell (no WikiSync data, player not found). */
export type CheckStatus = "met" | "unmet" | "unknown";

export interface StepView extends PlanStep {
  checkStatus?: CheckStatus;
  /** Why the check couldn't run. */
  checkNote?: string;
  /** The check passed on the account, so the step counts as done and can't be unticked by hand. */
  autoDone: boolean;
  /** Ids of steps this one depends on that aren't done yet. */
  blockedBy: string[];
  /** For skill, combat and quest point checks: the account's value now and the value the step needs. */
  current?: number;
  target?: number;
  /** For quest checks with WikiSync data. */
  questStatus?: QuestStatus;
}

export type QuestStatus = "completed" | "in_progress" | "not_started";

export interface AccountState {
  found: boolean;
  wikisync: boolean;
  error?: string;
  /** When the account's levels were last fetched (the server keeps them for a few minutes). */
  checkedAt?: string;
  /** When the player last synced WikiSync in game, if they use it. */
  syncedAt?: string;
}

export interface PlanView extends Omit<Plan, "steps"> {
  steps: StepView[];
  progress: { done: number; total: number };
  account: AccountState | null;
  /** Steps that ticked themselves since the player last looked at the plan. */
  newAutoDone: { id: string; text: string }[];
}

export type PlanSummary = Omit<PlanView, "steps" | "seenAutoDone" | "goal">;

const dir = path.join(config.dataDir, "plans");
const ID = /^[0-9a-f-]{36}$/;

function fileFor(id: string): string {
  // Ids come from URLs and the model, so only accept our own UUID format before touching the filesystem.
  if (!ID.test(id)) throw new Error("Invalid plan id");
  return path.join(dir, `${id}.json`);
}

/** Every saved plan as stored, most recently changed first. */
export async function listPlans(): Promise<Plan[]> {
  await mkdir(dir, { recursive: true });
  const files = (await readdir(dir)).filter((f) => f.endsWith(".json"));
  const plans = await Promise.all(
    files.map(async (f) => {
      try {
        return JSON.parse(await readFile(path.join(dir, f), "utf8")) as Plan;
      } catch {
        return null; // Skip a corrupt file rather than failing the whole list.
      }
    }),
  );
  return plans.filter((p): p is Plan => p !== null).sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
}

export async function getPlan(id: string): Promise<Plan | null> {
  try {
    return JSON.parse(await readFile(fileFor(id), "utf8")) as Plan;
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code === "ENOENT") return null;
    throw err;
  }
}

export async function savePlan(plan: Plan): Promise<void> {
  await mkdir(dir, { recursive: true });
  const file = fileFor(plan.id);
  // Write then rename so a crash mid-write can't leave a half-written plan.
  await writeFile(`${file}.tmp`, JSON.stringify(plan, null, 2));
  await rename(`${file}.tmp`, file);
}

export async function deletePlan(id: string): Promise<boolean> {
  try {
    await rm(fileFor(id));
    return true;
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code === "ENOENT") return false;
    throw err;
  }
}

/** A step as the model writes it: its own short id so other steps can depend on it. */
export const StepInput = z.object({
  id: z.string().regex(STEP_ID).optional().describe("Short id unique in the plan, e.g. 'ds2' or 'ranged-70', for dependsOn"),
  text: z.string().trim().min(1).max(200).describe("What to do, e.g. 'Complete Dragon Slayer II' or 'Reach 70 Ranged'"),
  notes: z.string().max(2000).optional().describe("How to do it: catches, a suggested training method"),
  method: z.string().trim().max(120).optional().describe("Skill steps: the training method in a few words, e.g. 'Canifis rooftops'"),
  group: z
    .string()
    .trim()
    .max(40)
    .optional()
    .describe("Steps without a check: a short phase heading to list them under, e.g. 'Gear and supplies' or 'The kill'"),
  sources: z.array(z.object({ title: z.string(), url: z.string().url() })).max(6).optional().describe("Wiki links from tool results"),
  check: Check.optional().describe("Set when the account can show the step is done; leave out for items, POH setup and the like"),
  dependsOn: z.array(z.string()).max(20).optional().describe("Ids of steps that must be done first"),
});
export type StepInput = z.infer<typeof StepInput>;

/** Escapes a value for a SQL string literal: wiki_query's runner only takes whole statements. */
const sqlText = (s: string) => `'${s.replace(/'/g, "''")}'`;

/** Wiki titles for quest names, so "DS2" or "dragon slayer 2" matches what WikiSync reports. */
async function questTitles(names: string[]): Promise<Map<string, string>> {
  const found = new Map<string, string>();
  if (!names.length || !databaseAvailable()) return found;
  const list = [...new Set(names.map((n) => n.toLowerCase()))].map(sqlText).join(", ");
  const result = await queryWikiDb(
    `SELECT lower(title), title FROM pages WHERE title IN (${list}) AND folder LIKE 'quests%' ` +
      `UNION ALL SELECT lower(a.alias), p.title FROM aliases a JOIN pages p ON p.title = a.title AND p.folder LIKE 'quests%' WHERE a.alias IN (${list})`,
  );
  if ("error" in result) return found;
  for (const [name, title] of result.rows as [string, string][]) if (!found.has(name)) found.set(name, title);
  return found;
}

/** Tidies checks so they match the account data: canonical skill, quest, diary area and tier names. */
async function normaliseChecks(steps: PlanStep[]): Promise<string[]> {
  const warnings: string[] = [];
  const quests = await questTitles(steps.flatMap((s) => (s.check?.type === "quest" ? [s.check.quest] : [])));
  for (const step of steps) {
    const c = step.check;
    if (!c) continue;
    if (c.type === "skill") {
      const skill = SKILLS.find((s) => s.toLowerCase() === c.skill.trim().toLowerCase().replace(/^runecrafting$/, "runecraft"));
      if (skill) c.skill = skill;
      else {
        warnings.push(`Step "${step.id}": "${c.skill}" isn't a skill, so its check was dropped.`);
        delete step.check;
      }
    } else if (c.type === "quest") {
      const title = quests.get(c.quest.trim().toLowerCase());
      if (title) c.quest = title;
      else if (databaseAvailable()) warnings.push(`Step "${step.id}": no quest called "${c.quest}" in the wiki database; it is checked as written.`);
    } else if (c.type === "diary") {
      c.area = c.area.replace(/\s*(achievement\s+)?diary$/i, "").trim();
      const tier = TIERS.find((t) => t.toLowerCase() === c.tier.trim().toLowerCase());
      if (tier) c.tier = tier;
      else {
        warnings.push(`Step "${step.id}": diary tier "${c.tier}" isn't one of ${TIERS.join(", ")}, so its check was dropped.`);
        delete step.check;
      }
    }
  }
  return warnings;
}

/** Turns the model's steps into stored ones: unique ids, known dependencies only. */
function buildSteps(inputs: StepInput[], existing: PlanStep[] = []): { steps: PlanStep[]; warnings: string[] } {
  const warnings: string[] = [];
  const taken = new Set(existing.map((s) => s.id));
  let n = existing.length;
  const steps = inputs.map((input): PlanStep => {
    let id = input.id;
    if (!id || taken.has(id)) {
      if (id) warnings.push(`Step id "${id}" was already used, so it was renamed.`);
      do id = `s${++n}`;
      while (taken.has(id));
    }
    taken.add(id);
    return {
      id,
      text: input.text,
      notes: input.notes || undefined,
      method: input.method || undefined,
      group: input.group || undefined,
      sources: input.sources,
      check: input.check,
      dependsOn: input.dependsOn,
      done: false,
    };
  });
  return { steps, warnings };
}

function pruneDependencies(steps: PlanStep[]): string[] {
  const ids = new Set(steps.map((s) => s.id));
  const warnings: string[] = [];
  for (const s of steps) {
    if (!s.dependsOn) continue;
    const unknown = s.dependsOn.filter((d) => !ids.has(d) || d === s.id);
    if (unknown.length) warnings.push(`Step "${s.id}": dropped dependsOn ${unknown.map((d) => `"${d}"`).join(", ")} (no such step).`);
    s.dependsOn = s.dependsOn.filter((d) => ids.has(d) && d !== s.id);
    if (!s.dependsOn.length) delete s.dependsOn;
  }
  return warnings;
}

export async function createPlan(input: { title: string; goal: string; steps: StepInput[]; username?: string; chatId?: string }) {
  const now = new Date().toISOString();
  const built = buildSteps(input.steps);
  const warnings = [...built.warnings, ...pruneDependencies(built.steps), ...(await normaliseChecks(built.steps))];
  const plan: Plan = {
    id: randomUUID(),
    title: input.title,
    goal: input.goal,
    username: input.username,
    chatId: input.chatId,
    createdAt: now,
    updatedAt: now,
    steps: built.steps,
    seenAutoDone: [],
  };
  // Steps the account already meets when the plan is made aren't news, so don't announce them later.
  plan.seenAutoDone = (await viewPlan(plan)).steps.filter((s) => s.autoDone).map((s) => s.id);
  await savePlan(plan);
  return { plan, warnings };
}

export const StepEdit = z.object({
  id: z.string(),
  text: z.string().trim().min(1).max(200).optional(),
  notes: z.string().max(2000).nullable().optional(),
  method: z.string().trim().max(120).nullable().optional(),
  group: z.string().trim().max(40).nullable().optional(),
  sources: StepInput.shape.sources,
  check: Check.nullable().optional().describe("null removes the check"),
  dependsOn: z.array(z.string()).max(20).optional(),
  done: z.boolean().optional(),
});

export const PlanEdit = z.object({
  title: z.string().trim().min(1).max(80).optional(),
  goal: z.string().trim().min(1).max(500).optional(),
  add: z.array(StepInput.extend({ after: z.string().optional().describe("Insert after this step id; default is the end") })).max(40).optional(),
  edit: z.array(StepEdit).max(40).optional(),
  remove: z.array(z.string()).max(40).optional(),
  order: z.array(z.string()).optional().describe("Every step id in the new order"),
});
export type PlanEdit = z.infer<typeof PlanEdit>;

export async function editPlan(plan: Plan, edit: PlanEdit): Promise<string[]> {
  const warnings: string[] = [];
  if (edit.title) plan.title = edit.title;
  if (edit.goal) plan.goal = edit.goal;

  if (edit.remove?.length) {
    const gone = new Set(edit.remove);
    for (const id of gone) if (!plan.steps.some((s) => s.id === id)) warnings.push(`No step "${id}" to remove.`);
    plan.steps = plan.steps.filter((s) => !gone.has(s.id));
  }

  const touched: PlanStep[] = [];
  for (const e of edit.edit ?? []) {
    const step = plan.steps.find((s) => s.id === e.id);
    if (!step) {
      warnings.push(`No step "${e.id}" to edit.`);
      continue;
    }
    if (e.text !== undefined) step.text = e.text;
    // null or an empty string clears an optional text field.
    if (e.notes === null || e.notes === "") delete step.notes;
    else if (e.notes !== undefined) step.notes = e.notes;
    if (e.method === null || e.method === "") delete step.method;
    else if (e.method !== undefined) step.method = e.method;
    if (e.group === null || e.group === "") delete step.group;
    else if (e.group !== undefined) step.group = e.group;
    if (e.sources !== undefined) step.sources = e.sources;
    if (e.check === null) delete step.check;
    else if (e.check !== undefined) step.check = e.check;
    if (e.dependsOn !== undefined) step.dependsOn = e.dependsOn;
    if (e.done !== undefined) step.done = e.done;
    touched.push(step);
  }

  for (const a of edit.add ?? []) {
    const built = buildSteps([a], plan.steps);
    warnings.push(...built.warnings);
    const at = a.after ? plan.steps.findIndex((s) => s.id === a.after) : -1;
    if (a.after && at < 0) warnings.push(`No step "${a.after}" to add after, so "${built.steps[0].id}" went at the end.`);
    plan.steps.splice(at < 0 ? plan.steps.length : at + 1, 0, built.steps[0]);
    touched.push(built.steps[0]);
  }

  if (edit.order) {
    const byId = new Map(plan.steps.map((s) => [s.id, s]));
    const ordered = edit.order.flatMap((id) => byId.get(id) ?? []);
    const rest = plan.steps.filter((s) => !edit.order!.includes(s.id));
    if (rest.length) warnings.push(`order left out ${rest.map((s) => `"${s.id}"`).join(", ")}; they were kept at the end.`);
    plan.steps = [...ordered, ...rest];
  }

  warnings.push(...pruneDependencies(plan.steps), ...(await normaliseChecks(touched)));
  // Like a new plan, a step the account already meets when it's added or rechecked isn't news.
  if (touched.some((s) => s.check)) {
    const ids = new Set(touched.map((s) => s.id));
    const met = (await viewPlan(plan)).steps.filter((s) => s.autoDone && ids.has(s.id)).map((s) => s.id);
    plan.seenAutoDone = [...new Set([...plan.seenAutoDone, ...met])];
  }
  plan.updatedAt = new Date().toISOString();
  return warnings;
}

/** Quest points from completed quests, worked out from the wiki's quest infoboxes (WikiSync doesn't report them). */
async function questPoints(player: Player): Promise<number | null> {
  if (!player.quests || !databaseAvailable()) return null;
  const result = await queryWikiDb(
    "SELECT coalesce(sum(qp), 0) FROM (SELECT max(f.num) AS qp FROM fields f JOIN player_quests q ON q.quest = f.title AND q.status = 'completed' " +
      "WHERE f.field = 'quest points reward' GROUP BY f.title)",
    player,
  );
  return "error" in result ? null : Number(result.rows[0]?.[0] ?? 0);
}

interface Account {
  player: Player | null;
  error?: string;
  qp?: Promise<number | null>;
  checkedAt?: string;
}

export interface Evaluation {
  status: CheckStatus;
  note?: string;
  current?: number;
  target?: number;
  questStatus?: QuestStatus;
}

const loose = (s: string) => s.toLowerCase().replace(/&/g, "and").replace(/[^a-z0-9]/g, "");

async function evaluate(check: Check, account: Account): Promise<Evaluation> {
  const { player } = account;
  if (!player) return { status: "unknown", note: account.error ?? "No account to check against" };
  switch (check.type) {
    case "skill": {
      const current = player.levels[check.skill] ?? 1;
      return { status: current >= check.level ? "met" : "unmet", current, target: check.level };
    }
    case "combat":
      return { status: player.combatLevel >= check.level ? "met" : "unmet", current: player.combatLevel, target: check.level };
    case "quest": {
      if (!player.quests) return { status: "unknown", note: "No quest data: tick by hand" };
      const name = check.quest.toLowerCase();
      const has = (list: string[]) => list.some((q) => q.toLowerCase() === name);
      if (has(player.quests.completed)) return { status: "met", questStatus: "completed" };
      return { status: "unmet", questStatus: has(player.quests.inProgress) ? "in_progress" : "not_started" };
    }
    case "diary": {
      if (!player.diaries) return { status: "unknown", note: "No WikiSync diary data: tick by hand" };
      const area = Object.keys(player.diaries).find((a) => loose(a) === loose(check.area));
      if (!area) return { status: "unknown", note: `WikiSync has no "${check.area}" diary` };
      return { status: player.diaries[area].some((t) => t.toLowerCase() === check.tier.toLowerCase()) ? "met" : "unmet" };
    }
    case "quest_points": {
      if (!player.quests) return { status: "unknown", note: "No quest data: tick by hand" };
      account.qp ??= questPoints(player);
      const qp = await account.qp;
      if (qp === null) return { status: "unknown", note: "Couldn't count quest points without the wiki database" };
      return { status: qp >= check.points ? "met" : "unmet", note: `${qp} quest points`, current: qp, target: check.points };
    }
  }
}

/** Runs one check against an account, as a plan step's is: the quest guide's group conditions reuse them. */
export function evaluateCheck(check: Check, player: Player | null): Promise<Evaluation> {
  return evaluate(check, { player });
}

/** A check in a few words: "60 Attack", "Waterfall Quest", "combat level 70", "100 quest points", "Varrock Hard diary". */
export function checkLabel(check: Check): string {
  switch (check.type) {
    case "skill": return `${check.level} ${check.skill}`;
    case "quest": return check.quest;
    case "combat": return `combat level ${check.level}`;
    case "quest_points": return `${check.points} quest points`;
    case "diary": return `${check.area} ${check.tier} diary`;
  }
}

/**
 * When each account was last fetched. getPlayer keeps results for 5 minutes, so a load inside that window
 * reuses the earlier time; this follows that cache closely enough to say "checked 3 min ago".
 */
const fetchedAt = new Map<string, number>();
const PLAYER_CACHE_MS = 5 * 60_000;

function checkedTime(username: string): string {
  const key = username.trim().toLowerCase();
  const now = Date.now();
  const at = fetchedAt.get(key);
  if (at === undefined || now - at >= PLAYER_CACHE_MS) fetchedAt.set(key, now);
  return new Date(fetchedAt.get(key)!).toISOString();
}

async function loadAccount(username: string | undefined): Promise<Account> {
  if (!username) return { player: null, error: "The plan doesn't track an account" };
  try {
    const player = await getPlayer(username);
    return player ? { player, checkedAt: checkedTime(username) } :{ player: null, error: `"${username}" isn't on the Hiscores or WikiSync` };
  } catch (err) {
    return { player: null, error: `Couldn't load ${username}: ${err instanceof Error ? err.message : String(err)}` };
  }
}

/** The plan with each check run against its tracked account. Worked out on every read so it follows the account. */
export async function viewPlan(plan: Plan, account?: Account): Promise<PlanView> {
  account ??= await loadAccount(plan.username);
  const evaluated = await Promise.all(plan.steps.map((s) => (s.check ? evaluate(s.check, account) : undefined)));
  const steps = plan.steps.map((s, i): StepView => ({
    ...s,
    checkStatus: evaluated[i]?.status,
    checkNote: evaluated[i]?.note,
    autoDone: evaluated[i]?.status === "met",
    blockedBy: [],
    current: evaluated[i]?.current,
    target: evaluated[i]?.target,
    questStatus: evaluated[i]?.questStatus,
  }));
  const done = new Set(steps.filter((s) => s.done || s.autoDone).map((s) => s.id));
  for (const s of steps) if (!done.has(s.id)) s.blockedBy = (s.dependsOn ?? []).filter((d) => !done.has(d));
  const seen = new Set(plan.seenAutoDone);
  return {
    ...plan,
    steps,
    progress: { done: done.size, total: steps.length },
    account: plan.username
      ? {
          found: !!account.player,
          wikisync: !!account.player?.quests,
          error: account.error,
          checkedAt: account.checkedAt,
          syncedAt: account.player?.sources.wikisyncUpdated,
        }
      : null,
    newAutoDone: steps.filter((s) => s.autoDone && !seen.has(s.id)).map((s) => ({ id: s.id, text: s.text })),
  };
}

export async function listPlanViews(): Promise<PlanView[]> {
  const plans = await listPlans();
  // One account load per username, however many plans track it.
  const accounts = new Map<string, Promise<Account>>();
  return Promise.all(
    plans.map((p) => {
      const key = p.username?.toLowerCase() ?? "";
      if (!accounts.has(key)) accounts.set(key, loadAccount(p.username));
      return accounts.get(key)!.then((a) => viewPlan(p, a));
    }),
  );
}

export function summarise({ steps: _s, seenAutoDone: _seen, goal: _g, ...rest }: PlanView): PlanSummary {
  return rest;
}

/** Records which auto-done steps the player has now seen; ones no longer auto-done drop out so they're news again later. */
export async function markSeen(plan: Plan, ids: string[]): Promise<void> {
  const known = new Set(plan.steps.map((s) => s.id));
  plan.seenAutoDone = [...new Set(ids.filter((id) => known.has(id)))];
  await savePlan(plan);
}

export function isStepId(id: string): boolean {
  return STEP_ID.test(id);
}
