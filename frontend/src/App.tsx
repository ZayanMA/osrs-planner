import { lazy, Suspense, useEffect, useRef, useState } from "react";
import { api, type ChatSummary, type Message, type Plan, type PlanSummary, type Player, type ProviderId, type ProviderInfo, type ToolStep } from "./api";
import "./chat/chat.css";
import { Composer } from "./chat/Composer";
import { EmptyChat } from "./chat/EmptyChat";
import { Reply } from "./chat/Reply";
import PlanView from "./PlanView";
import PlayerPanel from "./PlayerPanel";
import QuestGuideView from "./quest/QuestGuideView";
import { QuestTrackingProvider } from "./quest/tracking";
import SettingsDialog from "./SettingsDialog";
import Sidebar from "./Sidebar";
import { Button, Icon, IconButton, Select } from "./ui";
import { describeOutOfDate, FIRST_DOWNLOAD, SyncIndicator, useWikiStatus, wikiMissing, wikiNeedsSync } from "./WikiSync";

// The map and its graph libraries load only when it's opened, so they don't slow the chat down.
const WikiMapView = lazy(() => import("./map/WikiMapView"));

const STORAGE_KEY = "osrs-planner:prefs";

const isMapHash = () => location.hash.startsWith("#/map");

/** Plain text with its web addresses as links, such as a provider's setup instructions. */
function linkify(text: string) {
  return text.split(/(https?:\/\/[^\s,)]+)/).map((part, i) =>
    i % 2 ? <a key={i} href={part} target="_blank" rel="noopener noreferrer">{part}</a> : part,
  );
}

