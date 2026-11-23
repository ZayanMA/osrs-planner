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
  ...STATE_REQUESTS(),
];

/**
 * The rest of the chats, plans and quest routes (#87): error answers, group conditions and moves,
 * finishing a quest (which ticks its plan steps), plan edits with checks to tidy, and a plan
 * tracked as a group with stages.
 */
function STATE_REQUESTS(): RequestStep[] {
  const lynx = encodeURIComponent("Lynx Titan");
  const plan = `/api/plans/${FIXTURE_PLAN_ID}`;
  const rm = encodeURIComponent(FIXTURE_SECOND_QUEST);
  return [
    // Guides: unknown quests and files, and requirements checked against an account with quest data.
    { name: "#87 GET /api/quest-guide/:quest (unknown)", method: "GET", path: "/api/quest-guide/No%20such%20quest" },
    { name: "#87 GET /api/quest-guide/:quest/requirements (unknown)", method: "GET", path: "/api/quest-guide/No%20such%20quest/requirements" },
    { name: "#87 GET /api/quest-guide/:quest/requirements (with username)", method: "GET", path: `/api/quest-guide/${q}/requirements?username=${lynx}` },
    { name: "#87 GET /api/quest-guide/:quest/prices (unknown)", method: "GET", path: "/api/quest-guide/No%20such%20quest/prices" },
    { name: "#87 GET /api/quest-guide/:quest/images/:file (unknown)", method: "GET", path: `/api/quest-guide/${q}/images/nope.png` },
    { name: "#87 GET /api/quest-guide/:quest (Rune Mysteries, with username)", method: "GET", path: `/api/quest-guide/${rm}?username=${u}` },
    { name: "#87 GET /api/quests/:username (account with quest data)", method: "GET", path: `/api/quests/${lynx}` },
    { name: "#87 GET /api/quests/:username/readiness (account with quest data)", method: "GET", path: `/api/quests/${lynx}/readiness` },

    // Tracking: bad bodies, unknown quests, before, groups with conditions and sub-groups.
    { name: "#87 PUT tracked (bad body)", method: "PUT", path: `/api/quests/${u}/tracked`, body: { quest: "" } },
    { name: "#87 PUT tracked (no body)", method: "PUT", path: `/api/quests/${u}/tracked` },
    { name: "#87 PUT tracked (unknown quest)", method: "PUT", path: `/api/quests/${u}/tracked`, body: { quest: "No such quest" } },
    { name: "#87 PUT tracked (before)", method: "PUT", path: `/api/quests/${u}/tracked`, body: { quest: FIXTURE_SECOND_QUEST, before: FIXTURE_QUEST } },
    { name: "#87 POST tracked/:quest/move (not tracked)", method: "POST", path: `/api/quests/${u}/tracked/Nope/move`, body: { by: 1 } },
    { name: "#87 POST tracked/:quest/move (bad by)", method: "POST", path: `/api/quests/${u}/tracked/${rm}/move`, body: { by: 2 } },
    { name: "#87 POST steps (unknown step)", method: "POST", path: `/api/quests/${u}/steps`, body: { quest: FIXTURE_QUEST, steps: ["999"], done: true } },
    { name: "#87 POST steps (bad body)", method: "POST", path: `/api/quests/${u}/steps`, body: { quest: FIXTURE_QUEST, steps: [], done: true } },
    {
      name: "#87 POST groups (with conditions)",
      method: "POST", path: `/api/quests/${u}/groups`,
      body: { name: "  Later  ", conditions: [{ type: "skill", skill: "Attack", level: 60 }, { type: "combat", level: 40 }], quests: [FIXTURE_SECOND_QUEST] },
      capture: (ctx, json) => {
        ctx.newGroupId = ((json as { groups?: { id: string; name: string }[] }).groups ?? []).find((g) => g.name === "Later")?.id;
      },
    },
    { name: "#87 POST groups (sub-group)", method: "POST", path: `/api/quests/${u}/groups`, body: { name: "Sub", parent: "Later", quests: [FIXTURE_QUEST] } },
    { name: "#87 POST groups (sub of a sub)", method: "POST", path: `/api/quests/${u}/groups`, body: { name: "Deeper", parent: "Sub", quests: [FIXTURE_QUEST] } },
    { name: "#87 POST groups (unknown parent)", method: "POST", path: `/api/quests/${u}/groups`, body: { name: "X", parent: "Nope" } },
    { name: "#87 POST groups (bad body)", method: "POST", path: `/api/quests/${u}/groups`, body: { name: "" } },
    { name: "#87 PATCH groups/:id (conditions)", method: "PATCH", path: (ctx) => `/api/quests/${u}/groups/${ctx.newGroupId}`, body: { conditions: [{ type: "quest_points", points: 10 }] } },
    { name: "#87 PATCH groups/:id (clear conditions)", method: "PATCH", path: (ctx) => `/api/quests/${u}/groups/${ctx.newGroupId}`, body: { conditions: null } },
    { name: "#87 PATCH groups/:id (bad check)", method: "PATCH", path: (ctx) => `/api/quests/${u}/groups/${ctx.newGroupId}`, body: { conditions: [{ type: "skill" }] } },
    { name: "#87 PATCH groups/:id (bad id)", method: "PATCH", path: `/api/quests/${u}/groups/${encodeURIComponent("a b")}`, body: { name: "x" } },
    { name: "#87 PATCH groups/:id (unknown)", method: "PATCH", path: `/api/quests/${u}/groups/nope`, body: { name: "x" } },
    { name: "#87 POST groups/:id/move", method: "POST", path: (ctx) => `/api/quests/${u}/groups/${ctx.newGroupId}/move`, body: { by: 1 } },
    { name: "#87 POST groups/:id/move (bad by)", method: "POST", path: (ctx) => `/api/quests/${u}/groups/${ctx.newGroupId}/move`, body: { by: 0 } },
    { name: "#87 POST chat (quest)", method: "POST", path: `/api/quests/${u}/chat`, body: { quest: FIXTURE_QUEST } },
    { name: "#87 POST chat (same quest again)", method: "POST", path: `/api/quests/${u}/chat`, body: { quest: FIXTURE_QUEST } },
    { name: "#87 POST chat (group)", method: "POST", path: `/api/quests/${u}/chat`, body: { group: "Later" } },
    { name: "#87 POST chat (unknown group)", method: "POST", path: `/api/quests/${u}/chat`, body: { group: "Nope" } },
    { name: "#87 POST chat (bad body)", method: "POST", path: `/api/quests/${u}/chat`, body: {} },
    { name: "#87 DELETE groups/:id (untrack)", method: "DELETE", path: (ctx) => `/api/quests/${u}/groups/${ctx.newGroupId}?untrack=1` },
    { name: "#87 DELETE groups/:id (bad id)", method: "DELETE", path: `/api/quests/${u}/groups/${encodeURIComponent("a b")}` },

    // Finishing a quest in the guide ticks its plan step; unticking takes it back.
    { name: "#87 POST steps (finish Rune Mysteries)", method: "POST", path: `/api/quests/${u}/steps`, body: { quest: FIXTURE_SECOND_QUEST, steps: Array.from({ length: 40 }, (_, i) => String(i + 1)), done: true } },
    { name: "#87 GET plan (after finishing a quest)", method: "GET", path: plan },
    { name: "#87 PATCH plan step (untick the quest)", method: "PATCH", path: `${plan}/steps/rm`, body: { done: false } },
    { name: "#87 GET quests (after unticking in the plan)", method: "GET", path: `/api/quests/${u}` },
    { name: "#87 PATCH plan step (tick the quest)", method: "PATCH", path: `${plan}/steps/rm`, body: { done: true } },
    { name: "#87 PATCH plan step (unknown step)", method: "PATCH", path: `${plan}/steps/nope`, body: { done: true } },
    { name: "#87 PATCH plan step (bad body)", method: "PATCH", path: `${plan}/steps/rm`, body: { done: "yes" } },

    // Chats: bad and unknown ids, bad bodies.
    { name: "#87 GET chats/:id (bad id)", method: "GET", path: "/api/chats/not-an-id" },
    { name: "#87 GET chats/:id (unknown)", method: "GET", path: "/api/chats/99999999-9999-4999-8999-999999999999" },
    { name: "#87 PATCH chats/:id (bad title)", method: "PATCH", path: `/api/chats/${FIXTURE_CHAT_ID}`, body: { title: "" } },
    { name: "#87 DELETE chats/:id (unknown)", method: "DELETE", path: "/api/chats/99999999-9999-4999-8999-999999999999" },
    { name: "#87 POST chats (no body)", method: "POST", path: "/api/chats" },
    { name: "#87 POST messages (bad body)", method: "POST", path: `/api/chats/${FIXTURE_CHAT_ID}/messages`, body: { provider: "ollama", content: "  ", username: "a name that is too long", group: 5 } },
    { name: "#87 POST messages (unknown chat)", method: "POST", path: "/api/chats/99999999-9999-4999-8999-999999999999/messages", body: { provider: "ollama", content: "hi" } },
    { name: "#87 POST messages (bad chat id)", method: "POST", path: "/api/chats/nope/messages", body: { provider: "ollama", content: "hi" } },
    { name: "#87 GET /api/chats (after)", method: "GET", path: "/api/chats" },

    // Plans: renaming, an account with quest data, edits with checks to tidy, tracking as stages.
    { name: "#87 GET plans/:id (bad id)", method: "GET", path: "/api/plans/nope" },
    { name: "#87 GET plans/:id (unknown)", method: "GET", path: "/api/plans/99999999-9999-4999-8999-999999999999" },
    { name: "#87 PATCH plans/:id (bad body)", method: "PATCH", path: plan, body: { username: "a name that is too long" } },
    { name: "#87 PATCH plans/:id (rename, Lynx Titan)", method: "PATCH", path: plan, body: { title: "  Lynx's plan  ", username: "Lynx Titan" } },
    {
      name: "#87 POST plans/:id/edit (checks to tidy)",
      method: "POST", path: `${plan}/edit`,
      body: {
        title: "Lynx's quests",
        add: [
          { id: "rc", text: "Reach 50 Runecraft", check: { type: "skill", skill: "runecrafting", level: 50 }, method: "  Abyss  ", after: "rm" },
          { id: "rc", text: "Reach 99 Attack", check: { type: "skill", skill: "Attack", level: 99 } },
          { text: "Varrock hard", check: { type: "diary", area: "Varrock achievement diary", tier: "hard" }, notes: "" },
          { text: "Bad tier", check: { type: "diary", area: "Varrock", tier: "Grandmaster" } },
          { text: "Not a skill", check: { type: "skill", skill: "Dancing", level: 5 } },
          { text: "Some QP", check: { type: "quest_points", points: 10 }, after: "nope" },
          { id: "dsalias", text: "DS1 again", check: { type: "quest", quest: "dragon slayer i" }, dependsOn: ["rc", "missing"] },
        ],
        edit: [{ id: "ds1", notes: "Bring an anti-dragon shield", group: "The kill", dependsOn: ["rm", "rc"] }, { id: "nope", text: "x" }],
        remove: ["nope"],
      },
    },
    { name: "#87 POST plans/:id/edit (order and clears)", method: "POST", path: `${plan}/edit`, body: { order: ["ds1", "rm"], edit: [{ id: "ds1", notes: null, group: "", check: null }] } },
    { name: "#87 POST plans/:id/edit (bad edit)", method: "POST", path: `${plan}/edit`, body: { add: [{ text: "x".repeat(201) }] } },
    { name: "#87 POST plans/:id/edit (bad check)", method: "POST", path: `${plan}/edit`, body: { edit: [{ id: "rm", check: { type: "combat", level: 2 } }] } },
    { name: "#87 POST plans/:id/track-quests (stages)", method: "POST", path: `${plan}/track-quests` },
    { name: "#87 GET /api/quests/Lynx Titan (after track-quests)", method: "GET", path: `/api/quests/${lynx}` },
    { name: "#87 POST plans/:id/seen (bad body)", method: "POST", path: `${plan}/seen`, body: { steps: "rm" } },
    { name: "#87 GET /api/plans (after)", method: "GET", path: "/api/plans" },
    { name: "#87 DELETE plans/:id", method: "DELETE", path: plan },
    { name: "#87 DELETE plans/:id (again)", method: "DELETE", path: plan },
    { name: "#87 POST plans/:id/track-quests (gone)", method: "POST", path: `${plan}/track-quests` },
  ];
}
