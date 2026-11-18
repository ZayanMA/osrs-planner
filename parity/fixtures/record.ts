/**
 * Records a handful of real responses from the OSRS Hiscores and GE prices API, so the parity
 * harness's mock server (parity/lib/mockServer.ts) can replay them offline instead of both
 * backends hitting the real services on every run.
 *
 * Run by hand, sparingly — this is the only script in parity/ that touches the network:
 *   backend/node_modules/.bin/tsx parity/fixtures/record.ts
 *
 * Records, for the public account "Lynx Titan" (the wiki's own example of a maxed account, so
 * its Hiscores response is stable and uncontroversial to commit):
 *   - the Hiscores lite JSON
 *   - the WikiSync RuneLite endpoint (expected to answer "no data": Lynx Titan hasn't WikiSynced)
 *   - the prices API's item mapping and latest-price snapshot (not account-specific)
 * Four requests total, with the app's own User-Agent (see backend/src/config.ts).
 */
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const outDir = path.join(here, "recorded");
const USER_AGENT = "osrs-planner/0.1 (self-hosted; github.com/ZayanMA/osrs-planner; parity harness recording)";
const ACCOUNT = "Lynx Titan";

async function record(name: string, url: string): Promise<void> {
  console.log(`GET ${url}`);
  const res = await fetch(url, { headers: { "User-Agent": USER_AGENT } });
  const body = { status: res.status, headers: { "content-type": res.headers.get("content-type") ?? "application/json" }, body: await res.text() };
  await mkdir(outDir, { recursive: true });
  await writeFile(path.join(outDir, `${name}.json`), JSON.stringify(body, null, 2));
  console.log(`  -> ${res.status}, saved to recorded/${name}.json`);
}

await record("hiscores-lynx-titan", `https://secure.runescape.com/m=hiscore_oldschool/index_lite.json?player=${encodeURIComponent(ACCOUNT)}`);
await record("wikisync-lynx-titan", `https://sync.runescape.wiki/runelite/player/${encodeURIComponent(ACCOUNT)}/STANDARD`);
await record("prices-mapping", "https://prices.runescape.wiki/api/v1/osrs/mapping");
await record("prices-latest", "https://prices.runescape.wiki/api/v1/osrs/latest");

// The live wiki API (wiki_search/wiki_page tools), for the stable, short "Cabbage" page: a search
// hit, a full parse, and a parse of a title that doesn't exist (for the not-found case).
const WIKI_API = "https://oldschool.runescape.wiki/api.php";
await record("wiki-search-cabbage", `${WIKI_API}?action=query&list=search&srsearch=Cabbage&srlimit=8&format=json&formatversion=2`);
await record("wiki-page-cabbage", `${WIKI_API}?action=parse&page=Cabbage&prop=wikitext%7Csections&redirects=1&format=json&formatversion=2`);
await record("wiki-page-notfound", `${WIKI_API}?action=parse&page=ThisPageDoesNotExist12345XYZ&prop=wikitext%7Csections&redirects=1&format=json&formatversion=2`);

console.log("Done. Recorded fixtures are committed under parity/fixtures/recorded/ for the mock server to replay.");
