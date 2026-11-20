/**
 * Builds the parity harness's fixture data folder: a small wiki copy (the same fake wiki the
 * backend's own sync test and golden-dump tool use, backend/src/wiki/fixtures.ts) plus a few
 * chats, plans and tracked quests, written in the exact on-disk shapes
 * backend/src/{chats,plans,quests,settings}.ts read and write.
 *
 * Run directly to build into a folder (defaults to parity/.generated/fixtures/base):
 *   backend/node_modules/.bin/tsx parity/fixtures/build.ts [outDir]
 * Or import buildFixture() to build into a run's own copy before each parity run (see runner.ts).
 *
 * Every id and timestamp here is fixed (not random), so the fixture — and the request list in
 * parity/requests.ts that reads it — stays the same from one build to the next.
 */
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { TS_BACKEND_DIR } from "../lib/paths.js";

const here = path.dirname(fileURLToPath(import.meta.url));
export const PARITY_ROOT = path.resolve(here, "..");
// This repo's own backend/ was deleted (#95); the TS source now comes from a separate checkout
// (TS_BACKEND_DIR, see lib/paths.ts) with that file still in it.
export const BACKEND_SRC = path.join(TS_BACKEND_DIR, "backend/src");
export const DEFAULT_FIXTURE_DIR = path.join(PARITY_ROOT, ".generated", "fixtures", "base");

// --- Fixed ids, so the request list can refer to them without reading anything back -----------

export const FIXTURE_USERNAME = "Parity Tester";
export const FIXTURE_QUEST = "DS1"; // Resolves to "Dragon Slayer I" in the fake wiki.
export const FIXTURE_QUEST_TITLE = "Dragon Slayer I";
export const FIXTURE_SECOND_QUEST = "Rune Mysteries";
export const FIXTURE_CHAT_ID = "11111111-1111-4111-8111-111111111111";
export const FIXTURE_EMPTY_CHAT_ID = "22222222-2222-4222-8222-222222222222";
export const FIXTURE_PLAN_ID = "33333333-3333-4333-8333-333333333333";
const FIXED_TIME = "2026-01-01T00:00:00.000Z";

/** Builds the wiki copy half of the fixture: markdown files, index.json and wiki.db, under `<dir>/wiki`. */
async function buildWikiCopy(dir: string): Promise<void> {
  // DATA_DIR must be set, and the wiki modules imported, before config.ts (which reads DATA_DIR
  // once at import time) is pulled in by any of them — the same ordering backend/src/wiki/test.ts
  // uses for the same reason.
  process.env.DATA_DIR = dir;
  const { FakeWiki, installFakeFetch, loadFixtureWiki } = await import(
    pathToFileURL(path.join(BACKEND_SRC, "wiki/fixtures.js")).href
  );
  const { syncWiki } = await import(pathToFileURL(path.join(BACKEND_SRC, "wiki/sync.js")).href);

  // installFakeFetch replaces globalThis.fetch for the whole process, which the runner (this
  // script may be imported into, not just run standalone) also uses to talk to the real backends
  // it starts — so put the real one back as soon as the sync that needs the fake one is done.
  const realFetch = globalThis.fetch;
  const wiki = new FakeWiki();
  installFakeFetch(wiki);
  loadFixtureWiki(wiki);
  try {
    const result = await syncWiki({ full: true });
    console.log(`  wiki copy: ${result.pages} pages synced into ${path.join(dir, "wiki")}`);
  } finally {
    globalThis.fetch = realFetch;
  }
}

/** Writes a file as the backend does: pretty JSON, no trailing newline oddities to chase in diffs. */
async function writeJson(file: string, value: unknown): Promise<void> {
  await mkdir(path.dirname(file), { recursive: true });
  await writeFile(file, JSON.stringify(value, null, 2));
}

/** The chats, plans, quest-tracking and settings half of the fixture — hand-written to the shapes in chats.ts, plans.ts, quests.ts and settings.ts. */
async function buildAppData(dir: string): Promise<void> {
  // settings.json (settings.ts's Settings type).
  await writeJson(path.join(dir, "settings.json"), {
    claudeCodeModel: "claude-sonnet-5-5",
    anthropicModel: "claude-sonnet-5-5",
    freeToPlay: false,
  });

  // chats/*.json (chats.ts's Chat type). One with a couple of turns, one empty.
  await writeJson(path.join(dir, "chats", `${FIXTURE_CHAT_ID}.json`), {
    id: FIXTURE_CHAT_ID,
    title: "Getting started",
    username: FIXTURE_USERNAME,
    provider: "anthropic-api",
    createdAt: FIXED_TIME,
    updatedAt: FIXED_TIME,
    messages: [
      { role: "user", content: "What should I do first?", createdAt: FIXED_TIME },
      { role: "assistant", content: "Start with Dragon Slayer I.", createdAt: FIXED_TIME },
    ],
  });
  await writeJson(path.join(dir, "chats", `${FIXTURE_EMPTY_CHAT_ID}.json`), {
    id: FIXTURE_EMPTY_CHAT_ID,
    title: "New chat",
    createdAt: FIXED_TIME,
    updatedAt: FIXED_TIME,
    messages: [],
  });

  // plans/*.json (plans.ts's Plan type).
  await writeJson(path.join(dir, "plans", `${FIXTURE_PLAN_ID}.json`), {
    id: FIXTURE_PLAN_ID,
    title: "Towards Dragon Slayer I",
    goal: "Dragon Slayer I",
    username: FIXTURE_USERNAME,
    createdAt: FIXED_TIME,
    updatedAt: FIXED_TIME,
    steps: [
      { id: "rm", text: "Complete Rune Mysteries", check: { type: "quest", quest: "Rune Mysteries" }, done: false },
      { id: "ds1", text: "Complete Dragon Slayer I", check: { type: "quest", quest: "DS1" }, done: false, dependsOn: ["rm"] },
    ],
    seenAutoDone: [],
  });

  // quest-tracking/*.json (quests.ts's QuestTracking type), filed the way trackingFile() slugs usernames.
  const slug = FIXTURE_USERNAME.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
  await writeJson(path.join(dir, "quest-tracking", `${slug}.json`), {
    username: FIXTURE_USERNAME,
    tracked: [{ quest: FIXTURE_QUEST_TITLE, addedAt: FIXED_TIME }],
    groups: [],
    quests: { [FIXTURE_QUEST_TITLE]: { done: ["1"], startedAt: FIXED_TIME, updatedAt: FIXED_TIME } },
  });
}

export async function buildFixture(dir: string): Promise<void> {
  console.log(`Building fixture data in ${dir}`);
  await mkdir(dir, { recursive: true });
  await buildWikiCopy(dir);
  await buildAppData(dir);
}

// Run directly: `tsx parity/fixtures/build.ts [outDir]`.
if (import.meta.url === `file://${process.argv[1]}`) {
  const outDir = process.argv[2] ? path.resolve(process.argv[2]) : DEFAULT_FIXTURE_DIR;
  await buildFixture(outDir);
  console.log("Done.");
}
