import { randomUUID } from "node:crypto";
import { EventEmitter } from "node:events";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { mkdir, readFile, rename, writeFile } from "node:fs/promises";
import { DatabaseSync } from "node:sqlite";
import path from "node:path";
import { createChat, getChat, saveChat } from "./chats.js";
import { config } from "./config.js";
import { pricesByName } from "./osrs/prices.js";
import { getPlayer, type Player } from "./osrs/player.js";
import { checkLabel, evaluateCheck, getPlan, SKILLS, listPlans, savePlan, type Check, type Plan, type PlanStep } from "./plans.js";
import { dbPath, type PlacePoint } from "./wiki/db.js";
import { findPage, readWiki } from "./wiki/local.js";
import { PLACES_FILE, QUEST_FILES, QUESTS_DIR, WIKI_DIR } from "./wiki/mirror.js";
import type { QuestDetails, QuestStage, QuestStep, QuestSteps } from "./wiki/questGuide.js";

/**
 * Quest guides from the mirror's steps.json, with each step's pages sorted into NPCs, items and places
 * and its location looked up in places.json; and the player's quest tracking: the quests they're doing,
 * in optional groups that open once the account meets their conditions, and the steps they've ticked
 * off, saved per player under data/quest-tracking.
 */

export interface StepLocation extends PlacePoint {
  /** The page the coordinates are for: the NPC to talk to, or the place to go. */
  title: string;
}

export interface StepView extends QuestStep {
  done: boolean;
  /** Linked NPCs and monsters. */
  npcs: string[];
  items: string[];
  /** Where to go: the first linked NPC with coordinates, else the first linked place. */
  location?: StepLocation;
}

export interface StageView extends Omit<QuestStage, "steps"> {
  steps: StepView[];
}

export interface GuideView {
  quest: string;
  /** The quick guide's title and url, for citing. */
  guide: string;
  url: string;
  /** The quest page's url, when the mirror has it. */
  questUrl?: string;
  /** The quest page's Details section (requirements, items needed), as markdown. */
  details?: string;
  /** Where to start and what to bring, from the quest page's {{Quest details}}. */
  questDetails?: QuestDetails;
  /** The steps come from the quest page's walkthrough: the quest has no quick guide. */
  fromWalkthrough?: boolean;
  stages: StageView[];
  total: number;
}

// --- Guides -------------------------------------------------------------------------------------

let placesCache: { mtime: number; places: Record<string, PlacePoint> } | undefined;

function places(): Record<string, PlacePoint> {
  const file = path.join(WIKI_DIR, PLACES_FILE);
  if (!existsSync(file)) return {};
  const mtime = statSync(file).mtimeMs;
  if (placesCache?.mtime !== mtime) placesCache = { mtime, places: JSON.parse(readFileSync(file, "utf8")) as Record<string, PlacePoint> };
  return placesCache.places;
}


const key = (s: string) => s.toLowerCase();

/** Each title's page in the mirror (following redirects) and its folder. */
function pagesFor(titles: string[]): Map<string, { title: string; folder: string }> {
  const out = new Map<string, { title: string; folder: string }>();
  if (!titles.length || !existsSync(dbPath())) return out;
  const db = new DatabaseSync(dbPath(), { readOnly: true });
  try {
    const marks = titles.map(() => "?").join(",");
    const rows = db.prepare(
      `SELECT a.alias AS name, p.title, p.folder FROM aliases a JOIN pages p ON p.title = a.title WHERE a.alias IN (${marks})
       UNION ALL SELECT title AS name, title, folder FROM pages WHERE title IN (${marks})`,
    ).all(...titles, ...titles) as { name: string; title: string; folder: string }[];
    // Real titles win over aliases.
    for (const r of rows.sort((a, b) => Number(a.name === a.title) - Number(b.name === b.title))) out.set(key(r.name), { title: r.title, folder: r.folder });
  } finally {
    db.close();
  }
  return out;
}

const isNpc = (folder: string) => /^(npcs|monsters|bosses)(\/|$)/.test(folder);
const isItem = (folder: string) => /^items(\/|$)/.test(folder);

/**
 * The quest a name, alias or guide title is about, and the file its steps are in: the quick guide's, or
 * failing that the quest page's own walkthrough. Null if the mirror has neither.
 */
async function locateGuide(quest: string): Promise<{ title: string; dir: string; stepsFile: string; questUrl?: string } | null> {
  const name = quest.trim().replace(/\/Quick guide$/i, "");
  const entry = (await findPage(`${name}/Quick guide`)) ?? (await findPage(name));
  if (!entry) return null;
  const dir = path.posix.dirname(entry.path);
  const stepsFile = [QUEST_FILES.steps, QUEST_FILES.walkthrough].find((f) => existsSync(path.join(WIKI_DIR, dir, f)));
  if (!stepsFile) return null;
  const title = entry.title.replace(/\/Quick guide$/, "");
  const page = await findPage(title);
  return { title, dir, stepsFile, questUrl: page && page.title === title ? page.url : undefined };
}

/** What the quest page says to bring and where to start; undefined for a copy synced before details.json was written. */
async function readDetails(dir: string): Promise<QuestDetails | undefined> {
  try {
    return JSON.parse(await readFile(path.join(WIKI_DIR, dir, QUEST_FILES.details), "utf8")) as QuestDetails;
  } catch {
    return undefined;
  }
}

