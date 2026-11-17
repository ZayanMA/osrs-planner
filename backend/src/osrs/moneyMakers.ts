import { config } from "../config.js";
import { cached, getJson, HOUR } from "./http.js";
import type { Player } from "./player.js";

interface GuideJson {
  activity: string;
  category: string;
  members: boolean;
  intensity?: string;
  skill?: string;
  quest?: string;
  other?: string;
  inputs?: { value: number; qty: number }[];
  prices?: Record<string, unknown>;
  /** Recurring guides only: minutes per run, and how often it can be done ("90 minutes"). */
  time?: number | string;
  recurrence?: string;
}

interface Requirement { name: string; level?: number; optional: boolean }

export interface MoneyMaker {
  page: string;
  activity: string;
  category: string;
  members: boolean;
  intensity: string | null;
  /** Null for recurring guides (farm runs, birdhouses...), whose profit is per run. */
  profitPerHour: number | null;
  recurring: boolean;
  profitPerRun: number | null;
  runMinutes: number | null;
  /** How often a recurring guide can be done, as the wiki writes it ("90 minutes"). */
  recurrence: string | null;
  /** Why the wiki counts the guide as obsolete, or null if it's worthwhile. */
  obsolete: string | null;
  skills: Requirement[];
  quests: Requirement[];
  otherRequirements: string | null;
}

/** Wikitext/HTML fragment -> readable plain text. */
function plain(text: string): string {
  return text
    .replace(/<span class="scp" data-skill="([^"]+)"(?: data-level="([^"]*)")?[^>]*>.*?<\/span>/g, (_, s, l) => `${s}${l ? " " + l : ""}`)
    .replace(/<br\s*\/?>/g, "")
    .replace(/<[^>]+>/g, "")
    .replace(/\[\[(?:[^|\]]*\|)?([^\]]+)\]\]/g, "$1")
    .replace(/^\s*\*\s*/gm, "")
    .replace(/[ \t]+/g, " ")
    .trim();
}

const OPTIONAL = /optional|recommended/i;

function parseSkills(html: string | undefined): Requirement[] {
  if (!html) return [];
  const reqs: Requirement[] = [];
  for (const line of html.split("\n")) {
    const spans = [...line.matchAll(/<span class="scp" data-skill="([^"]+)"(?: data-level="([^"]*)")?[^>]*>.*?<\/span>/g)];
    spans.forEach((m, i) => {
      const level = m[2] ? parseInt(m[2], 10) : NaN;
      if (Number.isNaN(level)) return;
      // Text between this badge and the next one on the same line, e.g. " (optional)" or " recommended for Melee".
      const after = line.slice(m.index! + m[0].length, spans[i + 1]?.index ?? line.length);
      // "44 (91 recommended)" means 44 is required and 91 is the recommendation, so a
      // parenthesised number right after the badge doesn't make this level optional.
      const optional = OPTIONAL.test(after) && !/^\s*\(\s*\d/.test(after);
      reqs.push({ name: m[1], level, optional });
    });
  }
  return reqs;
}

function parseQuests(text: string | undefined): Requirement[] {
  if (!text || /^\s*none\s*$/i.test(plain(text))) return [];
  const reqs: Requirement[] = [];
  for (const line of text.split("\n")) {
    const optional = OPTIONAL.test(line);
    for (const m of line.matchAll(/\[\[([^|\]]+)(?:\|[^\]]*)?\]\]/g)) {
      reqs.push({ name: m[1].trim(), optional });
    }
  }
  return reqs;
}

const OBSOLETE_CATEGORY = "Category:Obsolete money making guides";

/**
 * Why the wiki counts a guide as obsolete, or null. Obsolete guides still write bucket rows, so this applies
 * the thresholds Module:Mmgtable uses to put a guide in Category:Obsolete money making guides to the profit
 * we have, then falls back on the category itself, which also covers an editor's |Exclude = yes.
 * Worded to make sense on its own, since the AI may read it in a misaligned UNION column.
 */
export function obsoleteReason(g: { members: boolean; recurring: boolean; profit: number; hasInputs: boolean }, inCategory: boolean): string | null {
  const low = "low profit: under the wiki's minimum";
  if (g.recurring && g.profit <= 0) return "low profit: no profit per run";
  if (!g.recurring && g.members && g.profit <= 100_000) return `${low} of 100k/h for members guides`;
  if (!g.recurring && g.hasInputs && g.profit <= 20_000) return `${low} of 20k/h for guides with costs`;
  if (!g.recurring && g.profit <= 15_000) return `${low} of 15k/h`;
  return inCategory ? "marked obsolete by the wiki's editors" : null;
}

