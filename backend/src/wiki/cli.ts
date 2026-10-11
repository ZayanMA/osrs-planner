/**
 * Syncs the local wiki mirror from the command line:
 *
 *   npm run wiki:sync            first run downloads everything; later runs fetch only what changed
 *   npm run wiki:sync -- --full  re-download everything
 */
import { folderCounts, FOLDERS, PARENT_FOLDERS, readIndex, WIKI_DIR } from "./mirror.js";
import { syncWiki } from "./sync.js";

async function main() {
  let lastPhase = "";
  const result = await syncWiki({
    full: process.argv.includes("--full"),
    onProgress: ({ phase, done, total }) => {
      const base = phase.replace(/ \(.*\)$/, "");
      if (lastPhase && base !== lastPhase) console.log();
      lastPhase = base;
      process.stdout.write(`\r${phase}: ${done}${total !== undefined ? `/${total}` : ""}…`);
    },
  });
  console.log();

  if (result.mode === "incremental") {
    console.log(`Updated ${result.fetched} changed page${result.fetched === 1 ? "" : "s"}. Mirror now has ${result.pages} pages.`);
    return;
  }
  console.log(`Mirrored ${result.pages} pages into ${WIKI_DIR}:`);
  const counts = folderCounts((await readIndex())?.pages ?? []);
  for (const folder of [...Object.keys(PARENT_FOLDERS), ...Object.keys(FOLDERS)].sort()) {
    console.log(`  ${folder.padEnd(28)} ${counts.get(folder) ?? 0}`);
  }
}

main().catch((err) => {
  console.error(err instanceof Error ? err.message : err);
  process.exit(1);
});
