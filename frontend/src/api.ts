export type ProviderId = "claude-code" | "anthropic-api" | "ollama";

export interface ProviderInfo { id: ProviderId; label: string; ready: boolean; detail: string }

export interface QuestLists { completed: string[]; inProgress: string[]; notStarted: string[] }

/** One snapshot from the Quest State Exporter plugin, pushed as the player progresses. */
export interface QuestExport { timestamp: string; questPoints: number; quests: QuestLists }

export interface Player {
  username: string;
  levels: Record<string, number>;
  combatLevel: number;
  totalLevel: number;
  sources: {
    hiscores: boolean;
    wikisync: boolean;
    wikisyncUpdated?: string;
    /** The Quest State Exporter RuneLite plugin's file was found on the server's machine. */
    questExport: boolean;
    questExportUpdated?: string;
    /** Where the quest lists came from: whichever source saw the game last. */
    quests: "quest-state-exporter" | "wikisync" | null;
  };
  quests: QuestLists | null;
  /** Completed diary tiers by area, e.g. { Varrock: ["Easy"] }; null without WikiSync. */
  diaries?: Record<string, string[]> | null;
}

export interface ChatTurn { role: "user" | "assistant"; content: string }
export interface Source { title: string; url: string }
export interface ToolStep { name: string; label: string; detail?: string; sources: Source[]; ok: boolean; plan?: { id: string; title: string } }
export interface Message extends ChatTurn { steps?: ToolStep[]; error?: boolean; createdAt?: string }
export interface ChatSummary {
  id: string;
  title: string;
  username?: string;
  provider?: ProviderId;
  createdAt: string;
  updatedAt: string;
}
export interface Chat extends ChatSummary { messages: Message[] }

export type PlanCheck =
  | { type: "skill"; skill: string; level: number }
  | { type: "quest"; quest: string }
  | { type: "diary"; area: string; tier: string }
  | { type: "combat"; level: number }
  | { type: "quest_points"; points: number };

export interface PlanStep {
  id: string;
  text: string;
  notes?: string;
  /** Skill steps: the suggested training method. */
  method?: string;
  /** Unchecked steps: the heading they're listed under. */
  group?: string;
  sources?: Source[];
  check?: PlanCheck;
  done: boolean;
  dependsOn?: string[];
  checkStatus?: "met" | "unmet" | "unknown";
  checkNote?: string;
  autoDone: boolean;
  blockedBy: string[];
  /** Skill, combat and quest point checks: the account's value and the step's target. */
  current?: number;
  target?: number;
  questStatus?: "completed" | "in_progress" | "not_started";
}

/** A hand edit to a plan: the same shape the model's update_plan takes. */
export interface PlanEdit {
  add?: { text: string; notes?: string; method?: string; group?: string; after?: string }[];
  edit?: { id: string; text?: string; notes?: string | null; method?: string | null; group?: string | null; done?: boolean }[];
  remove?: string[];
  /** Every step id in the new order. */
  order?: string[];
}

export interface PlanSummary {
  id: string;
  title: string;
  username?: string;
  chatId?: string;
  createdAt: string;
  updatedAt: string;
  progress: { done: number; total: number };
  account: { found: boolean; wikisync: boolean; error?: string; checkedAt?: string; syncedAt?: string } | null;
  newAutoDone: { id: string; text: string }[];
}

export interface Plan extends PlanSummary {
  goal: string;
  steps: PlanStep[];
  seenAutoDone: string[];
}

export interface ModelOption { id: string; label: string }
export interface ModelSettings { claudeCodeModel: string; anthropicModel: string }
/** What the settings dialog saves (PATCH /api/settings). */
export interface SavedSettings extends ModelSettings { freeToPlay: boolean }
export interface Settings extends SavedSettings {
  options: { claudeCode: ModelOption[]; anthropic: ModelOption[] };
}

