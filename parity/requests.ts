/**
 * The request list the parity runner sends to both backends: every GET route in
 * backend/src/index.ts / frontend/src/api.ts, plus a few writes (settings, tracking a quest,
 * ticking steps, creating a group, renaming and deleting a chat). Each step runs against backend A
 * and backend B with its own context (so a backend's own generated ids, like a new chat's or
 * group's, are used in later steps against that same backend); the runner then normalises and
 * diffs the two JSON responses (see parity/lib/compare.ts).
 */
import { FIXTURE_CHAT_ID, FIXTURE_EMPTY_CHAT_ID, FIXTURE_PLAN_ID, FIXTURE_QUEST, FIXTURE_SECOND_QUEST, FIXTURE_USERNAME } from "./fixtures/build.js";

/** Per-backend state captured from one step's response, for a later step's path or body to use. */
export interface StepContext {
  newChatId?: string;
  newGroupId?: string;
}

export interface RequestStep {
  name: string;
  method: "GET" | "POST" | "PATCH" | "PUT" | "DELETE";
  path: string | ((ctx: StepContext) => string);
  body?: unknown | ((ctx: StepContext) => unknown);
  /** Response body bytes, not JSON (an image route). Compared by length + a cheap checksum, not deep-equal. */
  binary?: boolean;
  /** Pulls something out of this step's own JSON response into this backend's context, for later steps. */
  capture?: (ctx: StepContext, json: unknown) => void;
  /** Not sent at all; recorded in the report as a reminder of what parity still doesn't cover. */
  skip?: string;
}

const u = encodeURIComponent(FIXTURE_USERNAME);
const q = encodeURIComponent(FIXTURE_QUEST);

