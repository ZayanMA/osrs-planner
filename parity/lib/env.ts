import type { MockServer } from "./mockServer.js";

/** The environment a parity-harness backend run starts with: its own port and data dir, and the mock server standing in for every external API. */
export function envFor(dataDir: string, port: number, mock: MockServer): NodeJS.ProcessEnv {
  const env = { ...process.env };
  delete env.OSRS_PLANNER_HOME; // Use DATA_DIR directly, not the desktop app's per-user folder layout.
  return {
    ...env,
    PORT: String(port),
    HOST: "127.0.0.1",
    DATA_DIR: dataDir,
    HISCORES_BASE_URL: mock.bases.hiscores,
    WIKISYNC_BASE_URL: mock.bases.wikiSync,
    PRICES_BASE_URL: mock.bases.prices,
    WIKI_BASE_URL: mock.bases.wiki,
  };
}
