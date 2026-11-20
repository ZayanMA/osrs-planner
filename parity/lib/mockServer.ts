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
  const [hiscores, wikiSync, mapping, latest, wikiSearch, wikiPage, wikiPageNotFound, moneyMakersBucket, obsoleteCategory] = await Promise.all([
    loadRecorded("hiscores-lynx-titan"),
    loadRecorded("wikisync-lynx-titan"),
    loadRecorded("prices-mapping"),
    loadRecorded("prices-latest"),
    loadRecorded("wiki-search-cabbage"),
    loadRecorded("wiki-page-cabbage"),
    loadRecorded("wiki-page-notfound"),
    loadRecorded("wiki-money-makers-bucket"),
    loadRecorded("wiki-obsolete-money-makers-category"),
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
    // The live wiki API (wiki_search/wiki_page tools; the mirror sync itself uses the fake wiki,
    // not this server). Only the "Cabbage" page and search term are recorded, so that's what
    // every case in the tool parity harness uses.
    if (api === "wiki" && rest === "/api.php") {
      const action = url.searchParams.get("action");
      if (action === "query" && url.searchParams.get("list") === "search") {
        return send(res, wikiSearch);
      }
      if (action === "parse") {
        const page = url.searchParams.get("page") ?? "";
        return send(res, page === "Cabbage" ? wikiPage : wikiPageNotFound);
      }
      // loadMoneyMakers (wiki_query's money_makers/obsolete_money_makers tables): one bucket row
      // and an empty obsolete-guides category, enough for wiki_query to actually run rather than
      // fail on both backends' own network-race error (whichever of the two requests Promise.all/
      // try_join! sees reject first, which isn't reliably the same request every run).
      if (action === "bucket") return send(res, moneyMakersBucket);
      if (action === "query" && url.searchParams.get("list") === "categorymembers") {
        return send(res, obsoleteCategory);
      }
    }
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