export interface WikiStatus {
  available: boolean;
  syncedAt?: string;
  pages?: number;
  /** Too old for the wiki's recent changes: a sync compares every page's revision instead. */
  stale: boolean;
  /** No database, or one from an older app version: the next sync downloads everything. */
  needsDatabase: boolean;
  /** An interrupted download that the next sync carries on from. */
  partial?: { startedAt: string; seen: number; kept: number };
  outdated: number;
  created: number;
  checkedAt?: string;
  checkError?: string;
  running: WikiSyncRun | null;
  last: { ok: boolean; message: string; finishedAt: string } | null;
}

export interface WikiSyncRun {
  mode: "full" | "incremental";
  phase: string;
  done: number;
  total?: number;
  /** The total is the wiki's rough page count. */
  estimated?: boolean;
  resumedFrom?: number;
  kept?: number;
  startedAt: string;
  /** A full resync was asked for. */
  full: boolean;
}

export type EdgeKind = "requires" | "alternative" | "location" | "drops" | "mentions";

export interface GraphNode {
  id: string;
  folder: string;
  summary: string | null;
  url: string;
  members: boolean | null;
  /** Quest tree only: levels needed to start. */
  reqs?: { type: string; name: string; level: number }[];
  /** Quest tree only: quest points it rewards. */
  questPoints?: number;
  /** Quest tree only: its quest series and place in it. */
  series?: { name: string; order: number | null } | null;
}
export interface GraphEdge { source: string; target: string; kind: EdgeKind; label?: string }
export interface Subgraph {
  focus: string | null;
  nodes: GraphNode[];
  edges: GraphEdge[];
  truncated: boolean;
  limit: number;
  /** Quest tree only: quest points rewarded by every quest. */
  questPoints?: Record<string, number>;
}
export interface WikiMap {
  folders: { folder: string; pages: number }[];
  connections: { source: string; target: string; kind: EdgeKind; count: number }[];
}
export interface GraphQuery { focus: string; depth: number; kinds: EdgeKind[]; folders: string[]; limit: number }

/** A quick guide's step, from the wiki copy's steps.json, with its pages sorted and its location looked up. */
export interface QuestStep {
  id: string;
  text: string;
  links: string[];
  /** Dialogue options in order; key is what to press ("✓" accepts the quest, "~" is any option). */
  chat: { key: string; text: string }[];
  images: { file: string; path: string; caption: string }[];
  details: string[];
  done: boolean;
  npcs: string[];
  items: string[];
  location?: { title: string; x: number; y: number; plane: number; mapId?: number };
}

export interface QuestStage {
  heading: string;
  path: string;
  itemsRequired: string[];
  recommended: string[];
  notes: string[];
  images: { file: string; path: string; caption: string }[];
  steps: QuestStep[];
}

export interface QuestGuide {
  quest: string;
  guide: string;
  url: string;
  questUrl?: string;
  /** The quest page's Details section, as markdown. */
  details?: string;
  questDetails?: QuestDetails;
  /** The steps are the quest page's walkthrough, a paragraph each: there's no quick guide. */
  fromWalkthrough?: boolean;
  stages: QuestStage[];
  total: number;
}

export type QuestStatus = "completed" | "in progress" | "not started";

export interface TrackedQuest {
  quest: string;
  /** The group it's in, by id. */
  group?: string;
  /** The plan that added it, and its step for the quest. */
  plan?: { id: string; step: string };
  addedAt: string;
  done: number;
  total: number;
  /** The first step not ticked off; null once every step is. */
  current: { id: string; text: string; location?: QuestStep["location"] } | null;
  status: QuestStatus | null;
  /** Every step ticked, or completed in game. */
  finished: boolean;
  /** The title of the plan that added it. */
  planTitle?: string;
}

export interface QuestGroup {
  id: string;
  name: string;
  /** The group this is a sub-group of. */
  parent?: string;
  /** What the account needs before the group opens. */
  conditions?: PlanCheck[];
  /** The plan it was made from. */
  plan?: string;
  /** waiting: a condition isn't met yet. done: every quest in it is finished. */
  state: "open" | "waiting" | "done";
  /** Unmet conditions in words, e.g. "60 Attack (52)": the level needed, then the current one. */
  waitingFor: string[];
}

