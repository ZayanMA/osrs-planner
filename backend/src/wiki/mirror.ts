import { readFile } from "node:fs/promises";
import path from "node:path";
import { config } from "../config.js";

/** Where `npm run wiki:sync` writes the local copy of the wiki. */
export const WIKI_DIR = path.join(config.dataDir, "wiki");
export const INDEX_FILE = "index.json";

/** The mirror's index straight from disk, or null if there's no mirror yet. */
export async function readIndex(): Promise<WikiIndex | null> {
  try {
    return JSON.parse(await readFile(path.join(WIKI_DIR, INDEX_FILE), "utf8")) as WikiIndex;
  } catch {
    return null;
  }
}

export interface IndexEntry {
  title: string;
  /** Relative to WIKI_DIR, with forward slashes, e.g. "quests/Dragon Slayer I.md". */
  path: string;
  folder: string;
  url: string;
  summary: string;
  /** Other titles that redirect here, e.g. "DS1". */
  aliases: string[];
  revid: number;
}

export interface WikiIndex {
  syncedAt: string;
  pages: IndexEntry[];
}

/** What each folder holds, shown to the model by wiki_list. */
export const FOLDERS: Record<string, string> = {
  quests: "Quests, with requirements, items needed, rewards and walkthroughs",
  "quests/miniquests": "Miniquests",
  "achievement-diaries": "Achievement diaries and their tasks",
  skills: "Skill overview pages",
  "guides/training": "Skill training guides",
  "guides/money-making": "Money making guides",
  "guides/strategies": "Boss and monster strategy guides",
  "guides/quick-guides": "Short step-by-step quest guides",
  bosses: "Bosses: stats, mechanics and drops",
  monsters: "Monsters: stats, locations and drops",
  npcs: "Non-combat NPCs",
  items: "Items: stats, uses, sources and value",
  shops: "Shops and their stock",
  spells: "Spells",
  locations: "Cities, dungeons, regions and other places",
  activities: "Minigames and other activities",
};

/**
 * Which folder a page belongs in, or null to leave it out of the mirror.
 * The infobox a page uses is the most reliable signal; categories cover the rest.
 */
export function classify(title: string, categories: Set<string>, infoboxType?: string): string | null {
  const box = infoboxType ?? "";
  if (title.startsWith("Money making guide/")) return "guides/money-making";
  if (title.endsWith("/Strategies")) return "guides/strategies";
  if (title.endsWith("/Quick guide")) return "guides/quick-guides";
  if (title.includes("/")) return null; // Other subpages are mostly history, tables and transcripts.
  if (categories.has("Disambiguation")) return null;
  if (categories.has("Training guides")) return "guides/training";
  if (categories.has("Achievement diaries") || / Diary$/.test(title)) return "achievement-diaries";
  if (box === "miniquest" || (box === "quest" && categories.has("Miniquests"))) return "quests/miniquests";
  if (box === "quest") return "quests";
  if (categories.has("Bosses")) return "bosses";
  if (box === "monster") return "monsters";
  if (box === "item" || box === "bonuses" || box === "construction") return "items";
  if (box === "npc") return "npcs";
  if (box === "shop") return "shops";
  if (box === "spell") return "spells";
  if (box === "location" || categories.has("Dungeons")) return "locations";
  if (box === "activity" || box === "minigame" || categories.has("Minigames")) return "activities";
  if (box === "skill" || categories.has("Skills")) return "skills";
  return null;
}

/** File name for a page inside its folder, safe on Windows. */
export function fileName(title: string, folder: string): string {
  let name = title;
  if (folder === "guides/money-making") name = name.replace(/^Money making guide\//, "");
  name = name.replace(/\/(Strategies|Quick guide)$/, "");
  name = name.replace(/[<>:"/\\|?*]/g, "-").replace(/[. ]+$/, "").slice(0, 150);
  return `${name}.md`;
}