/** A quest's quick guide as stages and steps, ticked as `done` says; null if the mirror has no quick guide for it. */
export async function questGuide(quest: string, done: Set<string> = new Set()): Promise<GuideView | null> {
  const found = await locateGuide(quest);
  if (!found) return null;
  const steps = JSON.parse(await readFile(path.join(WIKI_DIR, found.dir, found.stepsFile), "utf8")) as QuestSteps;
  const questDetails = await readDetails(found.dir);
  const allLinks = [...new Set(steps.stages.flatMap((s) => s.steps.flatMap((st) => st.links)))];
  const pages = pagesFor(allLinks);
  const coords = places();
  const located = (title: string): StepLocation | undefined => {
    const page = pages.get(key(title))?.title ?? title;
    const p = coords[page];
    return p ? { title: page, ...p } : undefined;
  };

  const stages = steps.stages.map((stage) => ({
    ...stage,
    steps: stage.steps.map((step): StepView => {
      const folders = step.links.map((l) => ({ link: l, folder: pages.get(key(l))?.folder ?? "" }));
      const npcs = folders.filter((f) => isNpc(f.folder)).map((f) => f.link);
      const items = folders.filter((f) => isItem(f.folder)).map((f) => f.link);
      // An NPC to talk to says more than the town they're in; anything else with coordinates comes after.
      const location = [...npcs, ...step.links.filter((l) => !npcs.includes(l) && !items.includes(l))].map(located).find(Boolean);
      return { ...step, done: done.has(step.id), npcs, items, ...(location ? { location } : {}) };
    }),
  }));

  let details: string | undefined;
  if (found.questUrl) {
    const read = await readWiki(found.title, { section: "Details" });
    if (read.found && "parts" in read) details = read.parts[0]?.content.replace(/^#+ Details\s*/, "");
  }
  return {
    quest: found.title, guide: steps.guide, url: steps.url, ...(found.questUrl ? { questUrl: found.questUrl } : {}),
    ...(found.stepsFile === QUEST_FILES.walkthrough ? { fromWalkthrough: true } : {}),
    ...(details ? { details } : {}), ...(questDetails ? { questDetails } : {}), stages, total: stages.reduce((n, s) => n + s.steps.length, 0),
  };
}

/** The file holding one of a quest's images, or null if the quest or image isn't there. */
export async function questImage(quest: string, file: string): Promise<string | null> {
  const found = await locateGuide(quest);
  if (!found || file.includes("/") || file.includes("\\") || file.startsWith(".")) return null;
  const full = path.join(WIKI_DIR, found.dir, QUEST_FILES.images, file);
  return existsSync(full) ? full : null;
}

// --- Tracking -----------------------------------------------------------------------------------

export interface TrackedQuest {
  /** The quest's wiki title. */
  quest: string;
  /** The group it's in, by id; quests in the flat list have none. */
  group?: string;
  /** The plan that added it, and that plan's step for the quest. */
  plan?: { id: string; step: string };
  addedAt: string;
}

export interface QuestGroup {
  id: string;
  name: string;
  /** The group this is a sub-group of. One level of nesting only. */
  parent?: string;
  /** What the account must have before the group opens ("after 60 Attack"), as plan steps check it. */
  conditions?: Check[];
  /** The plan the group was made from. */
  plan?: string;
}

export interface QuestTracking {
  username: string;
  /** Tracked quests, in the order they're shown. */
  tracked: TrackedQuest[];
  /** Groups in order; a sub-group shows inside its parent. */
  groups: QuestGroup[];
  /** Steps ticked by hand, per quest; kept when a quest stops being tracked. */
  quests: Record<string, { done: string[]; startedAt: string; updatedAt: string }>;
  /** The chat docked beside each quest's guide ("quest:<title>") or group ("group:<id>"), by chat id. */
  chats?: Record<string, string>;
}

/** What's on disk: files from before several quests could be tracked have one `active` quest instead of `tracked`. */
type StoredTracking = Partial<QuestTracking> & { username: string; active?: string | null };

const trackingDir = path.join(config.dataDir, "quest-tracking");
/** One file per account, named loosely so "Some Player" and "some_player" share it. */
const trackingFile = (username: string) => path.join(trackingDir, `${username.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "_"}.json`);

/** Brings an older file up to date: its active quest becomes the first tracked quest. */
export function migrateTracking(raw: StoredTracking): QuestTracking {
  const quests = raw.quests ?? {};
  const tracked = Array.isArray(raw.tracked)
    ? raw.tracked
    : raw.active ? [{ quest: raw.active, addedAt: quests[raw.active]?.startedAt ?? new Date().toISOString() }] : [];
  return { username: raw.username, tracked, groups: raw.groups ?? [], quests, ...(raw.chats ? { chats: raw.chats } : {}) };
}

export async function getTracking(username: string): Promise<QuestTracking> {
  try {
    return migrateTracking(JSON.parse(await readFile(trackingFile(username), "utf8")) as StoredTracking);
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code !== "ENOENT") throw err;
    return { username, tracked: [], groups: [], quests: {} };
  }
}

async function saveTracking(t: QuestTracking): Promise<void> {
  await mkdir(trackingDir, { recursive: true });
  const file = trackingFile(t.username);
  // Write then rename, so a crash mid-write can't leave half a file.
  await writeFile(`${file}.tmp`, JSON.stringify(t, null, 2));
  await rename(`${file}.tmp`, file);
}

/** Drops groups with nothing left in them, and references to groups that are gone. */
function prune(t: QuestTracking) {
  const ids = new Set(t.groups.map((g) => g.id));
  for (const q of t.tracked) if (q.group && !ids.has(q.group)) delete q.group;
  const used = new Set(t.tracked.flatMap((q) => (q.group ? [q.group] : [])));
  for (const g of t.groups) if (g.parent && used.has(g.id)) used.add(g.parent);
  t.groups = t.groups.filter((g) => used.has(g.id));
  for (const g of t.groups) if (g.parent && !t.groups.some((p) => p.id === g.parent)) delete g.parent;
}

const queues = new Map<string, Promise<unknown>>();
const changes = new EventEmitter().setMaxListeners(0);

/** Calls listener after each saved change to the player's tracking, from the guide or the AI. Returns a function that stops listening. */
export function onTrackingChange(username: string, listener: () => void): () => void {
  const file = trackingFile(username);
  const heard = (changed: string) => changed === file && listener();
  changes.on("change", heard);
  return () => changes.off("change", heard);
}

/** Reads, changes and saves a player's tracking, one change at a time per player, so the guide and the AI can't overwrite each other. */
async function update<T>(username: string, change: (t: QuestTracking) => T | Promise<T>): Promise<T> {
  const file = trackingFile(username);
  const run = (queues.get(file) ?? Promise.resolve()).then(async () => {
    const t = await getTracking(username);
    const result = await change(t);
    prune(t);
    await saveTracking(t);
    changes.emit("change", file);
    return result;
  });
  queues.set(file, run.catch(() => undefined));
  return run;
}

export class QuestError extends Error {}

const now = () => new Date().toISOString();
const GROUP_ID = /^[\w-]{1,40}$/;

/** The quest's title, if the mirror has a quick guide for it. */
async function guideTitle(quest: string): Promise<string> {
  const found = await locateGuide(quest);
  if (!found) throw new QuestError(`There's no quick guide for "${quest}" in the local wiki copy.`);
  return found.title;
}

function findGroup(t: QuestTracking, group: string): QuestGroup {
  const g = t.groups.find((x) => x.id === group) ?? t.groups.find((x) => key(x.name) === key(group));
  if (!g) throw new QuestError(`There's no quest group "${group}"${t.groups.length ? `; the groups are ${t.groups.map((x) => `"${x.name}"`).join(", ")}` : ""}.`);
  return g;
}

