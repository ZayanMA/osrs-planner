import { useEffect, useRef, useState, type ComponentProps, type FormEvent } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { api, type ChatTurn, type Player, type ProviderId, type ProviderInfo, type Source, type ToolStep } from "./api";

interface Message extends ChatTurn { steps?: ToolStep[]; error?: boolean }

const STORAGE_KEY = "osrs-planner:prefs";

function loadPrefs(): { username?: string; provider?: ProviderId } {
  try {
    return JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "{}");
  } catch {
    return {};
  }
}

function savePrefs(prefs: { username?: string; provider?: ProviderId }) {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(prefs));
  } catch {
    // Private mode etc. - preferences just won't persist.
  }
}

const SUGGESTIONS = [
  "What's the best money maker I can do right now?",
  "I'm bored of grinding. What's something fun I could work towards?",
  "Which quests would unlock the most for my account?",
];

const STEP_ICONS: Record<string, string> = {
  get_player: "👤",
  find_money_makers: "💰",
  wiki_search: "🔎",
  wiki_page: "📖",
  ge_price: "📈",
};

function ExternalLink(props: ComponentProps<"a">) {
  return <a {...props} target="_blank" rel="noopener noreferrer" />;
}

function Steps({ steps }: { steps: ToolStep[] }) {
  return (
    <details className="steps" open>
      <summary>Checked {steps.length} thing{steps.length === 1 ? "" : "s"} before answering</summary>
      <ol>
        {steps.map((s, i) => (
          <li key={i} className={s.ok ? "" : "failed"}>
            <span className="icon" aria-hidden>{s.ok ? STEP_ICONS[s.name] ?? "•" : "⚠️"}</span>
            <div>
              <div className="label">
                {s.sources[0] ? <ExternalLink href={s.sources[0].url}>{s.label}</ExternalLink> : s.label}
              </div>
              {s.detail && <div className="detail">{s.detail}</div>}
            </div>
          </li>
        ))}
      </ol>
    </details>
  );
}

/** Sources the reply links to, then everything else the tools looked at. */
function Sources({ steps, reply }: { steps: ToolStep[]; reply: string }) {
  const unique = new Map<string, Source>();
  for (const s of steps.flatMap((step) => step.sources)) unique.set(s.url, s);
  const all = [...unique.values()];
  if (!all.length) return null;
  const cited = all.filter((s) => reply.includes(s.url));
  const other = all.filter((s) => !reply.includes(s.url));
  const list = (items: Source[]) => (
    <ol>
      {items.map((s) => (
        <li key={s.url}><ExternalLink href={s.url}>{s.title}</ExternalLink></li>
      ))}
    </ol>
  );
  return (
    <div className="sources">
      {cited.length > 0 && (
        <>
          <h4>Sources</h4>
          {list(cited)}
        </>
      )}
      {other.length > 0 && (
        <details>
          <summary>{cited.length ? "Also looked at" : "Data used"} ({other.length})</summary>
          {list(other)}
        </details>
      )}
    </div>
  );
}

