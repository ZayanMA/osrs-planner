import express from "express";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { z } from "zod";
import { config, envFile, type ProviderId } from "./config.js";
import { createChat, deleteChat, getChat, listChats, saveChat, titleFrom } from "./chats.js";
import { getPlayer } from "./osrs/player.js";
import { watchQuestExport } from "./osrs/questExport.js";
import { Check, deletePlan, editPlan, getPlan, isStepId, listPlanViews, markSeen, PlanEdit, savePlan, summarise, viewPlan } from "./plans.js";
import { providers } from "./providers/index.js";
import {
  chatFocus, createGroup, doneSteps, guideChat, onTrackingChange, questItemPrices, questReadiness, questRequirements, groupFromPlan, guideTitles, isGroupId, moveGroup, moveQuest, planStepsChanged, playerGuide, QuestError, questGuide, questImage, removeGroup, tickSteps, trackingOverview, trackQuest, untrackQuest,
  updateGroup,
} from "./quests.js";
import { getSettings, MODEL_OPTIONS, SettingsPatch, updateSettings } from "./settings.js";
import { EDGE_KINDS, hubPages, linksBetween, MAX_NODES, questTree, searchTitles, subgraph, warmWikiMap, wikiMap } from "./wiki/graph.js";
import { mirrorAvailable } from "./wiki/local.js";
import { startSync, wikiStatus } from "./wiki/service.js";

const app = express();
app.use(express.json({ limit: "1mb" }));

app.get("/api/providers", async (_req, res) => {
  const list = await Promise.all(
    Object.values(providers).map(async (p) => ({ id: p.id, label: p.label, ...(await p.status()) })),
  );
  res.json({ default: config.defaultProvider, providers: list });
});

app.get("/api/settings", async (_req, res) => {
  res.json({ ...(await getSettings()), options: MODEL_OPTIONS });
});

app.patch("/api/settings", async (req, res) => {
  const body = SettingsPatch.safeParse(req.body);
  if (!body.success) return res.status(400).json({ error: body.error.message });
  res.json({ ...(await updateSettings(body.data)), options: MODEL_OPTIONS });
});

app.get("/api/wiki", async (_req, res) => {
  res.json(await wikiStatus());
});

app.post("/api/wiki/sync", async (req, res) => {
  const body = z.object({ full: z.boolean().optional() }).safeParse(req.body ?? {});
  if (!startSync(body.success ? !!body.data.full : false)) return res.status(409).json({ error: "A wiki sync is already running." });
  res.status(202).json(await wikiStatus());
});

// The wiki map: read-only views of wiki.db. 404 with code "no-db" when there's no current database to read.
const NO_DB = { error: "There's no local wiki copy yet, or it's from an older version of the app. Download or resync it in Settings → Local wiki copy.", code: "no-db" };
const list = (s: unknown) => (typeof s === "string" && s ? s.split(",").map((x) => x.trim()).filter(Boolean) : []);

const GraphQuery = z.object({
  focus: z.string().trim().min(1).max(200),
  depth: z.coerce.number().int().min(1).max(3).default(1),
  kinds: z.string().optional().transform((s) => (s === undefined ? ["requires", "alternative", "location", "drops"] : list(s)))
    .pipe(z.array(z.enum(EDGE_KINDS))),
  folders: z.string().optional().transform(list),
  limit: z.coerce.number().int().min(1).max(MAX_NODES).default(500),
});

app.get("/api/wiki/graph", (req, res) => {
  const q = GraphQuery.safeParse(req.query);
  if (!q.success) return res.status(400).json({ error: q.error.message });
  const graph = subgraph(q.data);
  if (graph === null) return res.status(404).json(NO_DB);
  if (graph === "not-found") return res.status(404).json({ error: `No page called "${q.data.focus}" in the local wiki copy.` });
  res.json(graph);
});

app.get("/api/wiki/quest-tree", (req, res) => {
  const focus = typeof req.query.focus === "string" && req.query.focus.trim() ? req.query.focus.trim() : null;
  const graph = questTree(focus);
  if (graph === null) return res.status(404).json(NO_DB);
  if (graph === "not-found") return res.status(404).json({ error: `"${focus}" isn't a quest in the local wiki copy.` });
  res.json(graph);
});

