/** OSRS skills in the in-game Skills tab order (read across the rows), with their token colours. */
export const SKILLS = [
  "Attack", "Hitpoints", "Mining",
  "Strength", "Agility", "Smithing",
  "Defence", "Herblore", "Fishing",
  "Ranged", "Thieving", "Cooking",
  "Prayer", "Crafting", "Firemaking",
  "Magic", "Fletching", "Woodcutting",
  "Runecraft", "Slayer", "Farming",
  "Construction", "Hunter", "Sailing",
] as const;

export type SkillName = (typeof SKILLS)[number];

/** The skill's colour token, e.g. "var(--skill-agility)". Unknown names get the neutral border colour. */
export function skillColor(skill: string): string {
  const known = (SKILLS as readonly string[]).includes(skill);
  return known ? `var(--skill-${skill.toLowerCase()})` : "var(--color-border-strong)";
}

/** The wiki's icon for a skill. */
export function skillIcon(skill: string): string {
  return `https://oldschool.runescape.wiki/images/${encodeURIComponent(`${skill}_icon.png`)}`;
}