export interface TrackOptions {
  /** The group to put it in (id or name); null takes it out of its group. */
  group?: string | null;
  /** Put it just ahead of this tracked quest, in the same group unless group says otherwise: for a missing prerequisite. */
  before?: string;
  plan?: { id: string; step: string };
}

/** Starts tracking a quest, or moves a tracked one into or out of a group. Returns the quest's title. */
export async function trackQuest(username: string, quest: string, opts: TrackOptions = {}): Promise<string> {
  const title = await guideTitle(quest);
  const before = opts.before && (await locateGuide(opts.before))?.title;
  return update(username, (t) => {
    const group = opts.group ? findGroup(t, opts.group).id : opts.group;
    let entry = t.tracked.find((q) => q.quest === title);
    if (!entry) {
      entry = { quest: title, addedAt: now() };
      const at = before ? t.tracked.findIndex((q) => q.quest === before) : -1;
      if (at >= 0 && t.tracked[at].group && group === undefined) entry.group = t.tracked[at].group;
      t.tracked.splice(at < 0 ? t.tracked.length : at, 0, entry);
      t.quests[title] ??= { done: [], startedAt: now(), updatedAt: now() };
    }
    if (group) entry.group = group;
    else if (group === null) delete entry.group;
    if (opts.plan) entry.plan = opts.plan;
    return title;
  });
}

/** Stops tracking a quest; its ticks are kept. Returns its title, or null if it wasn't tracked. */
export async function untrackQuest(username: string, quest: string): Promise<string | null> {
  const title = (await locateGuide(quest))?.title ?? quest;
  return update(username, (t) => {
    const was = t.tracked.length;
    t.tracked = t.tracked.filter((q) => key(q.quest) !== key(title));
    return t.tracked.length < was ? title : null;
  });
}

/** Swaps a tracked quest with its neighbour in the same group (or the flat list). */
export async function moveQuest(username: string, quest: string, by: -1 | 1): Promise<void> {
  await update(username, (t) => {
    const at = t.tracked.findIndex((q) => key(q.quest) === key(quest));
    if (at < 0) throw new QuestError(`"${quest}" isn't tracked.`);
    const group = t.tracked[at].group;
    const peers = t.tracked.map((q, i) => ({ q, i })).filter(({ q }) => q.group === group).map(({ i }) => i);
    const to = peers[peers.indexOf(at) + by];
    if (to !== undefined) [t.tracked[at], t.tracked[to]] = [t.tracked[to], t.tracked[at]];
  });
}

export interface GroupInput {
  name: string;
  /** A top-level group (id or name) to make this a sub-group of. */
  parent?: string;
  conditions?: Check[];
  plan?: string;
}

/** Makes a group and puts the given quests in it (tracking them if they aren't yet). */
export async function createGroup(username: string, input: GroupInput, quests: string[] = []): Promise<QuestGroup> {
  const titles = await Promise.all(quests.map(guideTitle));
  return update(username, (t) => {
    const parent = input.parent ? findGroup(t, input.parent) : undefined;
    if (parent?.parent) throw new QuestError(`"${parent.name}" is already a sub-group; groups only go one level deep.`);
    const group: QuestGroup = {
      id: randomUUID().slice(0, 8),
      name: input.name.trim().slice(0, 80) || "Group",
      ...(parent ? { parent: parent.id } : {}),
      ...(input.conditions?.length ? { conditions: input.conditions } : {}),
      ...(input.plan ? { plan: input.plan } : {}),
    };
    // Sub-groups go after their parent's other sub-groups; top-level groups at the end.
    const last = parent ? t.groups.reduce((at, g, i) => (g.id === parent.id || g.parent === parent.id ? i : at), -1) : -1;
    t.groups.splice(last < 0 ? t.groups.length : last + 1, 0, group);
    for (const title of titles) {
      const entry = t.tracked.find((q) => q.quest === title);
      if (entry) entry.group = group.id;
      else t.tracked.push({ quest: title, group: group.id, addedAt: now() });
      t.quests[title] ??= { done: [], startedAt: now(), updatedAt: now() };
    }
    return group;
  });
}

/** Renames a group or changes its conditions (null clears them). */
export async function updateGroup(username: string, id: string, change: { name?: string; conditions?: Check[] | null }): Promise<QuestGroup> {
  return update(username, (t) => {
    const g = findGroup(t, id);
    if (change.name?.trim()) g.name = change.name.trim().slice(0, 80);
    if (change.conditions === null || change.conditions?.length === 0) delete g.conditions;
    else if (change.conditions) g.conditions = change.conditions;
    return { ...g };
  });
}

/**
 * Removes a group and its sub-groups. Their quests stop being tracked with untrack, otherwise they
 * move up: out of a sub-group into its parent, out of a top-level group into the flat list.
 */
export async function removeGroup(username: string, id: string, untrack = false): Promise<void> {
  await update(username, (t) => {
    const g = findGroup(t, id);
    const gone = new Set([g.id, ...t.groups.filter((s) => s.parent === g.id).map((s) => s.id)]);
    if (untrack) t.tracked = t.tracked.filter((q) => !q.group || !gone.has(q.group));
    for (const q of t.tracked) {
      if (!q.group || !gone.has(q.group)) continue;
      if (g.parent) q.group = g.parent;
      else delete q.group;
    }
    t.groups = t.groups.filter((x) => !gone.has(x.id));
  });
}

/** Swaps a group with its neighbour among its siblings. */
export async function moveGroup(username: string, id: string, by: -1 | 1): Promise<void> {
  await update(username, (t) => {
    const g = findGroup(t, id);
    const peers = t.groups.map((x, i) => ({ x, i })).filter(({ x }) => x.parent === g.parent).map(({ i }) => i);
    const at = t.groups.indexOf(g);
    const to = peers[peers.indexOf(at) + by];
    if (to !== undefined) [t.groups[at], t.groups[to]] = [t.groups[to], t.groups[at]];
  });
}

export const isGroupId = (id: string) => GROUP_ID.test(id);

/**
 * Ticks steps off (or back on) in a quest, by id; unknown ids are refused. Ticking a step off in a quest
 * that isn't tracked starts tracking it. Returns the quest's title.
 */