app.get("/api/wiki/search", (req, res) => {
  const results = searchTitles(String(req.query.q ?? "").slice(0, 200));
  if (results === null) return res.status(404).json(NO_DB);
  res.json(results);
});

app.get("/api/wiki/map", async (_req, res) => {
  const map = await wikiMap();
  if (!map) return res.status(404).json(NO_DB);
  res.json(map);
});

const LinksBetween = z.object({
  from: z.string().trim().min(1).max(100),
  to: z.string().trim().min(1).max(100),
  kinds: z.string().optional().transform(list).pipe(z.array(z.enum(EDGE_KINDS)).min(1)),
  limit: z.coerce.number().int().min(1).max(50).default(12),
});

app.get("/api/wiki/links-between", (req, res) => {
  const q = LinksBetween.safeParse(req.query);
  if (!q.success) return res.status(400).json({ error: q.error.message });
  const links = linksBetween(q.data.from, q.data.to, q.data.kinds, q.data.limit);
  if (!links) return res.status(404).json(NO_DB);
  res.json(links);
});

app.get("/api/wiki/hubs", async (req, res) => {
  const limit = Math.min(Math.max(Number(req.query.limit) || 50, 1), 200);
  const pages = await hubPages(String(req.query.folder ?? ""), limit);
  if (!pages) return res.status(404).json(NO_DB);
  res.json(pages);
});

app.get("/api/player/:username",async (req, res) => {
  try {
    const player = await getPlayer(req.params.username);
    if (!player) return res.status(404).json({ error: "Player not found on the Hiscores or WikiSync." });
    res.json(player);
  } catch (err) {
    res.status(502).json({ error: err instanceof Error ? err.message : String(err) });
  }
});

// Server-sent events with the account's quests each time the Quest State Exporter plugin
// rewrites its file, so the app follows quest progress while the player is in game.
app.get("/api/player/:username/quests/live", (req, res) => {
  res.status(200).set({ "Content-Type": "text/event-stream", "Cache-Control": "no-cache", "X-Accel-Buffering": "no" });
  res.flushHeaders();
  const stop = watchQuestExport(req.params.username, (exp) => {
    if (!res.writableEnded && !res.destroyed) res.write(`data: ${JSON.stringify(exp)}\n\n`);
  });
  // A comment line now and then keeps proxies from closing a quiet stream.
  const keepAlive = setInterval(() => res.write(": ping\n\n"), 30_000);
  req.on("close", () => {
    stop();
    clearInterval(keepAlive);
  });
});

// Quest guides from the local wiki copy, and quest tracking: the quests being done, their groups and steps ticked by hand.
/** The quests with a quick guide, so the app can offer "Open guide" wherever one is named. */
app.get("/api/quest-guides", (_req, res) => {
  res.json(guideTitles());
});

app.get("/api/quest-guide/:quest", async (req, res) => {
  // With a username: ticked as far as that player has got.
  const username = typeof req.query.username === "string" && req.query.username ? req.query.username : null;
  const guide = username ? await playerGuide(username, req.params.quest) : await questGuide(req.params.quest);
  if (!guide) {
    const error = mirrorAvailable()
      ? `There's no quick guide for "${req.params.quest}" in the local wiki copy.`
      : "Quest guides come from the local wiki copy, which hasn't been downloaded yet. Download it from Settings → Local wiki copy.";
    return res.status(404).json({ error });
  }
  res.json(guide);
});

app.get("/api/quest-guide/:quest/requirements", async (req, res) => {
  const username = typeof req.query.username === "string" && req.query.username ? req.query.username : undefined;
  const reqs = await questRequirements(req.params.quest, username);
  if (!reqs) return res.status(404).json({ error: `There's no quick guide for "${req.params.quest}" in the local wiki copy.` });
  res.json(reqs);
});

