import { readFile } from "node:fs/promises";
import path from "node:path";
import { config } from "../config.js";

/** Where `npm run wiki:sync` writes the local copy of the wiki. */
export const WIKI_DIR = path.join(config.dataDir, "wiki");
export const INDEX_FILE = "index.json";

/** The mirror's index straight from disk (or a half-built one's, given its folder), or null if there's none. */
export async function readIndex(dir = WIKI_DIR): Promise<WikiIndex | null> {
  try {
    return JSON.parse(await readFile(path.join(dir, INDEX_FILE), "utf8")) as WikiIndex;
  } catch {
    return null;
  }
}

export interface IndexEntry {
  title: string;
  /** Relative to WIKI_DIR, with forward slashes, e.g. "quests/Dragon Slayer I/overview.md" (see pagePath). */
  path: string;
  folder: string;
  url: string;
  summary: string;
  /** Other titles that redirect here, e.g. "DS1". */
  aliases: string[];
  revid: number;
  /** Missing from mirrors synced before these were added. */
  categories?: string[];
  infobox?: string;
}

export interface WikiIndex {
  syncedAt: string;
  /** The newest revision on the wiki when the sync started; pages edited since have higher ones. */
  latestRevid?: number;
  /** QUEST_FILES_VERSION when the quest files were last written; missing in older copies. */
  questFiles?: number;
  pages: IndexEntry[];
}

/** Quest pages and quick guides whose files were written by an older version of the app, to fetch again. */
export function questFilesToRefresh(index: WikiIndex): string[] {
  if ((index.questFiles ?? 1) >= QUEST_FILES_VERSION) return [];
  return index.pages.filter((p) => isQuestFolder(p.folder) || isQuickGuide(p.folder)).map((p) => p.title);
}

/** Equipment slots, by the wiki's "<Slot> slot items" categories. */
const SLOTS = ["Head", "Cape", "Neck", "Ammunition", "Weapon", "Two-handed", "Body", "Shield", "Legs", "Hands", "Feet", "Ring"];

/** Skills whose category marks an item as one of its resources or products. */
const ITEM_SKILLS = [
  "Cooking", "Crafting", "Smithing", "Farming", "Herblore", "Fletching", "Construction", "Mining", "Fishing", "Woodcutting",
  "Firemaking", "Hunter", "Runecraft", "Prayer", "Magic", "Thieving", "Agility", "Slayer", "Sailing",
];

/** What each folder holds, listed after a full sync (see cli.ts). */
export const FOLDERS: Record<string, string> = {
  quests: "Quests, a folder each: overview.md is the quest's page (requirements, items needed, rewards, walkthrough)",
  "quests/miniquests": "Miniquests",
  "achievement-diaries": "Achievement diaries and their tasks",
  skills: "Skill overview pages",
  concepts: "Game mechanics and hub pages: quest points, Slayer tasks and masters, Ironman Mode, Combat Achievements, prayers, the optimal quest guide, etc.",
  "guides/training": "Skill training guides",
  "guides/money-making": "Money making guides",
  "guides/strategies": "Boss and monster strategy guides",
  "guides/quick-guides": "Short step-by-step quest guides, kept in each quest's folder as guide.md, with its steps as steps.json",
  bosses: "Bosses: stats, mechanics and drops",
  monsters: "Monsters: stats, locations and drops",
  "npcs/quest": "Non-combat NPCs involved in quests",
  "npcs/merchants": "Shopkeepers, bankers and other traders",
  "npcs/discontinued": "NPCs no longer in the game",
  "npcs/non-interactive": "Background characters that can't be talked to",
  "npcs/other": "Other non-combat NPCs",
  ...Object.fromEntries(SLOTS.map((s) => [`items/equipment/${s.toLowerCase()}`, `${s} slot equipment: stats, requirements and sources`])),
  "items/consumables/food": "Food and other edible items",
  "items/consumables/potions": "Potions and barbarian mixes",
  "items/runes": "Runes and other ammunition-like items that aren't equipped",
  "items/construction": "Construction furniture and flatpacks",
  "items/clue-scrolls": "Clue scrolls and Treasure Trails items",
  "items/quest": "Quest items",
  ...Object.fromEntries(ITEM_SKILLS.map((s) => [`items/skilling/${s.toLowerCase()}`, `${s} resources and products`])),
  "items/discontinued": "Items no longer obtainable: discontinued, unobtainable and Deadman seasonal items",
  "items/interface": "Interface items (not real inventory items)",
  "items/other": "Other items",
  shops: "Shops and their stock",
  spells: "Spells",
  locations: "Cities, dungeons, regions and other places",
  activities: "Minigames and other activities",
};

/** Folders that only hold other folders. */
export const PARENT_FOLDERS: Record<string, string> = {
  guides: "Guides: training, money making, boss strategies and quick quest guides",
  npcs: "Non-combat NPCs, by role",
  items: "Items, by type",
  "items/equipment": "Equipment, by slot",
  "items/consumables": "Food and potions",
  "items/skilling": "Skilling resources and products, by skill",
};

