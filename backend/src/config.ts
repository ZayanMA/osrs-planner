import dotenv from "dotenv";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

// backend/ — this file lives in backend/src (dev) or backend/dist (built).
const backendRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

/**
 * The desktop app sets OSRS_PLANNER_HOME to a per-user folder (e.g. %APPDATA%\OSRS Planner) that app
 * updates leave alone: settings then come from config.env there, and data goes in its data/ folder.
 * Without it (running from a clone), settings come from .env in the folder the backend starts in and
 * data goes in backend/data, as before.
 */
const home = process.env.OSRS_PLANNER_HOME ? path.resolve(process.env.OSRS_PLANNER_HOME) : undefined;
export const envFile = home ? path.join(home, "config.env") : path.resolve(".env");
dotenv.config({ path: envFile, quiet: true });

export type ProviderId = "claude-code" | "anthropic-api" | "ollama";

const env = process.env;

export const config = {
  // Where to tell people to change a setting.
  settingsLocation: home ? "the app's settings (Settings → App settings in the menu bar)" : "backend/.env",

  // Bound to localhost by default: in claude-code mode this server spends the
  // host user's own Claude subscription, so it must not be reachable by others.
  host: env.HOST ?? "127.0.0.1",
  port: Number(env.PORT ?? 4100),

  // Chats, plans, settings and the local wiki copy. DATA_DIR overrides it (a relative path is from backend/).
  dataDir: env.DATA_DIR ? path.resolve(backendRoot, env.DATA_DIR) : home ? path.join(home, "data") : path.join(backendRoot, "data"),

  // RuneLite's folder on this machine, where local plugins such as Quest State Exporter write.
  runeliteDir: env.RUNELITE_DIR ? path.resolve(env.RUNELITE_DIR.replace(/^~(?=$|[\\/])/, os.homedir())) : path.join(os.homedir(), ".runelite"),

  // The OSRS Wiki and prices APIs ask for a descriptive User-Agent with contact info.
  userAgent: env.WIKI_USER_AGENT ?? "osrs-planner/0.1 (self-hosted; github.com/ZayanMA/osrs-planner)",

  defaultProvider: (env.DEFAULT_PROVIDER as ProviderId | undefined) ?? "claude-code",

  // Starting models only: once one is picked in the UI's settings, that wins.
  claudeCode: {
    model: env.CLAUDE_CODE_MODEL || "claude-sonnet-5-5",
  },
  anthropic: {
    apiKey: env.ANTHROPIC_API_KEY || undefined,
    model: env.ANTHROPIC_MODEL || "claude-sonnet-5-5",
  },
  ollama: {
    url: (env.OLLAMA_URL ?? "http://127.0.0.1:11434").replace(/\/$/, ""),
    model: env.OLLAMA_MODEL ?? "qwen3:8b",
  },

  /**
   * The external OSRS services this app calls. Overridable so the parity harness (parity/) can
   * point both backends at a local mock server instead of the real wiki, hiscores and prices
   * sites; defaults are the real hosts, unchanged from before these existed.
   */
  externalApis: {
    hiscoresBaseUrl: (env.HISCORES_BASE_URL ?? "https://secure.runescape.com").replace(/\/$/, ""),
    wikiSyncBaseUrl: (env.WIKISYNC_BASE_URL ?? "https://sync.runescape.wiki").replace(/\/$/, ""),
    pricesBaseUrl: (env.PRICES_BASE_URL ?? "https://prices.runescape.wiki").replace(/\/$/, ""),
    // The OSRS Wiki itself: its MediaWiki API (sync, money makers, AI wiki search) and page/image URLs.
    wikiBaseUrl: (env.WIKI_BASE_URL ?? "https://oldschool.runescape.wiki").replace(/\/$/, ""),
  },
};