app.get("/api/quest-guide/:quest/prices", async (req, res) => {
  try {
    const prices = await questItemPrices(req.params.quest);
    if (!prices) return res.status(404).json({ error: `There's no quick guide for "${req.params.quest}" in the local wiki copy.` });
    res.json(prices);
  } catch (err) {
    res.status(502).json({ error: `Couldn't get GE prices: ${err instanceof Error ? err.message : String(err)}` });
  }
});

app.get("/api/quest-guide/:quest/images/:file", async (req, res) => {
  const file = await questImage(req.params.quest, req.params.file);
  if (!file) return res.status(404).json({ error: "Image not found" });
  res.sendFile(file, { maxAge: "1d" });
});

// The player's tracked quests and groups. Every change answers with the whole overview, so the view just redraws.
app.get("/api/quests/:username", async (req, res) => {
  res.json(await trackingOverview(req.params.username));
});

app.get("/api/quests/:username/readiness", async (req, res) => {
  res.json(await questReadiness(req.params.username));
});

// Server-sent events with the overview each time the player's tracking changes (a tick in the guide,
// the AI's track_quest, a plan step), so an open guide and Tracked box follow straight away.
app.get("/api/quests/:username/live", (req, res) => {
  res.status(200).set({ "Content-Type": "text/event-stream", "Cache-Control": "no-cache", "X-Accel-Buffering": "no" });
  res.flushHeaders();
  let pending: Promise<void> = Promise.resolve();
  const stop = onTrackingChange(req.params.username, () => {
    // One overview at a time, in order, however fast the changes come.
    pending = pending.then(async () => {
      const overview = await trackingOverview(req.params.username).catch(() => null);
      if (overview && !res.writableEnded && !res.destroyed) res.write(`data: ${JSON.stringify(overview)}\n\n`);
    });
  });
  const keepAlive = setInterval(() => res.write(": ping\n\n"), 30_000);
  req.on("close", () => {
    stop();
    clearInterval(keepAlive);
  });
});

/** The chat docked beside a quest's guide or a group, made the first time. */
app.post("/api/quests/:username/chat", async (req, res) => {
  const body = z.union([z.object({ quest: QuestName }), z.object({ group: z.string().max(80) })]).safeParse(req.body);
  if (!body.success) return res.status(400).json({ error: "Send { quest } or { group }" });
  try {
    res.json({ chatId: await guideChat(req.params.username, body.data) });
  } catch (err) {
    if (err instanceof QuestError) return res.status(404).json({ error: err.message });
    throw err;
  }
});

/** Runs a tracking change, then answers with the overview; a QuestError (unknown quest or group) is a 404. */
async function changeTracking(req: express.Request, res: express.Response, change: () => Promise<unknown>) {
  try {
    await change();
  } catch (err) {
    if (err instanceof QuestError) return res.status(404).json({ error: err.message });
    throw err;
  }
  res.json(await trackingOverview(String(req.params.username)));
}

const QuestName = z.string().trim().min(1).max(200);
const Move = z.object({ by: z.union([z.literal(-1), z.literal(1)]) });

app.put("/api/quests/:username/tracked", async (req, res) => {
  const body = z.object({ quest: QuestName, group: z.string().max(80).nullable().optional(), before: QuestName.optional() }).safeParse(req.body);
  if (!body.success) return res.status(400).json({ error: "Send { quest, group?: id | null, before?: quest }" });
  await changeTracking(req, res, () => trackQuest(req.params.username, body.data.quest, { group: body.data.group, before: body.data.before }));
});

app.delete("/api/quests/:username/tracked/:quest", async (req, res) => {
  await changeTracking(req, res, () => untrackQuest(req.params.username, req.params.quest));
});

app.post("/api/quests/:username/tracked/:quest/move", async (req, res) => {
  const body = Move.safeParse(req.body);
  if (!body.success) return res.status(400).json({ error: "Send { by: -1 | 1 }" });
  await changeTracking(req, res, () => moveQuest(req.params.username, req.params.quest, body.data.by));
});

app.post("/api/quests/:username/steps", async (req, res) => {
  const body = z.object({ quest: QuestName, steps: z.array(z.string().max(10)).min(1).max(500), done: z.boolean() }).safeParse(req.body);
  if (!body.success) return res.status(400).json({ error: "Send { quest, steps: [ids], done: true | false }" });
  await changeTracking(req, res, () => tickSteps(req.params.username, body.data.quest, body.data.steps, body.data.done));
});