export async function tickSteps(username: string, quest: string, steps: string[], done: boolean): Promise<string> {
  const guide = await questGuide(quest);
  if (!guide) throw new QuestError(`There's no quick guide for "${quest}" in the local wiki copy.`);
  const ids = new Set(guide.stages.flatMap((s) => s.steps.map((st) => st.id)));
  const unknown = steps.filter((s) => !ids.has(s));
  if (unknown.length) throw new QuestError(`${guide.quest}'s guide has no step ${unknown.join(", ")}; its steps are 1 to ${guide.total}.`);
  const finished = await update(username, (t) => {
    const at = now();
    const q = (t.quests[guide.quest] ??= { done: [], startedAt: at, updatedAt: at });
    const before = q.done.length === ids.size;
    const set = new Set(q.done);
    for (const s of steps) {
      if (done) set.add(s);
      else set.delete(s);
    }
    // Kept in guide order, so the file reads naturally.
    q.done = [...ids].filter((id) => set.has(id));
    q.updatedAt = at;
    if (done && !t.tracked.some((x) => x.quest === guide.quest)) t.tracked.push({ quest: guide.quest, addedAt: at });
    const after = q.done.length === ids.size;
    return before === after ? null : after;
  });
  // Ticking the last step finishes the quest, so its plan steps are done too; unticking one takes that back.
  if (finished !== null) await syncPlanSteps(username, guide.quest, finished);
  return guide.quest;
}

// --- Plans --------------------------------------------------------------------------------------

/** Ticks (or unticks) the quest's step in each of the player's plans. */
async function syncPlanSteps(username: string, quest: string, done: boolean): Promise<void> {
  for (const plan of await listPlans()) {
    if (!plan.username || loose(plan.username) !== loose(username)) continue;
    const steps = plan.steps.filter((s) => s.check?.type === "quest" && key(s.check.quest) === key(quest) && s.done !== done);
    if (!steps.length) continue;
    for (const s of steps) s.done = done;
    plan.updatedAt = now();
    await savePlan(plan);
  }
}

/** Each plan step's done, to compare after a change. */
export const doneSteps = (plan: Plan) => new Map(plan.steps.map((s) => [s.id, s.done]));

/**
 * Follows plan steps ticked or unticked by hand into the guide: a quest step ticked in a plan ticks every
 * step of the quest's guide, and unticking it unticks the guide's last step, so the quest isn't finished.
 * `before` is each step's done before the change (from doneSteps); the plan must be saved already.
 */
export async function planStepsChanged(plan: Plan, before: Map<string, boolean>): Promise<void> {
  if (!plan.username) return;
  for (const step of plan.steps.filter((s) => before.has(s.id) && before.get(s.id) !== s.done)) {
    if (step.check?.type !== "quest") continue;
    const guide = await questGuide(step.check.quest);
    if (!guide) continue;
    const ids = guide.stages.flatMap((s) => s.steps.map((st) => st.id));
    const done = new Set((await getTracking(plan.username)).quests[guide.quest]?.done ?? []);
    if (step.done && ids.some((id) => !done.has(id))) await tickSteps(plan.username, guide.quest, ids, true);
    else if (!step.done && ids.length && ids.every((id) => done.has(id))) await tickSteps(plan.username, guide.quest, [ids[ids.length - 1]], false);
  }
}

export interface PlanGroupResult {
  group: QuestGroup;
  /** Quests now tracked in it, by sub-group name (the group's own name when it has no sub-groups). */
  stages: { name: string; conditions: string[]; quests: string[] }[];
  /** Quest steps left out, and why. */
  skipped: { quest: string; reason: string }[];
}

/**
 * Tracks a plan's quests as one group named after the plan, with a sub-group per stage: quests behind a
 * level (or other non-quest check) the account doesn't meet yet go in a later sub-group that waits for it.
 * What a quest waits for comes from its dependsOn (followed through other steps); in a plan without any,
 * from the checked steps listed before it. Quests the account has completed, and ones without a quick
 * guide, are left out. Making the group again replaces the plan's earlier group.
 */
export async function groupFromPlan(username: string, plan: Plan, player?: Player | null): Promise<PlanGroupResult> {
  const account = player !== undefined ? player : await lookUp(username);
  const byId = new Map(plan.steps.map((s) => [s.id, s]));
  const isQuest = (s: PlanStep) => s.check?.type === "quest";
  const gate = (s: PlanStep) => !!s.check && !isQuest(s);
  const useDeps = plan.steps.some((s) => isQuest(s) && s.dependsOn?.length);

  // The non-quest checks the account doesn't meet yet, by step id.
  const unmetIds = new Set<string>();
  for (const s of plan.steps.filter(gate)) if (s.check && (await evaluateCheck(s.check, account)).status !== "met") unmetIds.add(s.id);

  const gatesOf = (step: PlanStep, index: number): string[] => {
    if (!useDeps) return plan.steps.slice(0, index).filter((s) => unmetIds.has(s.id)).map((s) => s.id);
    const seen = new Set<string>();
    const walk = (id: string) => {
      if (seen.has(id)) return;
      seen.add(id);
      for (const d of byId.get(id)?.dependsOn ?? []) walk(d);
    };
    for (const d of step.dependsOn ?? []) walk(d);
    return [...seen].filter((id) => unmetIds.has(id));
  };

  const skipped: PlanGroupResult["skipped"] = [];
  // A first stage that waits for nothing, for quests that need nothing; dropped if none do.
  const all: { gates: string[]; quests: { title: string; step: string }[] }[] = [{ gates: [], quests: [] }];
  /** Each gate step's id, with the stage that waits for it. */
  const covered = new Map<string, number>();
  for (const [index, step] of plan.steps.entries()) {
    if (step.check?.type !== "quest") continue;
    const quest = step.check.quest;
    if (questStatus(account, quest) === "completed") {
      skipped.push({ quest, reason: "completed on the account" });
      continue;
    }
    const found = await locateGuide(quest);
    if (!found) {
      skipped.push({ quest, reason: "no quick guide in the local wiki copy" });
      continue;
    }
    const gates = gatesOf(step, index);
    const fresh = gates.filter((id) => !covered.has(id));
    if (fresh.length) all.push({ gates: fresh, quests: [] });
    for (const id of fresh) covered.set(id, all.length - 1);
    // In the earliest stage that has everything it waits for: a quest needing nothing goes first.
    const at = fresh.length ? all.length - 1 : Math.max(0, ...gates.map((id) => covered.get(id) ?? 0));
    all[at].quests.push({ title: found.title, step: step.id });
  }
  const stages = all.filter((s) => s.quests.length);
  if (!stages.length) throw new QuestError(`"${plan.title}" has no quests to track${skipped.length ? `: ${skipped.map((s) => `${s.quest} (${s.reason})`).join(", ")}` : ""}.`);

  const conditionsOf = (gates: string[]) => gates.flatMap((id) => byId.get(id)?.check ?? []);
  const stageName = (gates: string[], i: number) => (gates.length ? `After ${conditionsOf(gates).map(checkLabel).join(", ")}` : i === 0 ? "First" : `Stage ${i + 1}`);
  const result = await update(username, (t) => {
    // A group made from this plan before is replaced; its quests are tracked again below.
    const old = new Set(t.groups.filter((g) => g.plan === plan.id).flatMap((g) => [g.id, ...t.groups.filter((s) => s.parent === g.id).map((s) => s.id)]));
    t.groups = t.groups.filter((g) => !old.has(g.id));
    const single = stages.length === 1;
    const group: QuestGroup = {
      id: randomUUID().slice(0, 8), name: plan.title, plan: plan.id,
      ...(single && stages[0].gates.length ? { conditions: conditionsOf(stages[0].gates) } : {}),
    };
    t.groups.push(group);
    const at = now();
    for (const [i, stage] of stages.entries()) {
      let home = group.id;
      if (!single) {
        const sub: QuestGroup = { id: randomUUID().slice(0, 8), name: stageName(stage.gates, i), parent: group.id, plan: plan.id, ...(stage.gates.length ? { conditions: conditionsOf(stage.gates) } : {}) };
        t.groups.push(sub);
        home = sub.id;
      }
      for (const q of stage.quests) {
        const entry = t.tracked.find((x) => x.quest === q.title);
        const linked = { group: home, plan: { id: plan.id, step: q.step } };
        if (entry) Object.assign(entry, linked);
        else t.tracked.push({ quest: q.title, addedAt: at, ...linked });
        t.quests[q.title] ??= { done: [], startedAt: at, updatedAt: at };
      }
    }
    return group;
  });
  return {
    group: result,
    stages: stages.map((s, i) => ({ name: stages.length === 1 ? plan.title : stageName(s.gates, i), conditions: conditionsOf(s.gates).map(checkLabel), quests: s.quests.map((q) => q.title) })),
    skipped,
  };
}