/** What a docked chat is about. */
export type ChatTarget = { quest: string } | { group: string };

/** A requirement a quest has that the account doesn't meet yet. */
export interface QuestBlocker {
  label: string;
  have?: number;
  boostable?: boolean;
}

/** What the account can do across the quests: what holds each tracked quest back, quests it could start, and levels worth training. */
export interface QuestReadiness {
  tracked: Record<string, QuestBlocker[]>;
  ready: string[];
  gaps: { skill: string; have: number; need: number; boostable: boolean; quests: { quest: string; level: number }[] }[];
}

export interface QuestRequirement {
  check: PlanCheck;
  label: string;
  status: "met" | "unmet" | "unknown";
  have?: number;
  boostable?: boolean;
  /** Prerequisite quests: the wiki copy has a guide for it. */
  hasGuide?: boolean;
}

export interface PricedItem {
  text: string;
  item: string;
  quantity: number;
  price: number;
}

export interface QuestPrices {
  stages: { heading: string; items: PricedItem[]; total: number }[];
  total: number;
  /** The quest page's items to bring, and their total. */
  items?: PricedItem[];
  itemsTotal?: number;
}

/** One line of a quest page's items, recommended or kills. */
export interface DetailItem {
  text: string;
  links: string[];
  /** Picked up during the quest rather than brought. */
  obtained?: boolean;
}

/** Where a quest starts and what to bring, from its wiki page. */
export interface QuestDetails {
  quest: string;
  start?: { text: string; links: string[]; map?: { x: number; y: number; plane: number } };
  items: DetailItem[];
  recommended: DetailItem[];
  kills: DetailItem[];
}

/** The player's tracked quests and groups, and quests they've started in game without tracking. */
export interface TrackingOverview {
  username: string;
  quests: TrackedQuest[];
  groups: QuestGroup[];
  inGame: string[];
  questData: Player["sources"]["quests"];
}

/** An API error, with the server's code when it gave one (e.g. "no-db"). */
export class ApiError extends Error {
  constructor(message: string, readonly status: number, readonly code?: string) {
    super(message);
  }
}

async function request<T>(url: string, init?: RequestInit): Promise<T> {
  const res = await fetch(url, init);
  const body = res.status === 204 ? {} : await res.json().catch(() => ({}));
  if (!res.ok) throw new ApiError(body.error ?? `Request failed (${res.status})`, res.status, body.code);
  return body as T;
}

const qs = (params: Record<string, string | number>) => new URLSearchParams(Object.entries(params).map(([k, v]) => [k, String(v)])).toString();

/** A player's quest tracking url. */
const quests = (username: string, rest?: string) => `/api/quests/${encodeURIComponent(username)}${rest ? `/${rest}` : ""}`;

/** What the desktop app can do outside the page (#100): its App settings window, and files and folders on this computer. */
export type DesktopAction = "app-settings" | "open-settings-file" | "open-data-folder" | "open-log" | "open-in-browser";

