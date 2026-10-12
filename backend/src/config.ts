import "dotenv/config";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

// backend/ — this file lives in backend/src (dev) or backend/dist (built).
const backendRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

export type ProviderId = "claude-code" | "anthropic-api" | "ollama";

const env = process.env;

export const config = {
  // Bound to localhost by default: in claude-code mode this server spends the
  // host user's own Claude subscription, so it must not be reachable by others.
  host: env.HOST ?? "127.0.0.1",
  port: Number(env.PORT ?? 4100),

  // Saved chats live here as JSON files.
  dataDir: path.resolve(backendRoot, env.DATA_DIR ?? "data"),

  // RuneLite's folder on this machine, where local plugins such as Quest State Exporter write.
  runeliteDir: env.RUNELITE_DIR ? path.resolve(env.RUNELITE_DIR) : path.join(os.homedir(), ".runelite"),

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
};
