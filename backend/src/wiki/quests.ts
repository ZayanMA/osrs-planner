import { linkTargets } from "./facts.js";
import { rawTemplateParams } from "./wikitext.js";

/** Structured requirements and rewards for one quest, parsed from its wiki page at sync time. */
export interface QuestInfo {
  /**
   * Pages linked from the requirements, which include every prerequisite quest (the wiki lists
   * prerequisites of prerequisites too). Also holds non-quest links such as monsters or places,
   * so filter against known quest titles before use.
   */
  requires: string[];
  skills: { skill: string; level: number; boostable?: boolean }[];
  /** Quest points needed to start. */
  questPoints?: number;
  /** Combat level listed as a requirement. */
  combat?: number;
  /** Pages listed under "Required for completing": quests, diaries and other content needing this quest. */
  requiredFor: string[];
  /** Quest points rewarded. */
  qp?: number;
  difficulty?: string;
  length?: string;
}

const plain = (s: string | undefined) => s?.replace(/\[\[(?:[^\]|]*\|)?([^\]]*)\]\]/g, "$1").replace(/\{\{[^}]*\}\}/g, "").trim() || undefined;

/** Reads a quest page's {{Quest details}}, rewards and "Required for completing" section; undefined if it has no details. */
export function parseQuest(wikitext: string): QuestInfo | undefined {
  const details = rawTemplateParams(wikitext, "Quest details");
  if (!details) return undefined;

  const skills: QuestInfo["skills"] = [];
  let questPoints: number | undefined;
  let combat: number | undefined;
  const requirements = details.requirements ?? "";
  for (const line of requirements.split("\n")) {
    for (const m of line.matchAll(/\{\{\s*scp\s*\|\s*([^|}]+?)\s*\|\s*([\d,]+)/gi)) {
      const skill = m[1].charAt(0).toUpperCase() + m[1].slice(1).toLowerCase();
      const level = Number(m[2].replace(/,/g, ""));
      if (/^quests?$/i.test(skill)) questPoints = level;
      else if (skill === "Combat") combat = level;
      else {
        const boost = /\{\{\s*boostable\s*\|\s*(yes|no)/i.exec(line)?.[1] ?? (/\[\[boostable\]\]/i.test(line) ? "yes" : undefined);
        skills.push({ skill, level, ...(boost ? { boostable: boost.toLowerCase() === "yes" } : {}) });
      }
    }
    // "250 [[quest points]]" without the SCP template.
    const qp = /([\d,]+)\s*\[\[quest points?(?:\|[^\]]*)?\]\]/i.exec(line);
    if (qp && questPoints === undefined) questPoints = Number(qp[1].replace(/,/g, ""));
  }

  const section = /==\s*Required for completing\s*==([\s\S]*?)(?=\n==[^=]|$)/i.exec(wikitext)?.[1] ?? "";
  const rewards = rawTemplateParams(wikitext, "Quest rewards");
  const qp = rewards?.qp ? Number(rewards.qp) : undefined;

  return {
    requires: [...new Set(linkTargets(requirements))],
    skills,
    ...(questPoints !== undefined ? { questPoints } : {}),
    ...(combat !== undefined ? { combat } : {}),
    requiredFor: [...new Set(linkTargets(section))],
    ...(qp !== undefined && !Number.isNaN(qp) ? { qp } : {}),
    difficulty: plain(details.difficulty),
    length: plain(details.length),
  };
}