/** Titles of the quests (and miniquests) the wiki copy has a guide for: a quick guide, or a walkthrough on the quest's own page. */
export function guideTitles(): string[] {
  if (!existsSync(dbPath())) return [];
  const mtime = statSync(dbPath()).mtimeMs;
  if (guideTitlesCache?.mtime === mtime) return guideTitlesCache.titles;
  const db = new DatabaseSync(dbPath(), { readOnly: true });
  let titles: string[];
  try {
    const rows = db.prepare("SELECT title FROM pages WHERE title LIKE '%/Quick guide' ORDER BY title").all() as { title: string }[];
    titles = rows.map((r) => r.title.replace(/\/Quick guide$/, ""));
  } finally {
    db.close();
  }
  const have = new Set(titles.map(key));
  const questsDir = path.join(WIKI_DIR, QUESTS_DIR);
  for (const dir of existsSync(questsDir) ? readdirSync(questsDir) : []) {
    const file = path.join(questsDir, dir, QUEST_FILES.walkthrough);
    if (!existsSync(file)) continue;
    const quest = (JSON.parse(readFileSync(file, "utf8")) as QuestSteps).quest;
    if (!have.has(key(quest))) titles.push(quest);
  }
  guideTitlesCache = { mtime, titles: titles.sort((a, b) => a.localeCompare(b)) };
  return guideTitlesCache.titles;
}

let guideTitlesCache: { mtime: number; titles: string[] } | undefined;

// --- Progress -----------------------------------------------------------------------------------

export type QuestStatus = "completed" | "in progress" | "not started";

const loose = (s: string) => s.toLowerCase().replace(/[^a-z0-9]+/g, " ").trim();

/** What the account's quest data says about a quest; null without quest data. */
export function questStatus(player: Player | null, quest: string): QuestStatus | null {
  if (!player?.quests) return null;
  const q = loose(quest);
  const has = (list: string[]) => list.some((x) => loose(x) === q);
  if (has(player.quests.completed)) return "completed";
  if (has(player.quests.inProgress)) return "in progress";
  if (has(player.quests.notStarted)) return "not started";
  return null;
}

export type GroupState = "open" | "waiting" | "done";

export interface GroupView extends QuestGroup {
  /** waiting: a condition isn't met yet (or its parent's isn't). done: every quest in it is finished. */
  state: GroupState;
  /** The conditions not met yet, in words, with the current value: "60 Attack (52)". */
  waitingFor: string[];
}

export interface TrackedQuestView extends TrackedQuest {
  done: number;
  total: number;
  /** The first step not ticked off; null once every step is. */
  current: { id: string; text: string; location?: StepLocation } | null;
  /** From the account's live quest data (Quest State Exporter or WikiSync), null without it. */
  status: QuestStatus | null;
  /** Every step ticked, or the account shows it completed. */
  finished: boolean;
  /** The title of the plan that added it, while that plan exists. */
  planTitle?: string;
}

export interface TrackingOverview {
  username: string;
  quests: TrackedQuestView[];
  groups: GroupView[];
  /** Quests the account shows started that aren't tracked (ones with a quick guide), by their wiki titles. */
  inGame: string[];
  /** Where the account's quest data came from; null without any. */
  questData: Player["sources"]["quests"];
}

interface Loaded {
  overview: TrackingOverview;
  guides: Map<string, GuideView>;
}

/** Each condition the account doesn't meet, in words. Ones that can't be checked (no quest data) don't hold a group back. */
async function unmet(conditions: Check[], player: Player | null): Promise<string[]> {
  const results = await Promise.all(conditions.map(async (c) => ({ c, e: await evaluateCheck(c, player) })));
  return results.filter((r) => r.e.status === "unmet").map((r) => (r.e.current !== undefined ? `${checkLabel(r.c)} (${r.e.current})` : checkLabel(r.c)));
}