app.post("/api/quests/:username/groups", async (req, res) => {
  const body = z.object({
    name: z.string().trim().min(1).max(80), parent: z.string().max(80).optional(), conditions: z.array(Check).max(6).optional(), quests: z.array(QuestName).max(50).optional(),
  }).safeParse(req.body);
  if (!body.success) return res.status(400).json({ error: "Send { name, parent?, conditions?, quests? }" });
  const { quests, ...group } = body.data;
  await changeTracking(req, res, () => createGroup(req.params.username, group, quests));
});

app.patch("/api/quests/:username/groups/:id", async (req, res) => {
  const body = z.object({ name: z.string().trim().min(1).max(80).optional(), conditions: z.array(Check).max(6).nullable().optional() }).safeParse(req.body);
  if (!body.success || !isGroupId(req.params.id)) return res.status(400).json({ error: "Send { name?, conditions?: [checks] | null }" });
  await changeTracking(req, res, () => updateGroup(req.params.username, req.params.id, body.data));
});

app.delete("/api/quests/:username/groups/:id", async (req, res) => {
  if (!isGroupId(req.params.id)) return res.status(400).json({ error: "Invalid group id" });
  await changeTracking(req, res, () => removeGroup(req.params.username, req.params.id, req.query.untrack === "1"));
});

app.post("/api/quests/:username/groups/:id/move", async (req, res) => {
  const body = Move.safeParse(req.body);
  if (!body.success || !isGroupId(req.params.id)) return res.status(400).json({ error: "Send { by: -1 | 1 }" });
  await changeTracking(req, res, () => moveGroup(req.params.username, req.params.id, body.data.by));
});

app.get("/api/chats", async (_req, res) => {
  res.json(await listChats());
});

app.post("/api/chats", async (req, res) => {
  const username = z.object({ username: z.string().max(12).optional() }).safeParse(req.body ?? {});
  res.status(201).json(await createChat(username.success ? username.data.username || undefined : undefined));
});

app.get("/api/chats/:id", async (req, res) => {
  const chat = await getChat(req.params.id);
  if (!chat) return res.status(404).json({ error: "Chat not found" });
  res.json(chat);
});

app.patch("/api/chats/:id", async (req, res) => {
  const body = z.object({ title: z.string().trim().min(1).max(80) }).safeParse(req.body);
  if (!body.success) return res.status(400).json({ error: "Title must be 1-80 characters" });
  const chat = await getChat(req.params.id);
  if (!chat) return res.status(404).json({ error: "Chat not found" });
  chat.title = body.data.title;
  await saveChat(chat);
  res.json(chat);
});

app.delete("/api/chats/:id", async (req, res) => {
  const session = (await getChat(req.params.id))?.session;
  if (!(await deleteChat(req.params.id))) return res.status(404).json({ error: "Chat not found" });
  if (session) await providers[session.provider].forgetSession?.(session.id);
  res.status(204).end();
});

app.get("/api/plans", async (_req, res) => {
  res.json((await listPlanViews()).map(summarise));
});

app.get("/api/plans/:id", async (req, res) => {
  const plan = await getPlan(req.params.id);
  if (!plan) return res.status(404).json({ error: "Plan not found" });
  res.json(await viewPlan(plan));
});

app.patch("/api/plans/:id", async (req, res) => {
  const body = z
    .object({ title: z.string().trim().min(1).max(80).optional(), username: z.string().trim().min(1).max(12).optional() })
    .safeParse(req.body);
  if (!body.success) return res.status(400).json({ error: "Title must be 1-80 characters and username 1-12" });
  const plan = await getPlan(req.params.id);
  if (!plan) return res.status(404).json({ error: "Plan not found" });
  if (body.data.title) plan.title = body.data.title;
  if (body.data.username) plan.username = body.data.username;
  plan.updatedAt = new Date().toISOString();
  await savePlan(plan);
  res.json(await viewPlan(plan));
});

