import type { PlanStep } from "../api";

/** How the plan's steps are laid out: grouped by what kind of step they are, or as one list in plan order. */
export type Layout = "kind" | "order";

export interface StepGroup {
  key: string;
  title: string;
  /** Steps in display order. */
  steps: PlanStep[];
  done: number;
  total: number;
}

export const isDone = (s: PlanStep) => s.done || s.autoDone;
export const isBlocked = (s: PlanStep) => !isDone(s) && s.blockedBy.length > 0;
/** Not done and nothing in the way: something the player can work on now. */
export const isAvailable = (s: PlanStep) => !isDone(s) && s.blockedBy.length === 0;

const KINDS: { key: string; title: string; match: (s: PlanStep) => boolean }[] = [
  { key: "kind:skills", title: "Skills", match: (s) => s.check?.type === "skill" },
  { key: "kind:quests", title: "Quests", match: (s) => s.check?.type === "quest" },
  { key: "kind:diaries", title: "Achievement diaries", match: (s) => s.check?.type === "diary" },
  { key: "kind:account", title: "Combat and quest points", match: (s) => s.check?.type === "combat" || s.check?.type === "quest_points" },
];
const OTHER = "Other steps";

/** Can do now first, then blocked, then done; plan order inside each band. */
function byReadiness(steps: PlanStep[]): PlanStep[] {
  const rank = (s: PlanStep) => (isDone(s) ? 2 : isBlocked(s) ? 1 : 0);
  return steps.map((s, i) => ({ s, i })).sort((a, b) => rank(a.s) - rank(b.s) || a.i - b.i).map(({ s }) => s);
}

function group(key: string, title: string, steps: PlanStep[]): StepGroup {
  return { key, title, steps, done: steps.filter(isDone).length, total: steps.length };
}

/**
 * Steps with a check group by kind (skills, quests, diaries, combat and quest points). Steps without one
 * group under their own heading (`group`, e.g. "Gear and supplies"), in the order those first appear,
 * with ungrouped ones last under "Other steps".
 */
export function groupSteps(steps: PlanStep[], layout: Layout): StepGroup[] {
  if (layout === "order") return [group("order", "All steps", steps)];
  const groups: StepGroup[] = [];
  for (const kind of KINDS) {
    const members = steps.filter((s) => s.check && kind.match(s));
    if (members.length) groups.push(group(kind.key, kind.title, byReadiness(members)));
  }
  const phases = new Map<string, PlanStep[]>();
  for (const s of steps) {
    if (s.check && KINDS.some((k) => k.match(s))) continue;
    const name = s.group?.trim() || OTHER;
    phases.set(name, [...(phases.get(name) ?? []), s]);
  }
  const named = [...phases.keys()].filter((n) => n !== OTHER);
  for (const name of [...named, ...(phases.has(OTHER) ? [OTHER] : [])]) {
    groups.push(group(`phase:${name}`, name, byReadiness(phases.get(name)!)));
  }
  return groups;
}

/** Names the player has used for step groups, for the editor's suggestions. */
export function groupNames(steps: PlanStep[]): string[] {
  return [...new Set(steps.flatMap((s) => (s.group?.trim() ? [s.group.trim()] : [])))];
}

/** Total XP needed for a level, from the game's formula. */
export function xpForLevel(level: number): number {
  let points = 0;
  for (let l = 1; l < level; l++) points += Math.floor(l + 300 * 2 ** (l / 7));
  return Math.floor(points / 4);
}

/**
 * How far a step's value is toward its target, 0 to 1. Skill levels go by XP, since the last few levels
 * take most of it: 52 of 60 Agility is under half the XP.
 */
export function stepFraction(s: PlanStep): number | null {
  if (s.current === undefined || s.target === undefined || s.target <= 0) return null;
  if (s.current >= s.target) return 1;
  if (s.check?.type === "skill") return xpForLevel(s.current) / xpForLevel(s.target);
  return s.current / s.target;
}

/** The wiki page for a quest; quest pages lead with requirements and a walkthrough. */
export function questUrl(quest: string): string {
  return `https://oldschool.runescape.wiki/w/${encodeURIComponent(quest.replace(/ /g, "_"))}`;
}

/** "just now", "4 min ago", "2 h ago", "3 days ago". */
export function timeAgo(iso: string, now = Date.now()): string {
  const s = Math.max(0, (now - new Date(iso).getTime()) / 1000);
  if (s < 45) return "just now";
  const m = Math.round(s / 60);
  if (m < 60) return `${m} min ago`;
  const h = Math.round(m / 60);
  if (h < 24) return `${h} h ago`;
  const d = Math.round(h / 24);
  return `${d} day${d === 1 ? "" : "s"} ago`;
}