async function load(username: string, player: Player | null): Promise<Loaded> {
  const t = await getTracking(username);
  const guides = new Map<string, GuideView>();
  const planTitles = new Map<string, string>();
  for (const id of new Set(t.tracked.flatMap((q) => (q.plan ? [q.plan.id] : [])))) {
    const plan = await getPlan(id).catch(() => null);
    if (plan) planTitles.set(id, plan.title);
  }
  const quests = (await Promise.all(t.tracked.map(async (q): Promise<TrackedQuestView | null> => {
    const guide = await questGuide(q.quest, new Set(t.quests[q.quest]?.done ?? []));
    if (!guide) return null; // The guide went from the wiki copy; the quest stays in the file in case it comes back.
    guides.set(guide.quest, guide);
    const steps = guide.stages.flatMap((s) => s.steps);
    const step = steps.find((s) => !s.done);
    const done = steps.length - steps.filter((s) => !s.done).length;
    const status = questStatus(player, guide.quest);
    return {
      ...q, done, total: guide.total, status,
      current: step ? { id: step.id, text: step.text, ...(step.location ? { location: step.location } : {}) } : null,
      finished: status === "completed" || (guide.total > 0 && done === guide.total),
      ...(q.plan && planTitles.has(q.plan.id) ? { planTitle: planTitles.get(q.plan.id) } : {}),
    };
  }))).filter((q): q is TrackedQuestView => q !== null);

  const groups: GroupView[] = await Promise.all(t.groups.map(async (g) => {
    const waitingFor = await unmet(g.conditions ?? [], player);
    return { ...g, state: waitingFor.length ? "waiting" : "open", waitingFor } as GroupView;
  }));
  for (const g of groups) {
    const parent = groups.find((p) => p.id === g.parent);
    // A sub-group waits while its parent does.
    if (parent?.state === "waiting" && g.state === "open") g.state = "waiting";
    const members = quests.filter((q) => q.group === g.id || groups.some((s) => s.parent === g.id && s.id === q.group));
    if (members.length && members.every((q) => q.finished)) g.state = "done";
  }

  const tracked = new Set(quests.map((q) => key(q.quest)));
  const started = (player?.quests?.inProgress ?? []).filter((q) => !tracked.has(key(q)));
  const inGame = (await Promise.all(started.map(async (q) => (await locateGuide(q))?.title))).filter((q): q is string => !!q && !tracked.has(key(q)));
  return {
    overview: { username: t.username, quests, groups, inGame: [...new Set(inGame)], questData: player?.sources.quests ?? null },
    guides,
  };
}

const lookUp = (username: string) => getPlayer(username).catch(() => null);

/** A quest's guide ticked as far as the player has got, and whether they track it. */
export async function playerGuide(username: string, quest: string): Promise<(GuideView & { tracked: boolean }) | null> {
  const [t, plain] = await Promise.all([getTracking(username), questGuide(quest)]);
  if (!plain) return null;
  const done = new Set(t.quests[plain.quest]?.done ?? []);
  return {
    ...plain,
    stages: plain.stages.map((s) => ({ ...s, steps: s.steps.map((st) => ({ ...st, done: done.has(st.id) })) })),
    tracked: t.tracked.some((q) => q.quest === plain.quest),
  };
}

/** The player's tracked quests with their current steps, their groups and whether each is open, and quests started in game but not tracked. */
export async function trackingOverview(username: string, opts: { player?: Player | null } = {}): Promise<TrackingOverview> {
  return (await load(username, opts.player !== undefined ? opts.player : await lookUp(username))).overview;
}

/** The group a quest's in, as "Group > Sub-group". */
function groupPath(groups: GroupView[], id: string | undefined): string | undefined {
  const g = groups.find((x) => x.id === id);
  if (!g) return undefined;
  const parent = groups.find((x) => x.id === g.parent);
  return parent ? `${parent.name} > ${g.name}` : g.name;
}

type CurrentStep = StepView & { stage: { path: string; itemsRequired: string[]; recommended: string[]; notes: string[] } };

export interface QuestProgressEntry {
  quest: string;
  /** The group it's in, as "Group > Sub-group". */
  group?: string;
  /** Its group isn't open yet: the conditions still to meet, with the current value in brackets ("60 Attack (52)"). */
  waitingFor?: string[];
  guideUrl: string;
  questUrl?: string;
  status: QuestStatus | null;
  done: number;
  total: number;
  /** The first step not ticked off: in full for the quests worked on now, just its id and text for the rest. */
  current: CurrentStep | { id: string; text: string } | null;
  /** The steps after it, for the quests worked on now. */
  upcoming?: { id: string; text: string }[];
}

export interface QuestProgress {
  username: string;
  statusSource: Player["sources"]["quests"];
  /** Unfinished tracked quests in order: ones that can be done now first, then ones whose group is waiting. */
  quests: QuestProgressEntry[];
  /** Tracked quests that are finished. */
  finished: string[];
}

/** How many quests quest_progress describes in full; the rest get their current step's text. */
const IN_FULL = 4;

/** Every tracked quest with its current step (in full for the first few that can be done now), and which groups are waiting on what. */
export async function questProgress(username: string, opts: { player?: Player | null; upcoming?: number; quest?: string } = {}): Promise<QuestProgress> {
  const player = opts.player !== undefined ? opts.player : await lookUp(username);
  const { overview, guides } = await load(username, player);
  const focus = opts.quest ? (await locateGuide(opts.quest))?.title ?? opts.quest : undefined;
  const waiting = (q: TrackedQuestView) => overview.groups.find((g) => g.id === q.group)?.state === "waiting";
  const unfinished = overview.quests.filter((q) => !q.finished && (!focus || key(q.quest) === key(focus)));
  const ordered = [...unfinished.filter((q) => !waiting(q)), ...unfinished.filter(waiting)];
  let full = 0;
  return {
    username: overview.username,
    statusSource: overview.questData,
    quests: ordered.map((q): QuestProgressEntry => {
      const guide = guides.get(q.quest)!;
      const group = overview.groups.find((g) => g.id === q.group);
      const base = {
        quest: q.quest, ...(group ? { group: groupPath(overview.groups, group.id) } : {}),
        ...(group?.state === "waiting" ? { waitingFor: group.waitingFor.length ? group.waitingFor : overview.groups.find((p) => p.id === group.parent)?.waitingFor ?? [] } : {}),
        guideUrl: guide.url, ...(guide.questUrl ? { questUrl: guide.questUrl } : {}), status: q.status, done: q.done, total: q.total,
      };
      const steps = guide.stages.flatMap((stage) => stage.steps.map((step) => ({ step, stage })));
      const at = steps.findIndex((s) => !s.step.done);
      if (at === -1) return { ...base, current: null };
      if (waiting(q) || full++ >= IN_FULL) return { ...base, current: { id: steps[at].step.id, text: steps[at].step.text } };
      const { step, stage } = steps[at];
      return {
        ...base,
        current: { ...step, stage: { path: stage.path, itemsRequired: stage.itemsRequired, recommended: stage.recommended, notes: stage.notes } },
        upcoming: steps.slice(at + 1, at + 1 + (opts.upcoming ?? 2)).map((s) => ({ id: s.step.id, text: s.step.text })),
      };
    }),
    finished: overview.quests.filter((q) => q.finished).map((q) => q.quest),
  };
}

