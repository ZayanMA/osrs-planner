import "dotenv/config";

export type ProviderId = "claude-code" | "anthropic-api" | "ollama";

const env = process.env;

export const config = {
  // Bound to localhost by default: in claude-code mode this server spends the
  // host user's own Claude subscription, so it must not be reachable by others.
  host: env.HOST ?? "127.0.0.1",
  port: Number(env.PORT ?? 4100),

  // The OSRS Wiki and prices APIs ask for a descriptive User-Agent with contact info.
  userAgent: env.WIKI_USER_AGENT ?? "osrs-planner/0.1 (self-hosted; github.com/ZayanMA/osrs-planner)",

  defaultProvider: (env.DEFAULT_PROVIDER as ProviderId | undefined) ?? "claude-code",

  claudeCode: {
    // Unset = whatever model the user's Claude Code defaults to.
    model: env.CLAUDE_CODE_MODEL || undefined,
  },
  anthropic: {
    apiKey: env.ANTHROPIC_API_KEY || undefined,
    model: env.ANTHROPIC_MODEL ?? "claude-opus-5-5",
  },
  ollama: {
    url: (env.OLLAMA_URL ?? "http://127.0.0.1:11434").replace(/\/$/, ""),
    model: env.OLLAMA_MODEL ?? "qwen3:8b",
  },
};