export const api = {
  /** The desktop app's actions, or null when the planner isn't running inside it (run from source, or in a browser). */
  desktop: () => request<{ actions: DesktopAction[] }>("/api/desktop").then((d) => d.actions, () => null),
  desktopAction: (action: DesktopAction) => request<void>(`/api/desktop/${action}`, json("POST", {})),
  providers: () => request<{ default: ProviderId; providers: ProviderInfo[] }>("/api/providers"),
  settings: () => request<Settings>("/api/settings"),
  updateSettings: (patch: Partial<SavedSettings>) => request<Settings>("/api/settings", json("PATCH", patch)),
  player: (name: string) => request<Player>(`/api/player/${encodeURIComponent(name)}`),
  /** Where the wiki's world map tiles are this week, for the in-app map. */
  worldMap: () => request<{ tiles: string }>("/api/world-map"),
  /** Calls onUpdate each time the account's Quest State Exporter file changes; returns a function that stops listening. */
  liveQuests: (name: string, onUpdate: (exp: QuestExport) => void) => {
    const source = new EventSource(`/api/player/${encodeURIComponent(name)}/quests/live`);
    source.onmessage = (e) => onUpdate(JSON.parse(e.data) as QuestExport);
    return () => source.close();
  },
  chats: () => request<ChatSummary[]>("/api/chats"),
  chat: (id: string) => request<Chat>(`/api/chats/${id}`),
  createChat: (username?: string) => request<Chat>("/api/chats", json("POST", { username })),
  renameChat: (id: string, title: string) => request<Chat>(`/api/chats/${id}`, json("PATCH", { title })),
  deleteChat: (id: string) => request<unknown>(`/api/chats/${id}`, { method: "DELETE" }),
  plans: () => request<PlanSummary[]>("/api/plans"),
  plan: (id: string) => request<Plan>(`/api/plans/${id}`),
  updatePlan: (id: string, patch: { title?: string; username?: string }) => request<Plan>(`/api/plans/${id}`, json("PATCH", patch)),
  tickStep: (id: string, stepId: string, done: boolean) => request<Plan>(`/api/plans/${id}/steps/${encodeURIComponent(stepId)}`, json("PATCH", { done })),
  editPlan: (id: string, edit: PlanEdit) => request<Plan & { warnings: string[] }>(`/api/plans/${id}/edit`, json("POST", edit)),
  markPlanSeen:(id: string, steps: string[]) => request<unknown>(`/api/plans/${id}/seen`, json("POST", { steps })),
  /** Tracks the plan's quests in the quest guide, as a group named after it with a sub-group per stage. */
  trackPlanQuests: (id: string) =>
    request<{ group: { id: string; name: string }; stages: { name: string; conditions: string[]; quests: string[] }[]; skipped: { quest: string; reason: string }[] }>(
      `/api/plans/${id}/track-quests`, { method: "POST" }),
  deletePlan: (id: string) => request<unknown>(`/api/plans/${id}`, { method: "DELETE" }),
  /** With a username, ticked as far as that player has got. */
  questGuide: (quest: string, username?: string) =>
    request<QuestGuide & { tracked?: boolean }>(`/api/quest-guide/${encodeURIComponent(quest)}${username ? `?${qs({ username })}` : ""}`),
  questImage: (quest: string, path: string) => `/api/quest-guide/${encodeURIComponent(quest)}/images/${encodeURIComponent(path.replace(/^images\//, ""))}`,
  /** Quests the wiki copy has a quick guide for. */
  questGuides: () => request<string[]>("/api/quest-guides"),
  /** Calls onUpdate with the overview after every change to the player's tracking (the guide, the AI, a plan); returns a function that stops listening. */
  liveTracking: (username: string, onUpdate: (overview: TrackingOverview) => void) => {
    const source = new EventSource(quests(username, "live"));
    source.onmessage = (e) => onUpdate(JSON.parse(e.data) as TrackingOverview);
    return () => source.close();
  },
  /** The chat kept beside a quest's guide or a group, made the first time. */
  questChat: (username: string, target: ChatTarget) => request<{ chatId: string }>(quests(username, "chat"), json("POST", target)),
  questRequirements: (quest: string, username?: string) =>
    request<QuestRequirement[]>(`/api/quest-guide/${encodeURIComponent(quest)}/requirements${username ? `?${qs({ username })}` : ""}`),
  questPrices: (quest: string) => request<QuestPrices>(`/api/quest-guide/${encodeURIComponent(quest)}/prices`),
  questTracking: (username: string) => request<TrackingOverview>(quests(username)),
  questReadiness: (username: string) => request<QuestReadiness>(`${quests(username)}/readiness`),
  trackQuest: (username: string, quest: string, opts: { group?: string | null; before?: string } = {}) =>
    request<TrackingOverview>(quests(username, "tracked"), json("PUT", { quest, ...opts })),
  untrackQuest: (username: string, quest: string) => request<TrackingOverview>(quests(username, `tracked/${encodeURIComponent(quest)}`), { method: "DELETE" }),
  moveTrackedQuest: (username: string, quest: string, by: -1 | 1) =>
    request<TrackingOverview>(quests(username, `tracked/${encodeURIComponent(quest)}/move`), json("POST", { by })),
  tickQuestSteps: (username: string, quest: string, steps: string[], done: boolean) =>
    request<TrackingOverview>(quests(username, "steps"), json("POST", { quest, steps, done })),
  createQuestGroup: (username: string, group: { name: string; parent?: string; conditions?: PlanCheck[]; quests?: string[] }) =>
    request<TrackingOverview>(quests(username, "groups"), json("POST", group)),
  updateQuestGroup: (username: string, id: string, change: { name?: string; conditions?: PlanCheck[] | null }) =>
    request<TrackingOverview>(quests(username, `groups/${id}`), json("PATCH", change)),
  removeQuestGroup: (username: string, id: string, untrack = false) =>
    request<TrackingOverview>(quests(username, `groups/${id}${untrack ? "?untrack=1" : ""}`), { method: "DELETE" }),
  moveQuestGroup: (username: string, id: string, by: -1 | 1) => request<TrackingOverview>(quests(username, `groups/${id}/move`), json("POST", { by })),
  wiki: () => request<WikiStatus>("/api/wiki"),
  syncWiki: (full = false) => request<WikiStatus>("/api/wiki/sync", json("POST", { full })),
  send: sendMessage,
  graph: (q: GraphQuery) =>
    request<Subgraph>(`/api/wiki/graph?${qs({ focus: q.focus, depth: q.depth, kinds: q.kinds.join(","), folders: q.folders.join(","), limit: q.limit })}`),
  questTree: (focus?: string) => request<Subgraph>(`/api/wiki/quest-tree${focus ? `?${qs({ focus })}` : ""}`),
  searchWiki: (q: string) => request<{ title: string; folder: string; via?: string }[]>(`/api/wiki/search?${qs({ q })}`),
  wikiMap: () => request<WikiMap>("/api/wiki/map"),
  hubs: (folder: string, limit = 60) => request<(GraphNode & { inbound: number })[]>(`/api/wiki/hubs?${qs({ folder, limit })}`),
  linksBetween: (from: string, to: string, kinds: EdgeKind[], limit = 12) =>
    request<GraphEdge[]>(`/api/wiki/links-between?${qs({ from, to, kinds: kinds.join(","), limit })}`),
};

