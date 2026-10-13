import { existsSync, readFileSync, statSync } from "node:fs";
import { mkdir, readFile, rename, writeFile } from "node:fs/promises";
import { DatabaseSync } from "node:sqlite";
import path from "node:path";
import { config } from "./config.js";
import { getPlayer, type Player } from "./osrs/player.js";
import { dbPath, type PlacePoint } from "./wiki/db.js";
import { findPage, readWiki } from "./wiki/local.js";
import { PLACES_FILE, QUEST_FILES, WIKI_DIR } from "./wiki/mirror.js";
import type { QuestStage, QuestStep, QuestSteps } from "./wiki/questGuide.js";

/**
 * Quest guides from the mirror's steps.json, with each step's pages sorted into NPCs, items and places
 * and its location looked up in places.json; and the player's quest tracking: which quest they're on
 * and the steps they've ticked off, saved per player under data/quest-tracking.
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

/** The quest a name, alias or guide title is about, and where its steps are; null if the mirror has no quick guide for it. */
async function locateGuide(quest: string): Promise<{ title: string; dir: string; questUrl?: string } | null> {
  const name = quest.trim().replace(/\/Quick guide$/i, "");
  const entry = (await findPage(`${name}/Quick guide`)) ?? (await findPage(name));
  if (!entry) return null;
  const dir = path.posix.dirname(entry.path);
  if (!existsSync(path.join(WIKI_DIR, dir, QUEST_FILES.steps))) return null;
  const title = entry.title.replace(/\/Quick guide$/, "");
  const page = await findPage(title);
  return { title, dir, questUrl: page && page.title === title ? page.url : undefined };
}

/** A quest's quick guide as stages and steps, ticked as `done` says; null if the mirror has no quick guide for it. */
export async function questGuide(quest: string, done: Set<string> = new Set()): Promise<GuideView | null> {
  const found = await locateGuide(quest);
  if (!found) return null;
  const steps = JSON.parse(await readFile(path.join(WIKI_DIR, found.dir, QUEST_FILES.steps), "utf8")) as QuestSteps;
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
    ...(details ? { details } : {}), stages, total: stages.reduce((n, s) => n + s.steps.length, 0),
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

export interface QuestTracking {
  username: string;
  /** The quest being played now, by its wiki title. */
  active: string | null;
  /** Steps ticked by hand, per quest. */
  quests: Record<string, { done: string[]; startedAt: string; updatedAt: string }>;
}

const trackingDir = path.join(config.dataDir, "quest-tracking");
/** One file per account, named loosely so "Some Player" and "some_player" share it. */
const trackingFile = (username: string) => path.join(trackingDir, `${username.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "_"}.json`);

export async function getTracking(username: string): Promise<QuestTracking> {
  try {
    return JSON.parse(await readFile(trackingFile(username), "utf8")) as QuestTracking;
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code !== "ENOENT") throw err;
    return { username, active: null, quests: {} };
  }
}

async function saveTracking(t: QuestTracking): Promise<void> {
  await mkdir(trackingDir, { recursive: true });
  const file = trackingFile(t.username);
  // Write then rename, so a crash mid-write can't leave half a file.
  await writeFile(`${file}.tmp`, JSON.stringify(t, null, 2));
  await rename(`${file}.tmp`, file);
}

export class QuestError extends Error {}

/** Starts tracking a quest (and makes it the active one), or stops with null. Returns the quest's title. */
export async function setActiveQuest(username: string, quest: string | null): Promise<string | null> {
  const t = await getTracking(username);
  if (quest === null) {
    t.active = null;
  } else {
    const found = await locateGuide(quest);
    if (!found) throw new QuestError(`There's no quick guide for "${quest}" in the local wiki copy.`);
    t.active = found.title;
    const now = new Date().toISOString();
    t.quests[found.title] ??= { done: [], startedAt: now, updatedAt: now };
  }
  await saveTracking(t);
  return t.active;
}

/** Ticks steps off (or back on) in a quest, by id; unknown ids are refused. Returns the quest's title. */
export async function tickSteps(username: string, quest: string, steps: string[], done: boolean): Promise<string> {
  const guide = await questGuide(quest);
  if (!guide) throw new QuestError(`There's no quick guide for "${quest}" in the local wiki copy.`);
  const ids = new Set(guide.stages.flatMap((s) => s.steps.map((st) => st.id)));
  const unknown = steps.filter((s) => !ids.has(s));
  if (unknown.length) throw new QuestError(`${guide.quest}'s guide has no step ${unknown.join(", ")}; its steps are 1 to ${guide.total}.`);
  const t = await getTracking(username);
  const now = new Date().toISOString();
  const q = (t.quests[guide.quest] ??= { done: [], startedAt: now, updatedAt: now });
  const set = new Set(q.done);
  for (const s of steps) {
    if (done) set.add(s);
    else set.delete(s);
  }
  // Kept in guide order, so the file reads naturally.
  q.done = [...ids].filter((id) => set.has(id));
  q.updatedAt = now;
  await saveTracking(t);
  return guide.quest;
}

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

export interface QuestProgress {
  username: string;
  active: {
    quest: string;
    guideUrl: string;
    questUrl?: string;
    /** From the account's live quest data (Quest State Exporter or WikiSync), null without it. */
    status: QuestStatus | null;
    statusSource: Player["sources"]["quests"];
    done: number;
    total: number;
    /** The first step not ticked off, with the stage it's in; null once every step is ticked. */
    current: (StepView & { stage: { path: string; itemsRequired: string[]; recommended: string[]; notes: string[] } }) | null;
    /** The steps after it. */
    upcoming: { id: string; text: string }[];
  } | null;
  /** Every quest with ticked steps or that was started here. */
  tracked: { quest: string; done: number; updatedAt: string }[];
}

/** The player's active quest with its current step, and how far through their other tracked quests they are. */
export async function questProgress(username: string, opts: { player?: Player | null; upcoming?: number } = {}): Promise<QuestProgress> {
  const t = await getTracking(username);
  const tracked = Object.entries(t.quests).map(([quest, q]) => ({ quest, done: q.done.length, updatedAt: q.updatedAt }))
    .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
  if (!t.active) return { username, active: null, tracked };
  const guide = await questGuide(t.active, new Set(t.quests[t.active]?.done ?? []));
  if (!guide) return { username, active: null, tracked };
  const player = opts.player !== undefined ? opts.player : await getPlayer(username).catch(() => null);

  const steps = guide.stages.flatMap((stage) => stage.steps.map((step) => ({ step, stage })));
  const at = steps.findIndex((s) => !s.step.done);
  const current = at === -1 ? null : steps[at];
  return {
    username,
    active: {
      quest: guide.quest, guideUrl: guide.url, ...(guide.questUrl ? { questUrl: guide.questUrl } : {}),
      status: questStatus(player, guide.quest), statusSource: player?.sources.quests ?? null,
      done: steps.filter((s) => s.step.done).length, total: guide.total,
      current: current && {
        ...current.step,
        stage: { path: current.stage.path, itemsRequired: current.stage.itemsRequired, recommended: current.stage.recommended, notes: current.stage.notes },
      },
      upcoming: at === -1 ? [] : steps.slice(at + 1, at + 1 + (opts.upcoming ?? 2)).map((s) => ({ id: s.step.id, text: s.step.text })),
    },
    tracked,
  };
}
