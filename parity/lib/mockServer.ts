/**
 * A tiny local HTTP server that replays recorded external-API responses (parity/fixtures/recorded/),
 * so the parity runner never calls the real Hiscores, WikiSync, prices or wiki APIs. One server
 * handles all four, each under its own path prefix; the runner points each backend's
 * HISCORES_BASE_URL / WIKISYNC_BASE_URL / PRICES_BASE_URL / WIKI_BASE_URL (see backend/src/config.ts)
 * at the matching prefix.
 */
import { createServer, type Server } from "node:http";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const recordedDir = path.resolve(here, "../fixtures/recorded");

interface Recorded { status: number; headers: Record<string, string>; body: string }

async function loadRecorded(name: string): Promise<Recorded> {
  return JSON.parse(await readFile(path.join(recordedDir, `${name}.json`), "utf8")) as Recorded;
}

const LYNX_TITAN = "lynx titan";

export interface MockServer {
  /** Base URLs for each external API this server stands in for. */
  bases: { hiscores: string; wikiSync: string; prices: string; wiki: string };
  stop: () => Promise<void>;
}

/** Starts the mock server on a free port and returns the base URLs to give each backend. */
export async function startMockServer(): Promise<MockServer> {
  // Loaded once per server start; these are small enough to keep in memory for the run's lifetime.
  const [hiscores, wikiSync, mapping, latest] = await Promise.all([
    loadRecorded("hiscores-lynx-titan"),
    loadRecorded("wikisync-lynx-titan"),
    loadRecorded("prices-mapping"),
    loadRecorded("prices-latest"),
  ]);

  const send = (res: import("node:http").ServerResponse, recorded: Recorded) => {
    res.writeHead(recorded.status, recorded.headers);
    res.end(recorded.body);
  };
  const notFound = (res: import("node:http").ServerResponse, body: unknown) => {
    res.writeHead(404, { "content-type": "application/json" });
    res.end(JSON.stringify(body));
  };

  const server: Server = createServer((req, res) => {
    const url = new URL(req.url ?? "/", "http://127.0.0.1");
    const parts = url.pathname.split("/").filter(Boolean);
    const api = parts.shift(); // "hiscores" | "wikisync" | "prices" | "wiki"
    const rest = `/${parts.join("/")}`;

    if (api === "hiscores" && rest === "/m=hiscore_oldschool/index_lite.json") {
      const player = (url.searchParams.get("player") ?? "").trim().toLowerCase();
      return player === LYNX_TITAN ? send(res, hiscores) : notFound(res, { error: "player not found" });
    }
    if (api === "wikisync" && /^\/runelite\/player\/[^/]+\/STANDARD$/.test(rest)) {
      const player = decodeURIComponent(rest.split("/")[3] ?? "").trim().toLowerCase();
      // Every player gets the same "no data" answer, except Lynx Titan's own recorded response
      // (which happens to also be "no data": that account has never used WikiSync).
      return send(res, player === LYNX_TITAN ? wikiSync : wikiSync);
    }
    if (api === "prices" && rest === "/api/v1/osrs/mapping") return send(res, mapping);
    if (api === "prices" && rest === "/api/v1/osrs/latest") return send(res, latest);
    if (api === "prices" && rest === "/api/v1/osrs/1h") {
      res.writeHead(200, { "content-type": "application/json" });
      return res.end(JSON.stringify({ data: {} })); // Not recorded: the parity routes don't need hourly volume.
    }
    // The live wiki API (api.php): none of the plain HTTP routes the runner exercises call it
    // (the mirror sync uses the fake wiki, not this server), so any request here is unexpected.
    notFound(res, { error: `mock server has no recorded response for ${req.method} ${url.pathname}${url.search}` });
  });

  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as { port: number };
  const base = (p: string) => `http://127.0.0.1:${port}/${p}`;

  return {
    bases: { hiscores: base("hiscores"), wikiSync: base("wikisync"), prices: base("prices"), wiki: base("wiki") },
    stop: () => new Promise<void>((resolve) => server.close(() => resolve())),
  };
}
