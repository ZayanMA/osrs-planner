import { lazy, Suspense, useEffect, useRef, useState, type ComponentProps } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { api, type ChatSummary, type Message, type Plan, type PlanSummary, type Player, type ProviderId, type ProviderInfo, type Source, type ToolStep } from "./api";
import PlanView from "./PlanView";
import PlayerPanel from "./PlayerPanel";
import SettingsDialog from "./SettingsDialog";
import Sidebar from "./Sidebar";
import { describeOutOfDate, SyncIndicator, useWikiStatus, wikiNeedsSync } from "./WikiSync";

// The map and its graph libraries load only when it's opened, so they don't slow the chat down.
const WikiMapView = lazy(() => import("./map/WikiMapView"));

const STORAGE_KEY = "osrs-planner:prefs";

const isMapHash = () => location.hash.startsWith("#/map");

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
  wiki_list: "🗂️",
  wiki_find: "🔎",
  wiki_grep: "🔍",
  wiki_read: "📖",
  ge_price: "📈",
  create_plan: "📋",
  list_plans: "📋",
  get_plan: "📋",
  update_plan: "📋",
};

/** Plans open at #plan/<id>; tool results hand the AI these links too. */
const PLAN_HASH = /^#plan\/([0-9a-f-]{36})$/;
const planFromHash = () => PLAN_HASH.exec(window.location.hash)?.[1] ?? null;

function ExternalLink(props: ComponentProps<"a">) {
  // In-app links (a plan) open here; everything else in a new tab.
  if (props.href?.startsWith("#")) return <a {...props} />;
  return <a {...props} target="_blank" rel="noopener noreferrer" />;
}