/** Titles in the wiki's obsolete money making guides category. */
async function obsoleteGuides(): Promise<Set<string>> {
  const titles = new Set<string>();
  let cont: Record<string, string> = {};
  for (;;) {
    const params = { action: "query", format: "json", list: "categorymembers", cmtitle: OBSOLETE_CATEGORY, cmnamespace: "0", cmlimit: "max", ...cont };
    const data = await getJson<{ query: { categorymembers: { title: string }[] }; continue?: Record<string, string> }>(
      `${config.externalApis.wikiBaseUrl}/api.php?${new URLSearchParams(params)}`);
    for (const m of data.query.categorymembers) titles.add(m.title);
    if (!data.continue) return titles;
    cont = data.continue;
  }
}

const positive = (v: unknown) => Number(v) > 0;

/**
 * Every money making guide on the wiki, with its profit (calculated by the wiki from current prices),
 * requirements, and whether the wiki counts it as obsolete.
 */
export const loadMoneyMakers = cached(6 * HOUR, async (): Promise<MoneyMaker[]> => {
  const query = "bucket('money_making_guide').select('page_name','value','recurring','json').limit(5000).run()";
  const url = `${config.externalApis.wikiBaseUrl}/api.php?${new URLSearchParams({ action: "bucket", format: "json", query })}`;
  const [data, obsolete] = await Promise.all([
    getJson<{ bucket: { page_name: string; value: string; recurring?: string; json: string }[] }>(url),
    obsoleteGuides(),
  ]);
  return data.bucket.map((row) => {
    const j = JSON.parse(row.json) as GuideJson;
    const profit = Math.round(Number(row.value) || 0);
    // The bucket API returns true as "" and leaves false out.
    const recurring = row.recurring !== undefined;
    const p = j.prices ?? {};
    const hasInputs = [p.input, p.input_perhour, p.input_perkill].some(positive) || (j.inputs ?? []).some((i) => i.value * i.qty > 0);
    return {
      page: row.page_name,
      activity: plain(j.activity),
      category: j.category,
      members: j.members,
      intensity: j.intensity ?? null,
      profitPerHour: recurring ? null : profit,
      recurring,
      profitPerRun: recurring ? profit : null,
      runMinutes: recurring && positive(j.time) ? Number(j.time) : null,
      recurrence: recurring ? j.recurrence ?? null : null,
      obsolete: obsoleteReason({ members: j.members, recurring, profit, hasInputs }, obsolete.has(row.page_name)),
      skills: parseSkills(j.skill),
      quests: parseQuests(j.quest),
      otherRequirements: j.other ? plain(j.other) : null,
    };
  });
});

/** The base quest name of a requirement link: "Rfd#Sir Amik Varze" -> "Rfd". */
const questName = (name: string) => name.split("#")[0].trim().toLowerCase();

/** A guide's requirements as one line, e.g. "Hunter 57, Magic 54 (optional), Children of the sun", or null if it has none. */
export function requirementsText(m: MoneyMaker): string | null {
  const parts = [
    ...m.skills.map((s) => `${s.name}${s.level ? ` ${s.level}` : ""}${s.optional ? " (optional)" : ""}`),
    ...m.quests.map((q) => `${q.name.split("#")[0].trim()}${q.optional ? " (optional)" : ""}`),
  ];
  return parts.length ? [...new Set(parts)].join(", ") : null;
}

/**
 * The guide's required skill levels and quests the player doesn't have, as one line, or null if they meet them all.
 * The guides' quest field also links items and places, so only names in the player's WikiSync quest list count as quests;
 * without WikiSync data, any quest-like requirement is reported as unknown rather than guessed.
 */
export function missingFor(m: MoneyMaker, player: Player): string | null {
  const missing: string[] = [];
  for (const s of m.skills) {
    if (s.optional || !s.level) continue;
    const have = s.name === "Combat level" ? player.combatLevel : player.levels[s.name];
    if (have !== undefined && have < s.level) missing.push(`${s.name} ${s.level} (has ${have})`);
  }
  const quests = player.quests;
  const known = quests && new Set([...quests.completed, ...quests.inProgress, ...quests.notStarted].map((q) => q.toLowerCase()));
  const done = quests && new Set(quests.completed.map((q) => q.toLowerCase()));
  for (const q of m.quests) {
    if (q.optional) continue;
    const name = questName(q.name);
    if (!known) missing.push(`${q.name.split("#")[0].trim()} (quest progress unknown)`);
    else if (known.has(name) && !done!.has(name)) missing.push(q.name.split("#")[0].trim());
  }
  return missing.length ? [...new Set(missing)].join(", ") : null;
}