// --- Chat beside the guide ----------------------------------------------------------------------

/** What a docked chat is about: one quest, or a group of them. */
export type ChatTarget = { quest: string } | { group: string };

/** The chat kept for a quest or group, made the first time (or again if it was deleted). Returns its id. */
export async function guideChat(username: string, target: ChatTarget): Promise<string> {
  const t = await getTracking(username);
  let slot: string;
  let title: string;
  if ("quest" in target) {
    const quest = await guideTitle(target.quest);
    slot = `quest:${quest}`;
    title = quest;
  } else {
    const g = findGroup(t, target.group);
    slot = `group:${g.id}`;
    title = g.name;
  }
  const existing = t.chats?.[slot];
  if (existing && (await getChat(existing))) return existing;
  const chat = await createChat(username);
  chat.title = title;
  await saveChat(chat);
  await update(username, (fresh) => {
    fresh.chats = { ...fresh.chats, [slot]: chat.id };
  });
  return chat.id;
}

/**
 * A note for the model about what the player has open beside the chat: the quest and the step they're
 * on, or the group and its quests. Sent with each message (not saved in the chat), so it's always current
 * and the player never has to say which quest or step they mean.
 */
export async function chatFocus(username: string, target: ChatTarget): Promise<string | null> {
  if ("quest" in target) {
    const guide = await playerGuide(username, target.quest);
    if (!guide) return null;
    const steps = guide.stages.flatMap((s) => s.steps);
    const at = steps.find((s) => !s.done);
    const done = steps.filter((s) => s.done).length;
    return `[The player has ${guide.quest}'s quick guide open beside this chat${guide.tracked ? "" : " (not tracked)"}: ${done} of ${guide.total} steps ticked` +
      (at ? `, on step ${at.id}: "${at.text}". "This step" or "it" means that step` : ", every step ticked") +
      ". When they say they've done something, tick those steps with track_quest; quest_progress or quest_steps has the details.]";
  }
  const overview = await trackingOverview(username);
  const g = overview.groups.find((x) => x.id === target.group);
  if (!g) return null;
  const ids = new Set([g.id, ...overview.groups.filter((s) => s.parent === g.id).map((s) => s.id)]);
  const quests = overview.quests.filter((q) => q.group && ids.has(q.group));
  return `[The player has their tracked quest group "${g.name}" open beside this chat${g.state === "waiting" ? `, waiting for ${g.waitingFor.join(", ")} (current levels in brackets)` : ""}: ` +
    quests.map((q) => (q.finished ? `${q.quest} (finished)` : `${q.quest} (step ${q.current?.id ?? "?"} of ${q.total})`)).join(", ") +
    ". quest_progress has each quest's current step; tick steps with track_quest.]";
}

// --- Requirements and prices --------------------------------------------------------------------

export interface QuestRequirement {
  check: Check;
  /** "60 Attack", "Waterfall Quest", "100 quest points". */
  label: string;
  /** Against the account; unknown without one (or without quest data for quests). */
  status: "met" | "unmet" | "unknown";
  /** The account's level or points now. */
  have?: number;
  /** The level can be boosted. */
  boostable?: boolean;
  /** Prerequisite quests: whether the wiki copy has a guide for it, so it can be tracked. */
  hasGuide?: boolean;
}

type RequirementRow = { type: string; name: string; level: number; boostable: number | null };

/** A quest's requirement rows and prerequisite quests as checks: levels, combat, quest points, then quests. */
function checksFor(rows: RequirementRow[], prereqs: string[]): { check: Check; boostable?: boolean }[] {
  const checks: { check: Check; boostable?: boolean }[] = [];
  for (const r of rows) {
    if (r.type === "skill") {
      const skill = SKILLS.find((s) => key(s) === key(r.name));
      if (skill) checks.push({ check: { type: "skill", skill, level: r.level }, ...(r.boostable !== null ? { boostable: !!r.boostable } : {}) });
    } else if (r.type === "combat") checks.push({ check: { type: "combat", level: r.level } });
    else if (r.type === "quest_points") checks.push({ check: { type: "quest_points", points: r.level } });
  }
  for (const q of prereqs) checks.push({ check: { type: "quest", quest: q } });
  return checks;
}

/** A quest's levels, quest points and prerequisite quests (its own, not inherited ones), each checked against the account. */
export async function questRequirements(quest: string, username?: string): Promise<QuestRequirement[] | null> {
  const found = await locateGuide(quest);
  if (!found || !existsSync(dbPath())) return null;
  const db = new DatabaseSync(dbPath(), { readOnly: true });
  let rows: RequirementRow[];
  let prereqs: string[];
  try {
    rows = db.prepare("SELECT type, name, level, boostable FROM requirements WHERE title = ?").all(found.title) as typeof rows;
    prereqs = (db.prepare(
      "SELECT DISTINCT l.target FROM links l JOIN pages p ON p.title = l.target AND p.folder LIKE 'quests%' WHERE l.source = ? AND l.kind = 'requires' AND l.depth = 1",
    ).all(found.title) as { target: string }[]).map((r) => r.target);
  } finally {
    db.close();
  }
  const checks = checksFor(rows, prereqs);
  const guides = new Set(guideTitles().map(key));
  const player = username ? await lookUp(username) : null;
  return Promise.all(checks.map(async ({ check, boostable }) => {
    const e = await evaluateCheck(check, player);
    return {
      check, label: checkLabel(check), status: e.status,
      ...(e.current !== undefined ? { have: e.current } : {}),
      ...(boostable !== undefined ? { boostable } : {}),
      ...(check.type === "quest" ? { hasGuide: guides.has(key(check.quest)) } : {}),
    };
  }));
}

/** A requirement a quest has that the account doesn't meet yet. */
export interface QuestBlocker {
  label: string;
  have?: number;
  boostable?: boolean;
}

/** A skill level the tracked quests need, and which quests need it. */
export interface SkillGap {
  skill: string;
  have: number;
  /** The highest level any of them needs. */
  need: number;
  /** Whether every quest that needs it allows a boost. */
  boostable: boolean;
  quests: { quest: string; level: number }[];
}