function Steps({ steps, live }: { steps: ToolStep[]; live?: boolean }) {
  const things = `${steps.length} thing${steps.length === 1 ? "" : "s"}`;
  return (
    <details className="steps" open>
      <summary>{live ? `Checked ${things} so far…` : `Checked ${things} before answering`}</summary>
      <ol>
        {steps.map((s, i) => (
          <li key={i} className={s.ok ? "" : "failed"}>
            <span className="icon" aria-hidden>{s.ok ? STEP_ICONS[s.name] ?? "•" : "⚠️"}</span>
            <div>
              <div className="label">
                {s.plan ? (
                  <a href={`#plan/${s.plan.id}`}>{s.label}</a>
                ) : s.sources[0] ? (
                  <ExternalLink href={s.sources[0].url}>{s.label}</ExternalLink>
                ) : (
                  s.label
                )}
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
  const [chats, setChats] = useState<ChatSummary[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const activeRef = useRef<string | null>(null);
  const [messages, setMessages] = useState<Message[]>([]);
  const [draft, setDraft] = useState("");
  // The chat currently waiting on a reply; you can browse other chats meanwhile.
  const [pendingId, setPendingId] = useState<string | null>(null);
  // The reply being written for pendingId, as it streams in.
  const [live, setLive] = useState<{ steps: ToolStep[]; text: string } | null>(null);
  const [sidebarOpen, setSidebarOpen] = useState(false);
  const [playerOpen, setPlayerOpen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [plans, setPlans] = useState<PlanSummary[]>([]);
  const [planId, setPlanId] = useState<string | null>(planFromHash);
  // Plans with steps that ticked themselves since the player last looked, announced when the app opens.
  const [planNotices, setPlanNotices] = useState<PlanSummary[]>([]);
  const [mapOpen, setMapOpen] = useState(isMapHash);
  const wiki = useWikiStatus();
  // The sync a dismissed out-of-date notice was about; a later sync brings it back when needed.
  const [wikiDismissed, setWikiDismissed] = useState<string | null>(null);
  const wikiSyncKey = wiki.status?.partial?.startedAt ?? wiki.status?.syncedAt ?? null;
  const endRef = useRef<HTMLDivElement>(null);
  const busy = pendingId !== null;

  function refreshProviders() {
    api.providers().then((r) => {
      setProviders(r.providers);
      setProvider((p) => p ?? r.default);
    }).catch(() => setProviders([]));
  }

  useEffect(() => {
    refreshProviders();
    refreshChats();
    if (prefs.username) loadPlayer(prefs.username);
    // Steps that ticked themselves while the player was away get a notice on arrival.
    refreshPlans().then((list) => {
      const open = planFromHash();
      setPlanNotices(list.filter((p) => p.newAutoDone.length && p.id !== open));
    });
    const onHash = () => setPlanId(planFromHash());
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const onHash = () => setMapOpen(isMapHash());
    addEventListener("hashchange", onHash);
    return () => removeEventListener("hashchange", onHash);
  }, []);

  function openMap() {
    setSidebarOpen(false);
    if (!isMapHash()) location.hash = "#/map";
  }

  /** Back to the chat from the map, keeping the map's place in the history. */
  function closeMap() {
    if (isMapHash()) location.hash = "";
  }

  function setActive(id: string | null) {
    activeRef.current = id;
    setActiveId(id);
  }

  async function refreshChats() {
    try {
      setChats(await api.chats());
    } catch {
      // Leave the current list; the next action will retry.
    }
  }

  async function refreshPlans(): Promise<PlanSummary[]> {
    try {
      const list = await api.plans();
      setPlans(list);
      return list;
    } catch {
      return []; // Leave the current list; the next action will retry.
    }
  }

  function openPlan(id: string) {
    setSidebarOpen(false);
    setPlanNotices((n) => n.filter((p) => p.id !== id));
    window.location.hash = `plan/${id}`;
  }

  function closePlan() {
    if (!planFromHash()) return;
    // Drop the hash without leaving a bare "#" behind.
    history.pushState(null, "", window.location.pathname + window.location.search);
    setPlanId(null);
  }

  function discussPlan(plan: Plan) {
    if (plan.chatId && chats.some((c) => c.id === plan.chatId)) return selectChat(plan.chatId);
    newChat();
    setDraft(`Let's work on my "${plan.title}" plan. What should I do next?`);
  }

  async function selectChat(id: string) {
    setSidebarOpen(false);
    closePlan();
    closeMap();
    if (id === activeRef.current) return;
    setActive(id);
    setMessages([]);
    try {
      const chat = await api.chat(id);
      if (activeRef.current !== id) return;
      setMessages(chat.messages);
      if (chat.username && chat.username.toLowerCase() !== player?.username.toLowerCase()) {
        setNameInput(chat.username);
        loadPlayer(chat.username);
      }
    } catch (err) {
      setMessages([{ role: "assistant", content: err instanceof Error ? err.message : String(err), error: true }]);
    }
  }

  function newChat() {
    setSidebarOpen(false);
    closePlan();
    closeMap();
    setActive(null);
    setMessages([]);
  }

  async function renameChat(id: string, title: string) {
    try {
      await api.renameChat(id, title);
    } finally {
      refreshChats();
    }
  }

  async function removeChat(id: string) {
    try {
      await api.deleteChat(id);
      if (activeRef.current === id) newChat();
    } finally {
      refreshChats();
    }
  }

  useEffect(() => {
    // Braces matter: newer browsers return a Promise from scrollIntoView, which
    // React would otherwise try to call as the effect's cleanup function.
    endRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [messages, busy]);

  useEffect(() => {
    // Follow the reply as it's written, unless the reader has scrolled up to look at something.
    const fromBottom = document.documentElement.scrollHeight - window.scrollY - window.innerHeight;
    if (live && fromBottom < 250) endRef.current?.scrollIntoView({ behavior: "auto" });
  }, [live]);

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
    const content = text.trim();
    if (!content || !provider || busy) return;
    setDraft("");
    const shown: Message[] = [...messages, { role: "user", content }];
    setMessages(shown);

    let id = activeRef.current;
    try {
      if (!id) {
        id = (await api.createChat(player?.username)).id;
        setActive(id);
      }
      setPendingId(id);
      setLive({ steps: [], text: "" });
      refreshChats();
      const chat = await api.send(id, provider, content, player?.username, (event) => {
        setLive((l) => {
          if (!l) return l;
          if (event.type === "step") return { ...l, steps: [...l.steps, event.step] };
          if (event.type === "text") return { ...l, text: l.text + event.delta };
          return { ...l, text: "" }; // New turn: what came before was interim.
        });
      });
      if (activeRef.current === id) setMessages(chat.messages);
    } catch (err) {
      if (activeRef.current === id) {
        setMessages([...shown, { role: "assistant", content: err instanceof Error ? err.message : String(err), error: true }]);
      }
    } finally {
      setPendingId(null);
      setLive(null);
      refreshChats();
      refreshPlans(); // The reply may have saved or changed a plan.
    }
  }

  const active = providers.find((p) => p.id === provider);

  return (
    <div className={`layout${mapOpen ? " map-mode" : ""}`}>
      <Sidebar
        chats={chats}
        activeId={planId || mapOpen ? null : activeId}
        plans={plans}
        activePlanId={planId}
        onSelectPlan={openPlan}
        mapOpen={mapOpen}
        onOpenMap={openMap}
        open={sidebarOpen}
        onSelect={selectChat}
        onNew={newChat}
        onRename={renameChat}
        onDelete={removeChat}
        onClose={() => setSidebarOpen(false)}
        onOpenSettings={() => {
          setSidebarOpen(false);
          setSettingsOpen(true);
        }}
      />
      {mapOpen ? (
        <div className="app app-wide">
          <header className="topbar">
            <button className="menu" aria-label="Show chats" onClick={() => setSidebarOpen(true)}>☰</button>
            <h1>Wiki map</h1>
            <SyncIndicator status={wiki.status} onOpen={() => setSettingsOpen(true)} />
            <button className="player-toggle" aria-label="Show your account" onClick={() => setPlayerOpen(true)}>
              {player ? player.username : "Load name"}
            </button>
          </header>
          <Suspense fallback={<p className="muted map-message">Loading the map…</p>}>
            <WikiMapView wiki={wiki.status} player={player} onOpenSettings={() => setSettingsOpen(true)} />
          </Suspense>
        </div>
      ) : (
      <div className="app">
        <header className="topbar">
          <button className="menu" aria-label="Show chats" onClick={() => setSidebarOpen(true)}>☰</button>
          <h1>OSRS Planner</h1>
          <SyncIndicator status={wiki.status} onOpen={() => setSettingsOpen(true)} />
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
          <button className="player-toggle" aria-label="Show your account" onClick={() => setPlayerOpen(true)}>
            {player ? player.username : "Load name"}
          </button>
        </header>
        {active && !active.ready && <p className="notice">{active.detail}</p>}
        {wikiNeedsSync(wiki.status) && wikiDismissed !== wikiSyncKey && (
          <p className="notice wiki-notice">
            <span>{describeOutOfDate(wiki.status!)}</span>
            <button onClick={() => wiki.sync()}>{wiki.status!.partial ? "Resume" : "Sync now"}</button>
            <button className="icon-button" aria-label="Dismiss" title="Dismiss" onClick={() => setWikiDismissed(wikiSyncKey)}>✕</button>
          </p>
        )}

        {planNotices.map((p) => (
          <p key={p.id} className="notice plan-done-notice" role="status">
            <span>
              <strong>{p.title}</strong>: {p.newAutoDone.length} step{p.newAutoDone.length === 1 ? "" : "s"} done since your last visit
              ({p.newAutoDone.map((s) => s.text).join(", ")})
            </span>
            <button onClick={() => openPlan(p.id)}>Open</button>
            <button className="icon-button" aria-label="Dismiss" title="Dismiss" onClick={() => setPlanNotices((n) => n.filter((x) => x.id !== p.id))}>✕</button>
          </p>
        ))}

        {planId ? (
          <PlanView
            planId={planId}
            onChanged={refreshPlans}
            onDeleted={() => {
              closePlan();
              refreshPlans();
            }}
            onDiscuss={discussPlan}
          />
        ) : (
          <>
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
              {pendingId !== null && pendingId === activeId && live && (
                <div className="msg assistant live">
                  {live.steps.length > 0 && <Steps steps={live.steps} live />}
                  {live.text ? (
                    <ReactMarkdown remarkPlugins={[remarkGfm]} components={{ a: ExternalLink }}>{live.text}</ReactMarkdown>
                  ) : (
                    <p className="thinking">{live.steps.length ? "Working it out…" : "Checking your account and the wiki…"}</p>
                  )}
                </div>
              )}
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
                placeholder={player ? `Ask about ${player.username}…` : "Load your name in the account panel, then ask away…"}
                rows={2}
              />
              <button type="submit" disabled={!draft.trim() || busy || !provider}>Send</button>
            </form>
          </>
        )}
      </div>
      )}
      <PlayerPanel
        nameInput={nameInput}
        onNameChange={setNameInput}
        onLoad={(name) => {
          loadPlayer(name);
          setPlayerOpen(false);
        }}
        player={player}
        error={playerError}
        open={playerOpen}
        onClose={() => setPlayerOpen(false)}
      />
      {settingsOpen && <SettingsDialog wiki={wiki} onClose={() => setSettingsOpen(false)} onSaved={refreshProviders} />}
    </div>
  );
}
