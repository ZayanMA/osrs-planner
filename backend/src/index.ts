import express from "express";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { z } from "zod";
import { config, type ProviderId } from "./config.js";
import { createChat, deleteChat, getChat, listChats, saveChat, titleFrom } from "./chats.js";
import { getPlayer } from "./osrs/player.js";
import { deletePlan, getPlan, isStepId, listPlanViews, markSeen, savePlan, summarise, viewPlan } from "./plans.js";
import { providers } from "./providers/index.js";
import { getSettings, MODEL_OPTIONS, SettingsPatch, updateSettings } from "./settings.js";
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

app.get("/api/player/:username",async (req, res) => {
  try {
    const player = await getPlayer(req.params.username);
    if (!player) return res.status(404).json({ error: "Player not found on the Hiscores or WikiSync." });
    res.json(player);
  } catch (err) {
    res.status(502).json({ error: err instanceof Error ? err.message : String(err) });
  }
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
  step.done = body.data.done;
  plan.updatedAt = new Date().toISOString();
  await savePlan(plan);
  res.json(await viewPlan(plan));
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

  if (chat.messages.length === 0) chat.title = titleFrom(content);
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
    // Resume only if that session saw every earlier message; otherwise it would miss some.
    const s = chat.session;
    const session = s?.provider === provider && s.covers === kept.length - 1 ? s.id : undefined;
    const result = await providers[provider].chat(history, { username, chatId: chat.id }, send, session);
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
app.listen(config.port, config.host, (err) => {
  if (err) {
    console.error(`Couldn't listen on ${config.host}:${config.port}: ${err.message}`);
    if ((err as NodeJS.ErrnoException).code === "EADDRINUSE") console.error("Is the app already running? Stop it, or set another PORT in backend/.env.");
    process.exit(1);
  }
  console.log(`osrs-planner listening on http://${config.host}:${config.port}`);
});