app.patch("/api/plans/:id/steps/:stepId", async (req, res) => {
  const body = z.object({ done: z.boolean() }).safeParse(req.body);
  if (!body.success) return res.status(400).json({ error: "Send { done: true | false }" });
  const plan = await getPlan(req.params.id);
  if (!plan) return res.status(404).json({ error: "Plan not found" });
  const step = isStepId(req.params.stepId) && plan.steps.find((s) => s.id === req.params.stepId);
  if (!step) return res.status(404).json({ error: "Step not found" });
  const before = doneSteps(plan);
  step.done = body.data.done;
  plan.updatedAt = new Date().toISOString();
  await savePlan(plan);
  // A quest step ticked here finishes the quest in the guide too.
  await planStepsChanged(plan, before);
  res.json(await viewPlan(plan));
});

/** Edits made by hand in the plan view: add, edit, remove and reorder steps. Same shape as the model's update_plan. */
app.post("/api/plans/:id/edit", async (req, res) => {
  const body = PlanEdit.safeParse(req.body);
  if (!body.success) return res.status(400).json({ error: body.error.issues[0]?.message ?? "Invalid edit" });
  const plan = await getPlan(req.params.id);
  if (!plan) return res.status(404).json({ error: "Plan not found" });
  const before = doneSteps(plan);
  const warnings = await editPlan(plan, body.data);
  await savePlan(plan);
  await planStepsChanged(plan, before);
  res.json({ ...(await viewPlan(plan)), warnings });
});

/** Tracks the plan's quests in the quest guide, as a group named after the plan with a sub-group per stage. */
app.post("/api/plans/:id/track-quests", async (req, res) => {
  const plan = await getPlan(req.params.id);
  if (!plan) return res.status(404).json({ error: "Plan not found" });
  if (!plan.username) return res.status(400).json({ error: "The plan doesn't track an account, so there's nobody to track its quests for." });
  try {
    res.json(await groupFromPlan(plan.username, plan));
  } catch (err) {
    if (err instanceof QuestError) return res.status(400).json({ error: err.message });
    throw err;
  }
});

/** The player has seen these auto-done steps, so they stop counting as news. */
app.post("/api/plans/:id/seen", async (req, res) => {
  const body = z.object({ steps: z.array(z.string()).max(500) }).safeParse(req.body);
  if (!body.success) return res.status(400).json({ error: "Send { steps: [ids] }" });
  const plan = await getPlan(req.params.id);
  if (!plan) return res.status(404).json({ error: "Plan not found" });
  await markSeen(plan, body.data.steps);
  res.status(204).end();
});

app.delete("/api/plans/:id", async (req, res) => {
  if (!(await deletePlan(req.params.id))) return res.status(404).json({ error: "Plan not found" });
  res.status(204).end();
});

const SendBody = z.object({
  provider: z.enum(Object.keys(providers) as [ProviderId, ...ProviderId[]]),
  username: z.string().max(12).optional(),
  content: z.string().trim().min(1).max(20_000),
  /** Sent from the chat docked beside a quest's guide or a group: the model is told what's open. */
  quest: z.string().trim().min(1).max(200).optional(),
  group: z.string().max(80).optional(),
});

/** How many earlier messages are sent to the model with each new one. */
const HISTORY_LIMIT = 40;
const inFlight = new Set<string>();

