import { promises as fs } from "node:fs";
import path from "node:path";
import { config } from "../config.js";

/**
 * Quest states written on this machine by the Quest State Exporter RuneLite plugin
 * (github.com/iamthecodeDECODEDORG/runelite-quest-state-exporter, on the Plugin Hub).
 * It writes ~/.runelite/quest-state-exporter/<name>.json atomically after login, on any quest
 * change, and every 5 minutes. Quest names are RuneLite's, the same ones WikiSync reports.
 */

interface ExportFile {
  schemaVersion: string;
  timestampIso: string;
  rsn: string;
  quests: { questPoints: number; entries: { id: string; name: string; state: "FINISHED" | "IN_PROGRESS" | "NOT_STARTED" }[] };
}

export interface QuestExport {
  /** When the plugin wrote the file (ISO). */
  timestamp: string;
  questPoints: number;
  quests: { completed: string[]; inProgress: string[]; notStarted: string[] };
}

export const questExportDir = () => path.join(config.runeliteDir, "quest-state-exporter");

/** The plugin swaps any character outside [a-zA-Z0-9 _-] for "_" (in-game names use non-breaking spaces). */
const normalise = (name: string) => name.toLowerCase().replace(/[^a-z0-9]+/g, " ").trim();

/** The export file for this account, matched loosely since players type names in any case or spacing. */
export async function findExportFile(username: string): Promise<string | null> {
  let files: string[];
  try {
    files = await fs.readdir(questExportDir());
  } catch {
    return null; // Plugin not installed, or never logged in with it.
  }
  const want = normalise(username);
  const file = files.find((f) => f.endsWith(".json") && normalise(f.slice(0, -5)) === want);
  return file ? path.join(questExportDir(), file) : null;
}

export async function readExportFile(file: string): Promise<QuestExport | null> {
  try {
    const data = JSON.parse(await fs.readFile(file, "utf8")) as ExportFile;
    if (!data.schemaVersion?.startsWith("1.") || !Array.isArray(data.quests?.entries)) {
      console.warn(`[quest-export] ${file}: unsupported schema ${data.schemaVersion}`);
      return null;
    }
    const byState = (state: string) => data.quests.entries.filter((q) => q.state === state).map((q) => q.name);
    return {
      timestamp: data.timestampIso,
      questPoints: data.quests.questPoints,
      quests: { completed: byState("FINISHED"), inProgress: byState("IN_PROGRESS"), notStarted: byState("NOT_STARTED") },
    };
  } catch (err) {
    console.warn(`[quest-export] couldn't read ${file}: ${err instanceof Error ? err.message : err}`);
    return null;
  }
}

export async function readQuestExport(username: string): Promise<QuestExport | null> {
  const file = await findExportFile(username);
  return file ? readExportFile(file) : null;
}

/**
 * Calls onChange with the account's export whenever the plugin rewrites it. Polls the file's
 * modified time rather than using fs.watch, which misses atomic renames on some platforms and
 * can't watch a folder the plugin hasn't created yet. Returns a function that stops watching.
 */
export function watchQuestExport(username: string, onChange: (exp: QuestExport) => void, intervalMs = 2000): () => void {
  // undefined until the first check, which only records where things stand:
  // the caller already has the current state from getPlayer.
  let lastMtime: number | undefined;
  let busy = false;
  const check = async () => {
    if (busy) return;
    busy = true;
    try {
      const file = await findExportFile(username);
      const mtimeMs = file ? (await fs.stat(file)).mtimeMs : 0;
      const first = lastMtime === undefined;
      if (mtimeMs === lastMtime) return;
      lastMtime = mtimeMs;
      if (first || !file) return;
      const exp = await readExportFile(file);
      if (exp) onChange(exp);
    } catch {
      // The file can vanish briefly; try again next tick.
    } finally {
      busy = false;
    }
  };
  void check();
  const timer = setInterval(check, intervalMs);
  return () => clearInterval(timer);
}