export interface QuestReadiness {
  /** Each tracked quest's requirements the account doesn't meet yet, by quest; an empty list when it meets them all. */
  tracked: Record<string, QuestBlocker[]>;
  /** Quests with a guide that the account hasn't started, isn't tracking and meets every requirement for. */
  ready: string[];
  /** Skill levels the tracked quests not yet finished still need, the ones holding back the most quests first. */
  gaps: SkillGap[];
}

/**
 * What the account can do across the quests (#77): what's holding each tracked quest back, which quests it
 * could start now, and the levels worth training. Reads every quest's requirements in one go.
 */
export async function questReadiness(username: string): Promise<QuestReadiness> {
  const empty: QuestReadiness = { tracked: {}, ready: [], gaps: [] };
  const player = await lookUp(username);
  if (!player || !existsSync(dbPath())) return empty;
  const titles = guideTitles();
  const wanted = new Set(titles.map(key));
  const rows = new Map<string, RequirementRow[]>();
  const prereqs = new Map<string, string[]>();
  const db = new DatabaseSync(dbPath(), { readOnly: true });
  try {
    for (const r of db.prepare("SELECT title, type, name, level, boostable FROM requirements").all() as (RequirementRow & { title: string })[]) {
      if (wanted.has(key(r.title))) rows.set(key(r.title), [...(rows.get(key(r.title)) ?? []), r]);
    }
    const links = db.prepare(
      "SELECT DISTINCT l.source, l.target FROM links l JOIN pages p ON p.title = l.target AND p.folder LIKE 'quests%' WHERE l.kind = 'requires' AND l.depth = 1",
    ).all() as { source: string; target: string }[];
    for (const l of links) if (wanted.has(key(l.source))) prereqs.set(key(l.source), [...(prereqs.get(key(l.source)) ?? []), l.target]);
  } finally {
    db.close();
  }

  // Requirements not met, or null when one can't be checked (so the quest isn't offered as ready).
  async function unmet(quest: string): Promise<{ check: Check; blocker: QuestBlocker }[] | null> {
    const out: { check: Check; blocker: QuestBlocker }[] = [];
    for (const { check, boostable } of checksFor(rows.get(key(quest)) ?? [], prereqs.get(key(quest)) ?? [])) {
      const e = await evaluateCheck(check, player);
      if (e.status === "unknown") return null;
      if (e.status === "unmet") out.push({ check, blocker: { label: checkLabel(check), ...(e.current !== undefined ? { have: e.current } : {}), ...(boostable !== undefined ? { boostable } : {}) } });
    }
    return out;
  }

  const tracking = await getTracking(username);
  const trackedNames = new Set(tracking.tracked.map((t) => key(t.quest)));
  const result: QuestReadiness = { tracked: {}, ready: [], gaps: [] };
  const gaps = new Map<string, SkillGap>();
  for (const t of tracking.tracked) {
    const missing = await unmet(t.quest);
    if (!missing) continue;
    result.tracked[t.quest] = missing.map((m) => m.blocker);
    if (questStatus(player, t.quest) === "completed") continue;
    for (const { check, blocker } of missing) {
      if (check.type !== "skill") continue;
      const gap = gaps.get(check.skill) ?? { skill: check.skill, have: blocker.have ?? 1, need: 0, boostable: true, quests: [] };
      gap.need = Math.max(gap.need, check.level);
      gap.boostable &&= !!blocker.boostable;
      gap.quests.push({ quest: t.quest, level: check.level });
      gaps.set(check.skill, gap);
    }
  }
  for (const title of titles) {
    if (trackedNames.has(key(title)) || questStatus(player, title) !== "not started") continue;
    const missing = await unmet(title);
    if (missing && !missing.length) result.ready.push(title);
  }
  result.gaps = [...gaps.values()].sort((a, b) => b.quests.length - a.quests.length || (a.need - a.have) - (b.need - b.have));
  return result;
}

export interface PricedItem {
  /** As the guide lists it, e.g. "3 planks". */
  text: string;
  /** The GE item it matched, and how many. */
  item: string;
  quantity: number;
  /** Each, in coins. */
  price: number;
}

/** A guide line's item and quantity: "3 planks" → 3 × "planks", "2,000 coins" → 2000 coins, "a hammer" → 1 × "hammer". */
export function parseItem(text: string): { name: string; quantity: number } {
  const clean = text.replace(/['"]+$/, "").replace(/^(an?|your|some)\s+/i, "").trim();
  const m = /^([\d,]+)\s*(?:x\s+)?(.+)$/i.exec(clean);
  return m ? { name: m[2].trim(), quantity: Number(m[1].replace(/,/g, "")) || 1 } : { name: clean, quantity: 1 };
}

/**
 * GE prices for each stage's items needed, and the stage's total. Items are matched to GE names
 * exactly (or without a plural "s"); ones that don't match (gear, "food", untradeables) are left out.
 */
export async function questItemPrices(quest: string): Promise<{ stages: { heading: string; items: PricedItem[]; total: number }[]; total: number; items: PricedItem[]; itemsTotal: number } | null> {
  const guide = await questGuide(quest);
  if (!guide) return null;
  const parsed = guide.stages.map((s) => s.itemsRequired.map((text) => ({ text, ...parseItem(text) })));
  // The quest page's items to bring, by the item each links to first ("[[Dramen staff|Dramen]] or ..."), else their text.
  const brought = (guide.questDetails?.items ?? []).filter((i) => !i.obtained).map((i) => ({ text: i.text, ...parseItem(i.links[0] ?? i.text), quantity: parseItem(i.text).quantity }));
  const names = [...parsed.flat(), ...brought].flatMap((p) => [p.name, p.name.replace(/s$/i, "")]);
  const prices = await pricesByName(names);
  const price = (p: { text: string; name: string; quantity: number }): PricedItem[] => {
    if (/^coins?$/i.test(p.name)) return [{ text: p.text, item: "Coins", quantity: p.quantity, price: 1 }];
    const hit = prices.get(p.name.toLowerCase()) ?? prices.get(p.name.replace(/s$/i, "").toLowerCase());
    return hit ? [{ text: p.text, item: hit.name, quantity: p.quantity, price: hit.price }] : [];
  };
  const stages = guide.stages.map((s, i) => {
    const items = parsed[i].flatMap(price);
    return { heading: s.heading, items, total: items.reduce((n, x) => n + x.price * x.quantity, 0) };
  });
  const items = brought.flatMap(price);
  return { stages, total: stages.reduce((n, s) => n + s.total, 0), items, itemsTotal: items.reduce((n, x) => n + x.price * x.quantity, 0) };
}