function loadPrefs():{ username?: string; provider?: ProviderId } {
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

/** Plans open at #plan/<id>; tool results hand the AI these links too. */
const PLAN_HASH = /^#plan\/([0-9a-f-]{36})$/;
const planFromHash = () => PLAN_HASH.exec(window.location.hash)?.[1] ?? null;

/** The quest guide opens at #quest (the tracked quest) or #quest/<name> (any quest's guide). */
const QUEST_HASH = /^#quest(?:\/(.+))?$/;
const questFromHash = (): { quest: string | null } | null => {
  const m = QUEST_HASH.exec(window.location.hash);
  if (!m) return null;
  try {
    return { quest: m[1] ? decodeURIComponent(m[1]) : null };
  } catch {
    return { quest: null };
  }
};

export default function App() {
  const prefs = loadPrefs();
  const [providers, setProviders] = useState<ProviderInfo[]>([]);
  const [provider, setProvider] = useState<ProviderId | undefined>(prefs.provider);
  const [nameInput, setNameInput] = useState(prefs.username ?? "");
  const [player, setPlayer] = useState<Player | null>(null);
  const [playerError, setPlayerError] = useState<string | null>(null);
  const [playerLoading, setPlayerLoading] = useState(false);
  const [playerCheckedAt, setPlayerCheckedAt] = useState<number | null>(null);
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
  const [questView, setQuestView] = useState(questFromHash);
  // Plans with steps that ticked themselves since the player last looked, announced when the app opens.
  const [planNotices, setPlanNotices] = useState<PlanSummary[]>([]);
  const [mapOpen, setMapOpen] = useState(isMapHash);
  const wiki = useWikiStatus();
  // The sync a dismissed out-of-date notice was about; a later sync brings it back when needed.
  const [wikiDismissed, setWikiDismissed] = useState<string | null>(null);
  const wikiSyncKey = wiki.status?.partial?.startedAt ?? wiki.status?.syncedAt ?? null;
  // A fresh install has no wiki copy: say so until it's downloaded or the prompt is dismissed.
  const noWiki = wikiMissing(wiki.status);
  const [noWikiDismissed, setNoWikiDismissed] = useState(false);
  const endRef = useRef<HTMLDivElement>(null);
  const headRef = useRef<HTMLDivElement>(null);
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
    const onHash = () => {
      setPlanId(planFromHash());
      setQuestView(questFromHash());
    };
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const onHash = () => setMapOpen(isMapHash());
    addEventListener("hashchange", onHash);
    return () => removeEventListener("hashchange", onHash);
  }, []);

  // The pinned top bar grows with a wrapped title row or the sync reminder; things that sit
  // under it (the quest guide's docked chat, scrolled-to steps) read its height from this.
  useEffect(() => {
    const head = headRef.current;
    if (!head) return;
    const app = head.parentElement!;
    const ro = new ResizeObserver(() => app.style.setProperty("--app-head-height", `${head.offsetHeight}px`));
    ro.observe(head);
    return () => ro.disconnect();
  }, [mapOpen]);

  /** Shows the account panel and puts the cursor in its name box, so it visibly responds even when it's docked open. */
  function openAccount() {
    setPlayerOpen(true);
    requestAnimationFrame(() => document.getElementById("account-name")?.focus());
  }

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

  function openQuest(quest: string | null) {
    setSidebarOpen(false);
    closeMap();
    window.location.hash = quest ? `quest/${encodeURIComponent(quest)}` : "quest";
  }

  function closeQuest() {
    if (!questFromHash()) return;
    history.pushState(null, "", window.location.pathname + window.location.search);
    setQuestView(null);
  }

  function discussPlan(plan: Plan) {
    if (plan.chatId && chats.some((c) => c.id === plan.chatId)) return selectChat(plan.chatId);
    newChat();
    setDraft(`Let's work on my "${plan.title}" plan. What should I do next?`);
  }

  async function selectChat(id: string) {
    setSidebarOpen(false);
    closePlan();
    closeQuest();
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
    closeQuest();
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

  // Quest progress from the Quest State Exporter plugin arrives live while the player is in game.
  const playerName = player?.username;
  useEffect(() => {
    if (!playerName) return;
    return api.liveQuests(playerName, (exp) =>
      setPlayer((p) =>
        p && p.username === playerName
          ? { ...p, quests: exp.quests, sources: { ...p.sources, questExport: true, questExportUpdated: exp.timestamp, quests: "quest-state-exporter" } }
          : p,
      ),
    );
  }, [playerName]);

  /** Looks the account up; true when it was found. */
  async function loadPlayer(name: string): Promise<boolean> {
    setPlayerError(null);
    setPlayerLoading(true);
    try {
      const p = await api.player(name.trim());
      setPlayer(p);
      setPlayerCheckedAt(Date.now());
      savePrefs({ ...loadPrefs(), username: p.username });
      return true;
    } catch (err) {
      setPlayerError(err instanceof Error ? err.message : String(err));
      return false;
    } finally {
      setPlayerLoading(false);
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
  const chatTitle = chats.find((c) => c.id === activeId)?.title;

  return (
    <QuestTrackingProvider player={player} onOpenQuest={openQuest} onOpenAccount={openAccount} onChanged={refreshPlans}>
    <div className={`layout${mapOpen ? " map-mode" : ""}`}>
      <Sidebar
        chats={chats}
        activeId={planId || mapOpen || questView ? null : activeId}
        plans={plans}
        activePlanId={planId}
        onSelectPlan={openPlan}
        mapOpen={mapOpen}
        onOpenMap={openMap}
        questOpen={!!questView && !planId}
        onOpenQuest={() => openQuest(null)}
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
            <IconButton className="topbar-menu" icon="menu" label="Show chats" onClick={() => setSidebarOpen(true)} />
            <div className="topbar-title"><h1>Wiki map</h1></div>
            <SyncIndicator status={wiki.status} onOpen={() => setSettingsOpen(true)} />
            <Button className="player-toggle" size="sm" icon="user" aria-label="Show your account" onClick={() => setPlayerOpen(true)}>
              {player ? player.username : "Load name"}
            </Button>
          </header>
          <Suspense fallback={<p className="muted map-message">Loading the map…</p>}>
            <WikiMapView wiki={wiki.status} player={player} onOpenSettings={() => setSettingsOpen(true)} onDownload={() => wiki.sync()} />
          </Suspense>
        </div>
      ) : (
      <div className="app">
        <div className="app-head" ref={headRef}>
        <header className="topbar">
          <IconButton className="topbar-menu" icon="menu" label="Show chats" onClick={() => setSidebarOpen(true)} />
          <div className="topbar-title">
            <h1>{planId ? "Plan" : questView ? "Quest guide" : chatTitle ?? "New chat"}</h1>
          </div>
          <SyncIndicator status={wiki.status} onOpen={() => setSettingsOpen(true)} />
          <label className="provider">
            <span className="sr-only">AI</span>
            <Select
              size="sm"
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
            </Select>
          </label>
          <Button className="player-toggle" size="sm" icon="user" aria-label="Show your account" onClick={() => setPlayerOpen(true)}>
            {player ? player.username : "Load name"}
          </Button>
        </header>
        {/* The sync reminder stays pinned under the top bar, so Sync now is always in reach. */}
        {noWiki && !noWikiDismissed && (
          <div className="banner-pin">
            <div className="banners">
              <div className="banner banner-warn" role="status">
                <Icon name="alert" size={16} />
                <span className="banner-text">
                  <strong>The wiki hasn't been downloaded yet.</strong> The planner answers from a copy of the OSRS Wiki on this
                  computer, and quest guides and the map need it too. The download is {FIRST_DOWNLOAD}, and you can keep using the app meanwhile.
                </span>
                <Button size="sm" variant="primary" onClick={() => wiki.sync()}>Download wiki</Button>
                <IconButton icon="x" size="sm" label="Dismiss" onClick={() => setNoWikiDismissed(true)} />
              </div>
            </div>
          </div>
        )}
        {wikiNeedsSync(wiki.status) && wikiDismissed !== wikiSyncKey && (
          <div className="banner-pin">
            <div className="banners">
              <div className="banner banner-warn" role="status">
                <Icon name="refresh" size={16} />
                <span className="banner-text">{describeOutOfDate(wiki.status!)}</span>
                <Button size="sm" variant="primary" onClick={() => wiki.sync()}>{wiki.status!.partial ? "Resume" : "Sync now"}</Button>
                <IconButton icon="x" size="sm" label="Dismiss" onClick={() => setWikiDismissed(wikiSyncKey)} />
              </div>
            </div>
          </div>
        )}
        </div>

        <div className="banners">
          {active && !active.ready && (
            <div className="banner banner-warn" role="status">
              <Icon name="alert" size={16} />
              <span className="banner-text">{linkify(active.detail)}</span>
              <Button size="sm" onClick={() => setSettingsOpen(true)}>Settings</Button>
            </div>
          )}
          {planNotices.map((p) => (
            <div key={p.id} className="banner banner-ok" role="status">
              <Icon name="check" size={16} />
              <span className="banner-text">
                <strong>{p.title}</strong>: {p.newAutoDone.length} step{p.newAutoDone.length === 1 ? "" : "s"} done since your last visit
                ({p.newAutoDone.map((s) => s.text).join(", ")})
              </span>
              <Button size="sm" onClick={() => openPlan(p.id)}>Open plan</Button>
              <IconButton icon="x" size="sm" label="Dismiss" onClick={() => setPlanNotices((n) => n.filter((x) => x.id !== p.id))} />
            </div>
          ))}
        </div>

        {planId ? (
          <PlanView
            planId={planId}
            onChanged={refreshPlans}
            onDeleted={() => {
              closePlan();
              refreshPlans();
            }}
            onDiscuss={discussPlan}
            onOpenQuest={openQuest}
          />
        ) : questView ? (
          <QuestGuideView
            quest={questView.quest}
            player={player}
            onOpenAccount={openAccount}
            onOpenQuest={openQuest}
            wikiMissing={noWiki && noWikiDismissed}
            onDownloadWiki={() => wiki.sync()}
            provider={provider}
            providerUnavailable={!active ? "Pick an AI that's set up to send messages." : !active.ready ? active.detail : undefined}
            onChatted={refreshChats}
          />
        ) : (
          <>
            <main className="chat" aria-label="Conversation">
              {messages.length === 0 && (
                <EmptyChat
                  username={player?.username}
                  canSend={!!provider && !busy}
                  onPick={(p) => send(p)}
                  nameInput={nameInput}
                  onNameChange={setNameInput}
                  onLoadName={loadPlayer}
                  nameLoading={playerLoading}
                  nameError={playerError}
                  wikiMissing={noWiki && noWikiDismissed}
                  onDownloadWiki={() => wiki.sync()}
                />
              )}
              {messages.map((m, i) =>
                m.role === "user" ? (
                  <div key={i} className="msg msg-user">{m.content}</div>
                ) : (
                  <Reply key={i} content={m.content} steps={m.steps} error={m.error} />
                ),
              )}
              {pendingId !== null && pendingId === activeId && live && <Reply content={live.text} steps={live.steps} live />}
              <div ref={endRef} />
            </main>

            <Composer
              value={draft}
              onChange={setDraft}
              onSend={() => send(draft)}
              placeholder={player ? `Ask about ${player.username}…` : "Ask about money makers, quests, skills…"}
              disabledReason={!provider ? "Pick an AI that's set up to send messages." : busy ? "Waiting for the reply…" : undefined}
            />
          </>
        )}
      </div>
      )}
      <PlayerPanel
        nameInput={nameInput}
        onNameChange={setNameInput}
        onLoad={async (name) => {
          // Keep the drawer open on a miss, so the error is seen.
          if (await loadPlayer(name)) setPlayerOpen(false);
        }}
        onRefresh={() => player && loadPlayer(player.username)}
        player={player}
        checkedAt={playerCheckedAt}
        loading={playerLoading}
        error={playerError}
        open={playerOpen}
        onClose={() => setPlayerOpen(false)}
      />
      {settingsOpen && <SettingsDialog wiki={wiki} onClose={() => setSettingsOpen(false)} onSaved={refreshProviders} />}
    </div>
    </QuestTrackingProvider>
  );
}