export default function App() {
  const prefs = loadPrefs();
  const [providers, setProviders] = useState<ProviderInfo[]>([]);
  const [provider, setProvider] = useState<ProviderId | undefined>(prefs.provider);
  const [nameInput, setNameInput] = useState(prefs.username ?? "");
  const [player, setPlayer] = useState<Player | null>(null);
  const [playerError, setPlayerError] = useState<string | null>(null);
  const [messages, setMessages] = useState<Message[]>([]);
  const [draft, setDraft] = useState("");
  const [busy, setBusy] = useState(false);
  const endRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    api.providers().then((r) => {
      setProviders(r.providers);
      setProvider((p) => p ?? r.default);
    }).catch(() => setProviders([]));
    if (prefs.username) loadPlayer(prefs.username);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    // Braces matter: newer browsers return a Promise from scrollIntoView, which
    // React would otherwise try to call as the effect's cleanup function.
    endRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [messages, busy]);

  async function loadPlayer(name: string) {
    setPlayerError(null);
    try {
      const p = await api.player(name.trim());
      setPlayer(p);
      savePrefs({ ...loadPrefs(), username: p.username });
    } catch (err) {
      setPlayer(null);
      setPlayerError(err instanceof Error ? err.message : String(err));
    }
  }

  async function send(text: string) {
    if (!text.trim() || !provider || busy) return;
    const history: Message[] = [...messages.filter((m) => !m.error), { role: "user", content: text.trim() }];
    setMessages(history);
    setDraft("");
    setBusy(true);
    try {
      const res = await api.chat(provider, history.map(({ role, content }) => ({ role, content })), player?.username);
      setMessages([...history, { role: "assistant", content: res.reply, steps: res.steps }]);
    } catch (err) {
      setMessages([...history, { role: "assistant", content: err instanceof Error ? err.message : String(err), error: true }]);
    } finally {
      setBusy(false);
    }
  }

  function onSubmitName(e: FormEvent) {
    e.preventDefault();
    if (nameInput.trim()) loadPlayer(nameInput);
  }

  const active = providers.find((p) => p.id === provider);

  return (
    <div className="app">
      <header className="topbar">
        <h1>OSRS Planner</h1>
        <label className="provider">
          <span>AI</span>
          <select
            value={provider ?? ""}
            onChange={(e) => {
              const id = e.target.value as ProviderId;
              setProvider(id);
              savePrefs({ ...loadPrefs(), provider: id });
            }}
          >
            {providers.map((p) => (
              <option key={p.id} value={p.id}>
                {p.label}{p.ready ? "" : " (not set up)"}
              </option>
            ))}
          </select>
        </label>
      </header>
      {active && !active.ready && <p className="notice">{active.detail}</p>}

      <section className="player">
        <form onSubmit={onSubmitName}>
          <input
            value={nameInput}
            onChange={(e) => setNameInput(e.target.value)}
            placeholder="Your RuneScape name"
            maxLength={12}
            aria-label="RuneScape name"
          />
          <button type="submit">Load</button>
        </form>
        {playerError && <p className="error">{playerError}</p>}
        {player && <PlayerCard player={player} />}
      </section>

      <main className="chat">
        {messages.length === 0 && (
          <div className="empty">
            <p>Ask anything about your account.</p>
            <div className="suggestions">
              {SUGGESTIONS.map((s) => (
                <button key={s} onClick={() => send(s)} disabled={!provider || busy}>{s}</button>
              ))}
            </div>
          </div>
        )}
        {messages.map((m, i) => (
          <div key={i} className={`msg ${m.role}${m.error ? " error" : ""}`}>
            {!!m.steps?.length && <Steps steps={m.steps} />}
            {m.role === "assistant" && !m.error ? (
              <ReactMarkdown remarkPlugins={[remarkGfm]} components={{ a: ExternalLink }}>{m.content}</ReactMarkdown>
            ) : (
              <p>{m.content}</p>
            )}
            {!!m.steps?.length && <Sources steps={m.steps} reply={m.content} />}
          </div>
        ))}
        {busy && <div className="msg assistant thinking">Checking your account and the wiki…</div>}
        <div ref={endRef} />
      </main>

      <form
        className="composer"
        onSubmit={(e) => {
          e.preventDefault();
          send(draft);
        }}
      >
        <textarea
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              send(draft);
            }
          }}
          placeholder={player ? `Ask about ${player.username}…` : "Load your name above, then ask away…"}
          rows={2}
        />
        <button type="submit" disabled={!draft.trim() || busy || !provider}>Send</button>
      </form>
    </div>
  );
}

function PlayerCard({ player }: { player: Player }) {
  const top = Object.entries(player.levels).sort((a, b) => b[1] - a[1]).slice(0, 4);
  return (
    <div className="card">
      <strong>{player.username}</strong>
      <span>Combat {player.combatLevel}</span>
      <span>Total {player.totalLevel}</span>
      <span>Best: {top.map(([s, l]) => `${s} ${l}`).join(", ")}</span>
      <span className={player.quests ? "ok" : "warn"}>
        {player.quests
          ? `${player.quests.completed.length} quests done (WikiSync)`
          : "No quest data. Install the WikiSync RuneLite plugin and log in once."}
      </span>
    </div>
  );
}
