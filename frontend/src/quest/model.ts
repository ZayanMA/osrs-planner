import type { PlanCheck, Player, QuestGroup, QuestStatus, TrackingOverview } from "../api";

export const loose = (s: string) => s.toLowerCase().replace(/[^a-z0-9]+/g, " ").trim();

/** What the account's live quest data (Quest State Exporter or WikiSync) says about a quest. */
export function statusOf(player: Player | null, quest: string): QuestStatus | null {
  const q = player?.quests;
  if (!q) return null;
  const has = (list: string[]) => list.some((x) => loose(x) === loose(quest));
  return has(q.completed) ? "completed" : has(q.inProgress) ? "in progress" : has(q.notStarted) ? "not started" : null;
}

export const STATUS_TAG = {
  completed: { tone: "ok", icon: "check", label: "Completed in game" },
  "in progress": { tone: "warn", icon: "sparkle", label: "Started in game" },
  "not started": { tone: "neutral", icon: undefined, label: "Not started in game" },
} as const;

/** A guide step's text without its markdown: links become their text, bold and italics go. */
export const plainText = (md: string) =>
  md.replace(/!\[[^\]]*\]\([^)]*\)/g, "").replace(/\[([^\]]+)\]\((?:<[^>]*>|[^)]*)\)/g, "$1").replace(/(\*\*|__|\*|_)(\S[^*_]*?)\1/g, "$2").replace(/\s+/g, " ").trim();

/** "Vorkath › After 60 Attack" for a sub-group, the name for a top-level one. */
export function groupLabel(groups: QuestGroup[], id: string | undefined): string | undefined {
  const g = groups.find((x) => x.id === id);
  if (!g) return undefined;
  const parent = groups.find((x) => x.id === g.parent);
  return parent ? `${parent.name} › ${g.name}` : g.name;
}

/** Groups in display order: each top-level group followed by its sub-groups. */
export function orderedGroups(groups: QuestGroup[]): QuestGroup[] {
  return groups.filter((g) => !g.parent).flatMap((g) => [g, ...groups.filter((s) => s.parent === g.id)]);
}

export const isTracked = (overview: TrackingOverview | null, quest: string) => !!overview?.quests.some((q) => loose(q.quest) === loose(quest));

/** A check in a few words, as the server words it: "60 Attack", "Waterfall Quest". */
export function checkLabel(c: PlanCheck): string {
  switch (c.type) {
    case "skill": return `${c.level} ${c.skill}`;
    case "quest": return c.quest;
    case "combat": return `combat level ${c.level}`;
    case "quest_points": return `${c.points} quest points`;
    case "diary": return `${c.area} ${c.tier} diary`;
  }
}

export const wikiLink = (page: string) => `https://oldschool.runescape.wiki/w/${encodeURIComponent(page.replace(/ /g, "_"))}`;

/** "a", "a and b", "a, b and c". */
export const listText = (xs: string[]) => (xs.length < 2 ? xs.join("") : `${xs.slice(0, -1).join(", ")} and ${xs[xs.length - 1]}`);

/** What to ask the AI for a plan that gets the account the levels some quests need. */
export const levelsPlanPrompt = (levels: string[], quests: string[]) =>
  `Make me a plan to get ${listText(levels)} so I can do ${listText(quests)}.`;
