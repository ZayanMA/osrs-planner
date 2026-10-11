import { cached, getJson, HOUR } from "./http.js";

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

/** Every money making guide on the wiki, with its profit per hour (calculated by the wiki from current prices) and requirements. */
export const loadMoneyMakers = cached(6 * HOUR, async (): Promise<MoneyMaker[]> => {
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