app.post("/api/chats/:id/messages", async (req, res) => {
  const body = SendBody.safeParse(req.body);
  if (!body.success) return res.status(400).json({ error: body.error.message });
  const chat = await getChat(req.params.id);
  if (!chat) return res.status(404).json({ error: "Chat not found" });
  if (inFlight.has(chat.id)) return res.status(409).json({ error: "Still answering the previous message in this chat." });

  const { provider, content } = body.data;
  const username = body.data.username || chat.username;
  const now = () => new Date().toISOString();

  // A chat docked beside a quest is already named after it.
  if (chat.messages.length === 0 && chat.title === "New chat") chat.title = titleFrom(content);
  chat.messages.push({ role: "user", content, createdAt: now() });
  Object.assign(chat, { username, provider, updatedAt: now() });
  await saveChat(chat);

  // The reply streams as newline-delimited JSON: live events while it's written,
  // then { type: "done", chat }. If the browser goes away, the reply still finishes and saves.
  res.status(200).set({ "Content-Type": "application/x-ndjson", "Cache-Control": "no-cache", "X-Accel-Buffering": "no" });
  res.flushHeaders();
  const send = (event: object) => {
    if (!res.writableEnded && !res.destroyed) res.write(`${JSON.stringify(event)}\n`);
  };

  inFlight.add(chat.id);
  try {
    const kept = chat.messages.filter((m) => !m.error);
    const history = kept.slice(-HISTORY_LIMIT).map(({ role, content }) => ({ role, content }));
    // Beside the quest guide: say which quest and step are open, with this message only, so it's never stale.
    const target = body.data.quest ? { quest: body.data.quest } : body.data.group ? { group: body.data.group } : null;
    const focus = target && username ? await chatFocus(username, target).catch(() => null) : null;
    if (focus) history[history.length - 1] = { role: "user", content: `${focus}

${content}` };
    // Resume only if that session saw every earlier message; otherwise it would miss some.
    const s = chat.session;
    const session = s?.provider === provider && s.covers === kept.length - 1 ? s.id : undefined;
    const result = await providers[provider].chat(history, { username, chatId: chat.id, freeToPlay: (await getSettings()).freeToPlay }, send, session);
    chat.messages.push({ role: "assistant", content: result.reply, steps: result.steps, createdAt: now() });
    if (s && s.id !== result.session) await providers[s.provider].forgetSession?.(s.id);
    chat.session = result.session ? { provider, id: result.session, covers: kept.length + 1 } : undefined;
  } catch (err) {
    console.error(`[chat:${provider}]`, err);
    chat.messages.push({ role: "assistant", content: err instanceof Error ? err.message : String(err), error: true, createdAt: now() });
  } finally {
    inFlight.delete(chat.id);
  }

  chat.updatedAt = now();
  await saveChat(chat);
  send({ type: "done", chat });
  res.end();
});

app.use("/api", (err: Error, _req: express.Request, res: express.Response, _next: express.NextFunction) => {
  if (err.message === "Invalid chat id" || err.message === "Invalid plan id") return res.status(400).json({ error: err.message });
  console.error(err);
  res.status(500).json({ error: "Internal error" });
});

// Serve the built frontend when it exists (npm run build in frontend/).
const here = path.dirname(fileURLToPath(import.meta.url));
const dist = path.resolve(here, "../../frontend/dist");
app.use(express.static(dist));
app.get(/^(?!\/api).*/, (_req, res, next) => res.sendFile(path.join(dist, "index.html"), (err) => err && next()));

// Express 5 passes listen errors (like the port being taken) to this callback rather than throwing.
const server = app.listen(config.port, config.host, (err) => {
  if (err) {
    console.error(`Couldn't listen on ${config.host}:${config.port}: ${err.message}`);
    if ((err as NodeJS.ErrnoException).code === "EADDRINUSE") console.error(`Is the app already running? Stop it, or set another PORT in ${config.settingsLocation} (${envFile}).`);
    process.exit(1);
  }
  console.log(`osrs-planner listening on http://${config.host}:${config.port}`);
  // The wiki map's overview takes a few seconds to count; do it now rather than on its first visit.
  warmWikiMap();
});

/**
 * Stops taking requests and exits. Open event streams would keep the server alive, so they're closed too.
 * Child processes (wiki queries, Claude Code) go with it; an interrupted wiki sync carries on next time.
 */
function shutdown() {
  server.close(() => process.exit(0));
  server.closeAllConnections();
  setTimeout(() => process.exit(0), 3000).unref();
}
process.once("SIGINT", shutdown);
process.once("SIGTERM", shutdown);
// Started by the desktop app with an IPC channel: it asks us to stop with a message, and if the app
// itself dies the channel closes, so the server never outlives it.
if (process.send) {
  process.on("message", (m) => m === "shutdown" && shutdown());
  process.once("disconnect", shutdown);
}
