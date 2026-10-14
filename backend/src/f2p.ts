import type { Check } from "./plans.js";
import { databaseAvailable, queryWikiDb } from "./wiki/query.js";

/**
 * Free-to-play mode (Settings > freeToPlay): the prompt states the rule, and the tools enforce what
 * they can. wiki_query hides members pages (FREE_TO_PLAY_VIEWS) and members money makers, other tools
 * flag members content in their results, and the plan tools won't save steps that need members.
 */

/** Skills a free-to-play account can't train. */
export const MEMBERS_SKILLS = ["Agility", "Herblore", "Thieving", "Fletching", "Slayer", "Hunter", "Construction", "Farming", "Sailing"];

/**
 * Run on each wiki_query connection in free-to-play mode. Temporary views take precedence over the
 * database's own tables of the same name, so the model's queries read these without changing; main.<table>
 * still reads everything, for when the player asks about members content by name. Pages with members = null
 * (no flag in their infobox) are kept: the prompt says to check them before recommending them.
 */
export const FREE_TO_PLAY_VIEWS = `
CREATE TEMP VIEW pages AS SELECT * FROM main.pages WHERE members IS NOT 1;
CREATE TEMP VIEW fields AS SELECT * FROM main.fields WHERE title NOT IN (SELECT title FROM main.pages WHERE members = 1);
CREATE TEMP VIEW sections AS SELECT * FROM main.sections WHERE title NOT IN (SELECT title FROM main.pages WHERE members = 1);
CREATE TEMP VIEW drops AS SELECT * FROM main.drops WHERE monster NOT IN (SELECT title FROM main.pages WHERE members = 1);
CREATE TEMP VIEW quest_order AS SELECT * FROM main.quest_order WHERE quest NOT IN (SELECT title FROM main.pages WHERE members = 1);
CREATE TEMP VIEW training_methods AS SELECT * FROM main.training_methods WHERE guide LIKE 'Free-to-play%';`;

/** Sent with every wiki_query result in free-to-play mode, so the model knows what it's not seeing. */
export const FREE_TO_PLAY_QUERY_NOTE =
  "Free-to-play mode: pages, fields, sections, drops, quest_order and training_methods leave out members pages (members = 1), training_methods has only the " +
  "'Free-to-play ... training' guides, and money_makers and obsolete_money_makers only free-to-play guides (members ones are in members_money_makers, same columns). " +
  "An empty result may mean it's members-only. main.<table> reads everything: use it only to answer a direct question about members content, and say it's members-only. " +
  "Rows from pages with members = null aren't confirmed free-to-play: check before recommending them.";

/** A members skill named with a level ("Reach 50 Agility", "Thieving 40", "Slayer level 30"), or null. "Dragon Slayer I" isn't one. */
export function membersSkillIn(text: string): string | null {
  const skills = MEMBERS_SKILLS.join("|");
  const m = new RegExp(`\\b\\d{1,2}\\s+(${skills})\\b|(?<!Dragon )\\b(${skills})\\s+(?:level\\s+)?\\d{1,2}\\b`, "i").exec(text);
  if (!m) return null;
  const name = (m[1] ?? m[2]).toLowerCase();
  return MEMBERS_SKILLS.find((s) => s.toLowerCase() === name)!;
}

/** Whether each page is members-only, by title or alias (ignoring case): 1, 0, or null when its infobox doesn't say. Pages not in the database are left out. */
export async function membersFlags(names: string[]): Promise<Map<string, { title: string; members: number | null }>> {
  const found = new Map<string, { title: string; members: number | null }>();
  if (!names.length || !databaseAvailable()) return found;
  const list = [...new Set(names.map((n) => n.trim().toLowerCase()))].map((s) => `'${s.replace(/'/g, "''")}'`).join(", ");
  const result = await queryWikiDb(
    `SELECT lower(title), title, members FROM pages WHERE title IN (${list}) ` +
      `UNION ALL SELECT lower(a.alias), p.title, p.members FROM aliases a JOIN pages p ON p.title = a.title WHERE a.alias IN (${list})`,
  );
  if ("error" in result) return found;
  for (const [name, title, members] of result.rows as [string, string, number | null][]) {
    if (!found.has(name)) found.set(name, { title, members });
  }
  return found;
}

/** A plan step as create_plan or update_plan gets it; edits only carry the fields they change. */
interface StepLike {
  id?: string;
  text?: string;
  method?: string | null;
  check?: Check | null;
}

/**
 * Checks plan steps for a free-to-play account. problems are steps that need members (a members skill,
 * quest or any achievement diary) and stop the plan being saved; warnings are quests the wiki can't
 * confirm either way, which are saved but flagged.
 */
export async function membersSteps(steps: StepLike[]): Promise<{ problems: string[]; warnings: string[] }> {
  const problems: string[] = [];
  const warnings: string[] = [];
  const quests = await membersFlags(steps.flatMap((s) => (s.check?.type === "quest" ? [s.check.quest] : [])));
  steps.forEach((step, i) => {
    const name = `Step ${step.id ? `"${step.id}"` : i + 1}${step.text ? ` ("${step.text}")` : ""}`;
    const c = step.check;
    const skill = c?.type === "skill" ? MEMBERS_SKILLS.find((s) => s.toLowerCase() === c.skill.trim().toLowerCase()) : undefined;
    const named = membersSkillIn(`${step.text ?? ""} ${step.method ?? ""}`);
    if (skill ?? named) problems.push(`${name}: ${skill ?? named} is a members-only skill.`);
    else if (c?.type === "diary") problems.push(`${name}: achievement diaries are members-only.`);
    else if (c?.type === "quest") {
      const q = quests.get(c.quest.trim().toLowerCase());
      if (q?.members === 1) problems.push(`${name}: ${q.title} is a members quest.`);
      else if (!q || q.members === null) warnings.push(`${name}: couldn't confirm "${c.quest}" is a free-to-play quest; check it before the player starts it.`);
    }
  });
  return { problems, warnings };
}

/** The error a plan tool returns instead of saving steps that need members. */
export function membersStepsError(problems: string[]): string {
  return `Free-to-play mode is on, so nothing was saved: these steps need members. Replace them with free-to-play ones or leave them out, then try again.\n${problems.join("\n")}`;
}

/** A note for a tool result about one page or item in free-to-play mode, or undefined when there's nothing to say. */
export function membersNote(what: string, members: number | boolean | null | undefined): string | undefined {
  if (members === 1 || members === true) return `Members-only: a free-to-play account can't use ${what}. Only mention it if the player asked about it, and say it's members-only.`;
  if (members === null) return `The wiki doesn't flag ${what} as members or free-to-play: check before recommending it.`;
  return undefined;
}