/** Pages per folder, counting everything below it, e.g. "items" includes "items/equipment/head". */
export function folderCounts(pages: { folder: string }[]): Map<string, number> {
  const counts = new Map<string, number>();
  for (const p of pages) {
    const parts = p.folder.split("/");
    for (let i = 1; i <= parts.length; i++) {
      const f = parts.slice(0, i).join("/");
      counts.set(f, (counts.get(f) ?? 0) + 1);
    }
  }
  return counts;
}

/** Hub and mechanics pages with no infobox of their own, by category. */
const CONCEPT_CATEGORIES = [
  "Mechanics", "Game modes", "Ironman Mode", "Slayer", "Slayer task", "Slayer Masters", "Quests", "Guides", "Interface",
  "Status effects", "Combat", "Transportation", "Economy", "Community", "Prayer",
];
/** Hub pages worth keeping whose categories don't say so. */
const CONCEPT_TITLES = new Set(["Combat Achievements", "Optimal quest guide", "Quest points"]);

function itemFolder(categories: Set<string>, box: string): string {
  const slot = SLOTS.find((s) => categories.has(`${s} slot items`));
  if (slot) return `items/equipment/${slot.toLowerCase()}`;
  if (box === "construction" || categories.has("Furniture")) return "items/construction";
  if (categories.has("Clue scrolls") || categories.has("Treasure Trails")) return "items/clue-scrolls";
  if (categories.has("Potions") || categories.has("Barbarian mixes")) return "items/consumables/potions";
  if (categories.has("Edible items") || categories.has("Food")) return "items/consumables/food";
  if (categories.has("Runes") || categories.has("Ammunition")) return "items/runes";
  if (categories.has("Discontinued content") || categories.has("Unobtainable items") || categories.has("Deadman seasonal items")) return "items/discontinued";
  if (categories.has("Interface items")) return "items/interface";
  if (categories.has("Quest items")) return "items/quest";
  const skill = ITEM_SKILLS.find((s) => categories.has(s));
  return skill ? `items/skilling/${skill.toLowerCase()}` : "items/other";
}

function npcFolder(categories: Set<string>): string {
  if (categories.has("Discontinued content")) return "npcs/discontinued";
  if (categories.has("Merchants") || categories.has("Bankers")) return "npcs/merchants";
  if (categories.has("Quest NPCs")) return "npcs/quest";
  if (categories.has("Non-interactive characters")) return "npcs/non-interactive";
  return "npcs/other";
}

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
  if (box === "item" || box === "bonuses" || box === "construction") return itemFolder(categories, box);
  if (box === "npc") return npcFolder(categories);
  if (box === "shop") return "shops";
  if (box === "spell") return "spells";
  if (box === "location" || categories.has("Dungeons")) return "locations";
  if (box === "activity" || box === "minigame" || categories.has("Minigames")) return "activities";
  if (box === "skill" || categories.has("Skills")) return "skills";
  if (CONCEPT_TITLES.has(title) || (!box && CONCEPT_CATEGORIES.some((c) => categories.has(c)))) return "concepts";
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

/** Every quest has a folder of its own, holding its page and quick guide; miniquests too, so a guide always finds its quest's. */
export const QUESTS_DIR = "quests";
/** In a quest's folder: the quest's page, its quick guide, the guide's steps and the guide's images. */
export const QUEST_FILES = {
  overview: "overview.md", guide: "guide.md", steps: "steps.json", images: "images",
  /** From the quest page's {{Quest details}}: where to start and what to bring. */
  details: "details.json",
  /** Steps from the quest page's own walkthrough, used when there's no quick guide. */
  walkthrough: "walkthrough.json",
} as const;

/**
 * Bumped when what's read from quest pages and quick guides into the files above changes, so the next
 * sync fetches those pages again (a few hundred) instead of the whole wiki.
 */
export const QUEST_FILES_VERSION = 2;
/** Coordinates of every mirrored page whose infobox has a map, at the top of the mirror. */
export const PLACES_FILE = "places.json";

export const isQuestFolder = (folder: string) => folder === "quests" || folder === "quests/miniquests";
export const isQuickGuide = (folder: string) => folder === "guides/quick-guides";

/**
 * Where a page is written, relative to the mirror: "quests/Dragon Slayer I/overview.md" for a quest,
 * "quests/Dragon Slayer I/guide.md" for its quick guide, "<folder>/<name>.md" for everything else.
 * The folder stays what the page is (wiki_list and wiki_query's pages.folder), even where the path differs.
 */
export function pagePath(title: string, folder: string): string {
  const name = fileName(title, folder).slice(0, -3);
  if (isQuestFolder(folder)) return `${QUESTS_DIR}/${name}/${QUEST_FILES.overview}`;
  if (isQuickGuide(folder)) return `${QUESTS_DIR}/${name}/${QUEST_FILES.guide}`;
  return `${folder}/${name}.md`;
}

/** The same path made unique with the page's id, for a title that only differs from another's in case. */
export function uniquePath(file: string, pageid: number): string {
  const inFolder = new RegExp(`^(${QUESTS_DIR}/[^/]+)/(${QUEST_FILES.overview}|${QUEST_FILES.guide})$`).exec(file);
  return inFolder ? `${inFolder[1]} (${pageid})/${inFolder[2]}` : file.replace(/\.md$/, ` (${pageid}).md`);
}
