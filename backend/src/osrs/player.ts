import { config } from "../config.js";
import { cached, getJson, MINUTE, NotFoundError } from "./http.js";
import { readQuestExport } from "./questExport.js";

interface HiscoreSkill { id: number; name: string; rank: number; level: number; xp: number }
interface HiscoreActivity { id: number; name: string; rank: number; score: number }
interface HiscoreResponse { name: string; skills: HiscoreSkill[]; activities: HiscoreActivity[] }

interface WikiSyncResponse {
  username: string;
  timestamp: string;
  /** 0 = not started, 1 = in progress, 2 = complete */
  quests: Record<string, 0 | 1 | 2>;
  achievement_diaries: Record<string, Record<string, { complete: boolean; tasks: boolean[] }>>;
  levels: Record<string, number>;
}

export interface Player {
  username: string;
  levels: Record<string, number>;
  combatLevel: number;
  totalLevel: number;
  sources: {
    hiscores: boolean;
    wikisync: boolean;
    wikisyncUpdated?: string;
    /** The Quest State Exporter plugin's file was found on this machine. */
    questExport: boolean;
    questExportUpdated?: string;
    /** Which source the quest lists came from: the more recently updated of the two. */
    quests: "quest-state-exporter" | "wikisync" | null;
  };
  /** null without quest data from either the Quest State Exporter or the WikiSync RuneLite plugin. */
  quests: { completed: string[]; inProgress: string[]; notStarted: string[] } | null;
  diaries: Record<string, string[]> | null;
  activities: { name: string; score: number }[];
}

const fetchHiscores = cached(5 * MINUTE, async (username: string) => {
  try {
    return await getJson<HiscoreResponse>(
      `${config.externalApis.hiscoresBaseUrl}/m=hiscore_oldschool/index_lite.json?player=${encodeURIComponent(username)}`,
    );
  } catch (err) {
    if (err instanceof NotFoundError) return null;
    throw err;
  }
});

const fetchWikiSync = cached(5 * MINUTE, async (username: string) => {
  const res = await fetch(`${config.externalApis.wikiSyncBaseUrl}/runelite/player/${encodeURIComponent(username)}/STANDARD`, {
    headers: { "User-Agent": config.userAgent },
  });
  // Players who've never synced get HTTP 400 with code NO_USER_DATA, not a 404.
  if (res.status === 400 || res.status === 404) return null;
  if (!res.ok) throw new Error(`HTTP ${res.status} from WikiSync`);
  const data = (await res.json()) as WikiSyncResponse | { code: string };
  return "quests" in data ? data : null;
});

export function combatLevel(l: Record<string, number>): number {
  const get = (s: string) => l[s] ?? 1;
  const base = 0.25 * (get("Defence") + Math.max(get("Hitpoints"), 10) + Math.floor(get("Prayer") / 2));
  const melee = 0.325 * (get("Attack") + get("Strength"));
  const range = 0.325 * Math.floor((3 * get("Ranged")) / 2);
  const mage = 0.325 * Math.floor((3 * get("Magic")) / 2);
  return Math.floor(base + Math.max(melee, range, mage));
}

export async function getPlayer(username: string): Promise<Player | null> {
  const name = username.trim();
  const [hs, ws, qe] = await Promise.all([fetchHiscores(name), fetchWikiSync(name), readQuestExport(name)]);
  if (!hs && !ws && !qe) return null;

  // Hiscores omit skills below the ranking cutoff (level -1); WikiSync fills those gaps.
  const levels: Record<string, number> = { ...(ws?.levels ?? {}) };
  for (const s of hs?.skills ?? []) {
    if (s.name !== "Overall" && s.level > 0) levels[s.name] = s.level;
  }
  delete levels.Overall;
  if (!levels.Hitpoints) levels.Hitpoints = 10;

  const byStatus = (status: 0 | 1 | 2) =>
    Object.entries(ws?.quests ?? {}).filter(([q, v]) => v === status && q !== ".").map(([q]) => q);
  const wsQuests = ws ? { completed: byStatus(2), inProgress: byStatus(1), notStarted: byStatus(0) } : null;
  // Both plugins report RuneLite's quest names, so whichever saw the game last wins: the local
  // file is near-live, but WikiSync can be newer after playing on another computer.
  const useExport = !!qe && (!ws || Date.parse(qe.timestamp) >= Date.parse(ws.timestamp));
  const quests = useExport ? qe.quests : wsQuests;

  const diaries = ws
    ? Object.fromEntries(
        Object.entries(ws.achievement_diaries).map(([area, tiers]) => [
          area,
          Object.entries(tiers).filter(([, t]) => t.complete).map(([tier]) => tier),
        ]),
      )
    : null;

  return {
    username: hs?.name ?? ws?.username ?? name,
    levels,
    combatLevel: combatLevel(levels),
    totalLevel: Object.values(levels).reduce((a, b) => a + b, 0),
    sources: {
      hiscores: !!hs,
      wikisync: !!ws,
      wikisyncUpdated: ws?.timestamp,
      questExport: !!qe,
      questExportUpdated: qe?.timestamp,
      quests: useExport ? "quest-state-exporter" : ws ? "wikisync" : null,
    },
    quests,
    diaries,
    activities: (hs?.activities ?? []).filter((a) => a.score > 0).map(({ name, score }) => ({ name, score })),
  };
}
