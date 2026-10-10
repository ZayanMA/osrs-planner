import { cached, getJson, HOUR } from "./http.js";
import { hasQuest, type Player } from "./player.js";
import { wikiUrl } from "./wiki.js";

interface GuideJson {
  activity: string;
  category: string;
  members: boolean;
  intensity?: string;
  skill?: string;
  quest?: string;
  other?: string;
}

interface Requirement { name: string; level?: number; optional: boolean }

export interface MoneyMaker {
  page: string;
  activity: string;
  category: string;
  members: boolean;
  intensity: string | null;
  profitPerHour: number;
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

const loadGuides = cached(6 * HOUR, async (): Promise<MoneyMaker[]> => {
  const query = "bucket('money_making_guide').select('page_name','value','json').limit(5000).run()";
  const url = `https://oldschool.runescape.wiki/api.php?${new URLSearchParams({ action: "bucket", format: "json", query })}`;
  const data = await getJson<{ bucket: { page_name: string; value: string; json: string }[] }>(url);
  return data.bucket.map((row) => {
    const j = JSON.parse(row.json) as GuideJson;
    return {
      page: row.page_name,
      activity: plain(j.activity),
      category: j.category,
      members: j.members,
      intensity: j.intensity ?? null,
      profitPerHour: Math.round(Number(row.value) || 0),
      skills: parseSkills(j.skill),
      quests: parseQuests(j.quest),
      otherRequirements: j.other ? plain(j.other) : null,
    };
  });
});

function playerLevel(player: Player, skill: string): number | undefined {
  if (skill === "Combat level") return player.combatLevel;
  return player.levels[skill];
}

export interface Match {
  page: string;
  url: string;
  activity: string;
  category: string;
  intensity: string | null;
  profitPerHour: number;
  missing: string[];
  questsUnknown: string[];
  recommendedNotMet: string[];
  otherRequirements: string | null;
}

export async function findMoneyMakers(
  player: Player,
  opts: { category?: string; includeNearMisses?: boolean; limit?: number; membersOnly?: boolean },
): Promise<{ eligible: Match[]; nearMisses: Match[]; totalGuides: number }> {
  const guides = await loadGuides();
  const results: Match[] = [];

  for (const g of guides) {
    if (g.category === "Ironman") continue;
    if (opts.membersOnly === false && g.members) continue;
    if (opts.category && !g.category.toLowerCase().includes(opts.category.toLowerCase())) continue;

    const missing: string[] = [];
    const recommendedNotMet: string[] = [];
    const questsUnknown: string[] = [];

    for (const s of g.skills) {
      const have = playerLevel(player, s.name);
      // Requirements on things we can't measure (Achievement Diary badges etc.) stay in otherRequirements.
      if (have === undefined || s.level === undefined) continue;
      if (have < s.level) (s.optional ? recommendedNotMet : missing).push(`${s.name} ${s.level} (have ${have})`);
    }
    for (const q of g.quests) {
      const done = hasQuest(player, q.name);
      if (done === null) questsUnknown.push(q.name);
      else if (!done) (q.optional ? recommendedNotMet : missing).push(`Quest: ${q.name}`);
    }

    results.push({
      page: g.page,
      url: wikiUrl(g.page),
      activity: g.activity,
      category: g.category,
      intensity: g.intensity,
      profitPerHour: g.profitPerHour,
      missing,
      questsUnknown,
      recommendedNotMet,
      otherRequirements: g.otherRequirements,
    });
  }

  const limit = opts.limit ?? 15;
  const byProfit = (a: Match, b: Match) => b.profitPerHour - a.profitPerHour;
  return {
    totalGuides: guides.length,
    eligible: results.filter((r) => r.missing.length === 0).sort(byProfit).slice(0, limit),
    nearMisses: opts.includeNearMisses
      ? results.filter((r) => r.missing.length > 0 && r.missing.length <= 2).sort(byProfit).slice(0, limit)
      : [],
  };
}