export type LiveEvent =
  | { type: "step"; step: ToolStep }
  | { type: "text"; delta: string }
  | { type: "turn" };

/** Sends a message and calls onEvent as the reply is written; resolves with the saved chat. */
async function sendMessage(
  id: string,
  provider: ProviderId,
  content: string,
  username: string | undefined,
  onEvent: (event: LiveEvent) => void,
  /** Sent from the chat beside a quest's guide or a group, so the model knows what's open. */
  target?: ChatTarget,
): Promise<Chat> {
  const res = await fetch(`/api/chats/${id}/messages`, json("POST", { provider, content, username, ...target }));
  if (!res.ok || !res.body) {
    const body = await res.json().catch(() => ({}));
    throw new Error(body.error ?? `Request failed (${res.status})`);
  }

  const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
  let buffer = "";
  for (;;) {
    const { value, done } = await reader.read();
    if (done) break;
    buffer += value;
    const lines = buffer.split("\n");
    buffer = lines.pop() ?? "";
    for (const line of lines) {
      if (!line.trim()) continue;
      const event = JSON.parse(line) as LiveEvent | { type: "done"; chat: Chat };
      if (event.type === "done") return event.chat;
      onEvent(event);
    }
  }
  throw new Error("The connection closed before the reply finished. Reopen the chat to see if it was saved.");
}

function json(method: string, body: unknown): RequestInit {
  return { method, headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) };
}