export const REQUESTS: RequestStep[] = [
  // --- Providers, settings ---------------------------------------------------------------------
  { name: "GET /api/providers", method: "GET", path: "/api/providers" },
  { name: "GET /api/settings", method: "GET", path: "/api/settings" },
  { name: "PATCH /api/settings (write)", method: "PATCH", path: "/api/settings", body: { freeToPlay: true } },
  { name: "GET /api/settings (after patch)", method: "GET", path: "/api/settings" },
  { name: "PATCH /api/settings (revert)", method: "PATCH", path: "/api/settings", body: { freeToPlay: false } },

  // --- The local wiki copy and its graph views --------------------------------------------------
  { name: "GET /api/wiki", method: "GET", path: "/api/wiki" },
  {
    name: "POST /api/wiki/sync",
    method: "POST", path: "/api/wiki/sync", body: {},
    // TODO: once wiki/api.ts's base URL is also recorded (not just hiscores/wikisync/prices), run
    // a real incremental sync here with the live wiki mocked, and compare the resulting index.json
    // and wiki.db between the two copies — see wiki/test.ts's own comparison for how.
    skip: "needs the live wiki API recorded too; both backends already share the same fixture wiki copy",
  },
  { name: "GET /api/wiki/graph", method: "GET", path: "/api/wiki/graph?focus=Dragon%20Slayer%20I&depth=1" },
  { name: "GET /api/wiki/quest-tree", method: "GET", path: "/api/wiki/quest-tree?focus=Dragon%20Slayer%20I" },
  { name: "GET /api/wiki/search", method: "GET", path: "/api/wiki/search?q=dragon" },
  { name: "GET /api/wiki/map", method: "GET", path: "/api/wiki/map" },
  { name: "GET /api/wiki/links-between", method: "GET", path: "/api/wiki/links-between?from=Dragon%20Slayer%20I&to=Rune%20Mysteries&kinds=requires" },
  { name: "GET /api/wiki/hubs", method: "GET", path: "/api/wiki/hubs?folder=quests&limit=10" },

  // --- Player lookups (Hiscores + WikiSync, replayed from parity/fixtures/recorded) -------------
  { name: "GET /api/player/:username (found)", method: "GET", path: "/api/player/Lynx%20Titan" },
  { name: "GET /api/player/:username (not found)", method: "GET", path: `/api/player/${encodeURIComponent("No Such Player")}` },
  {
    name: "GET /api/player/:username/quests/live",
    method: "GET", path: `/api/player/${u}/quests/live`,
    skip: "a server-sent-events stream, not a single request/response; TODO: open it, assert it connects, then close it",
  },

  // --- Quest guides -------------------------------------------------------------------------------
  { name: "GET /api/quest-guides", method: "GET", path: "/api/quest-guides" },
  { name: "GET /api/quest-guide/:quest", method: "GET", path: `/api/quest-guide/${q}` },
  { name: "GET /api/quest-guide/:quest (with username)", method: "GET", path: `/api/quest-guide/${q}?username=${u}` },
  { name: "GET /api/quest-guide/:quest/requirements", method: "GET", path: `/api/quest-guide/${q}/requirements` },
  { name: "GET /api/quest-guide/:quest/prices", method: "GET", path: `/api/quest-guide/${q}/prices` },
  { name: "GET /api/quest-guide/:quest/images/:file", method: "GET", path: `/api/quest-guide/${q}/images/${encodeURIComponent("Melzar's Maze map.png")}`, binary: true },

  // --- Quest tracking: reads, then a few writes ---------------------------------------------------
  { name: "GET /api/quests/:username", method: "GET", path: `/api/quests/${u}` },
  { name: "GET /api/quests/:username/readiness", method: "GET", path: `/api/quests/${u}/readiness` },
  {
    name: "GET /api/quests/:username/live",
    method: "GET", path: `/api/quests/${u}/live`,
    skip: "a server-sent-events stream, not a single request/response; TODO: open it, assert it connects, then close it",
  },
  // Track a second quest (the fixture already tracks Dragon Slayer I; see parity/fixtures/build.ts).
  { name: "PUT /api/quests/:username/tracked (track a quest)", method: "PUT", path: `/api/quests/${u}/tracked`, body: { quest: FIXTURE_SECOND_QUEST } },
  { name: "POST /api/quests/:username/steps (tick a step)", method: "POST", path: `/api/quests/${u}/steps`, body: { quest: FIXTURE_SECOND_QUEST, steps: ["1"], done: true } },
  {
    name: "POST /api/quests/:username/groups (create a group)",
    method: "POST", path: `/api/quests/${u}/groups`,
    body: { name: "Parity group", quests: [FIXTURE_SECOND_QUEST] },
    capture: (ctx, json) => {
      const groups = (json as { groups?: { id: string; name: string }[] }).groups ?? [];
      ctx.newGroupId = groups.find((g) => g.name === "Parity group")?.id;
    },
  },
  { name: "PATCH /api/quests/:username/groups/:id (rename)", method: "PATCH", path: (ctx) => `/api/quests/${u}/groups/${ctx.newGroupId}`, body: { name: "Parity group (renamed)" } },
  { name: "POST /api/quests/:username/tracked/:quest/move", method: "POST", path: `/api/quests/${u}/tracked/${encodeURIComponent(FIXTURE_SECOND_QUEST)}/move`, body: { by: -1 } },
  { name: "GET /api/quests/:username (after writes)", method: "GET", path: `/api/quests/${u}` },
  { name: "DELETE /api/quests/:username/groups/:id", method: "DELETE", path: (ctx) => `/api/quests/${u}/groups/${ctx.newGroupId}` },
  { name: "DELETE /api/quests/:username/tracked/:quest", method: "DELETE", path: `/api/quests/${u}/tracked/${encodeURIComponent(FIXTURE_SECOND_QUEST)}` },

  // --- Chats: list, create, rename, delete --------------------------------------------------------
  { name: "GET /api/chats", method: "GET", path: "/api/chats" },
  { name: "GET /api/chats/:id", method: "GET", path: `/api/chats/${FIXTURE_CHAT_ID}` },
  {
    name: "POST /api/chats (create)", method: "POST", path: "/api/chats", body: { username: FIXTURE_USERNAME },
    capture: (ctx, json) => { ctx.newChatId = (json as { id: string }).id; },
  },
  { name: "PATCH /api/chats/:id (rename)", method: "PATCH", path: (ctx) => `/api/chats/${ctx.newChatId}`, body: { title: "Renamed by parity" } },
  { name: "DELETE /api/chats/:id", method: "DELETE", path: (ctx) => `/api/chats/${ctx.newChatId}` },
  { name: "DELETE /api/chats/:id (the fixture's empty chat)", method: "DELETE", path: `/api/chats/${FIXTURE_EMPTY_CHAT_ID}` },
  {
    name: "POST /api/chats/:id/messages",
    method: "POST", path: `/api/chats/${FIXTURE_CHAT_ID}/messages`, body: { provider: "anthropic-api", content: "hello" },
    // TODO: once a provider can be driven offline (a recorded/replayed Anthropic API response, or a
    // trivial fake provider that echoes tool calls), send a real message here and diff the saved
    // chat's messages (normalising steps[].detail and any timing) between the two backends.
    skip: "needs an LLM provider; not run without one",
  },

  // --- Plans: read, edit a step, bulk-edit, track its quests, mark seen, delete -------------------
  { name: "GET /api/plans", method: "GET", path: "/api/plans" },
  { name: "GET /api/plans/:id", method: "GET", path: `/api/plans/${FIXTURE_PLAN_ID}` },
  { name: "PATCH /api/plans/:id/steps/:stepId", method: "PATCH", path: `/api/plans/${FIXTURE_PLAN_ID}/steps/rm`, body: { done: true } },
  { name: "POST /api/plans/:id/edit", method: "POST", path: `/api/plans/${FIXTURE_PLAN_ID}/edit`, body: { add: [{ text: "A step added by parity" }] } },
  { name: "POST /api/plans/:id/track-quests", method: "POST", path: `/api/plans/${FIXTURE_PLAN_ID}/track-quests` },
  { name: "POST /api/plans/:id/seen", method: "POST", path: `/api/plans/${FIXTURE_PLAN_ID}/seen`, body: { steps: ["rm"] } },
  { name: "PATCH /api/plans/:id/steps/:stepId (revert)", method: "PATCH", path: `/api/plans/${FIXTURE_PLAN_ID}/steps/rm`, body: { done: false } },
  { name: "GET /api/plans/:id (after edits)", method: "GET", path: `/api/plans/${FIXTURE_PLAN_ID}` },
];
