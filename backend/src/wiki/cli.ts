/**
 * Syncs the local wiki mirror from the command line:
 *
 *   npm run wiki:sync            fetches only what the copy is missing (the first run, or the rest
 *                                of an interrupted one, downloads everything)
 *   npm run wiki:sync -- --full  throw the copy away and re-download everything
 */
import { folderCounts, FOLDERS, PARENT_FOLDERS, readIndex, WIKI_DIR } from "./mirror.js";
import { syncWiki } from "./sync.js";

async function main() {
  let lastPhase = "";
  const result = await syncWiki({
    full: process.argv.includes("--full"),
    onProgress: ({ phase, done, total, estimated, kept }) => {
      if (lastPhase && phase !== lastPhase) console.log();
      lastPhase = phase;
      const of = total !== undefined ? `/${estimated ? "~" : ""}${total}` : "";
      process.stdout.write(`\r${phase}: ${done}${of}${kept !== undefined ? ` (kept ${kept})` : ""}…`);
    },
  });
  console.log();
  const mb = (b: number) => `${(b / 1e6).toFixed(1)} MB`;
  const { images } = result;
  console.log(`Quest guide images: ${images.files} (${mb(images.bytes)}) in the copy; downloaded ${images.downloaded} (${mb(images.downloadedBytes)}) this time.`);
  if (result.guidesWithoutSteps.length) console.log(`Quick guides with no steps found (their steps.json is empty): ${result.guidesWithoutSteps.join(", ")}`);

  if (result.mode === "incremental") {
    const how = result.compared ? " (compared every page: the copy was too old for recent changes)" : "";
    console.log(`Updated ${result.fetched} changed page${result.fetched === 1 ? "" : "s"}${how}. Mirror now has ${result.pages} pages.`);
    return;
  }
  console.log(`Mirrored ${result.pages} pages into ${WIKI_DIR}:`);
  const counts = folderCounts((await readIndex())?.pages ?? []);
  const holds = { ...PARENT_FOLDERS, ...FOLDERS };
  for (const folder of Object.keys(holds).sort()) {
    console.log(`  ${folder.padEnd(28)} ${String(counts.get(folder) ?? 0).padStart(5)}  ${holds[folder]}`);
  }
}

main().catch((err) => {
  console.error(err instanceof Error ? err.message : err);
  process.exit(1);
});
