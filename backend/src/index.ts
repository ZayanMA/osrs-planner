import express from "express";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { z } from "zod";
import { config, type ProviderId } from "./config.js";
import { getPlayer } from "./osrs/player.js";
import { providers } from "./providers/index.js";

const app = express();
app.use(express.json({ limit: "1mb" }));

app.get("/api/providers", async (_req, res) => {
  const list = await Promise.all(
    Object.values(providers).map(async (p) => ({ id: p.id, label: p.label, ...(await p.status()) })),
  );
  res.json({ default: config.defaultProvider, providers: list });
});

app.get("/api/player/:username", async (req, res) => {
  try {
    const player = await getPlayer(req.params.username);
    if (!player) return res.status(404).json({ error: "Player not found on the Hiscores or WikiSync." });
    res.json(player);
  } catch (err) {
    res.status(502).json({ error: err instanceof Error ? err.message : String(err) });
  }
});

const ChatBody = z.object({
  provider: z.enum(Object.keys(providers) as [ProviderId, ...ProviderId[]]),
  username: z.string().max(12).optional(),
  history: z
    .array(z.object({ role: z.enum(["user", "assistant"]), content: z.string().min(1).max(20_000) }))
    .min(1)
    .max(60)
    .refine((h) => h[h.length - 1].role === "user", "Last message must be from the user"),
});

app.post("/api/chat", async (req, res) => {
  const body = ChatBody.safeParse(req.body);
  if (!body.success) return res.status(400).json({ error: body.error.message });
  const { provider, username, history } = body.data;
  try {
    res.json(await providers[provider].chat(history, username || undefined));
  } catch (err) {
    console.error(`[chat:${provider}]`, err);
    res.status(502).json({ error: err instanceof Error ? err.message : String(err) });
  }
});

// Serve the built frontend when it exists (npm run build in frontend/).
const here = path.dirname(fileURLToPath(import.meta.url));
const dist = path.resolve(here, "../../frontend/dist");
app.use(express.static(dist));
app.get(/^(?!\/api).*/, (_req, res, next) => res.sendFile(path.join(dist, "index.html"), (err) => err && next()));

app.listen(config.port, config.host, () => {
  console.log(`osrs-planner listening on http://${config.host}:${config.port}`);
});
