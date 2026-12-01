import { lazy, Suspense, useEffect, useMemo, useRef, useState, type FormEvent, type Ref } from "react";
import { api, type ChatTarget, type Player, type ProviderId, type QuestGuide, type QuestPrices, type QuestDetails, type QuestRequirement, type QuestStage, type QuestStep, type TrackingOverview } from "../api";
import { Markdown } from "../chat/Markdown";
import "../plan/plan.css";
import { Button, Card, Collapsible, Icon, Input, ProgressBar, Tag, cx, formatGp, useToast } from "../ui";
import { groupLabel, levelsPlanPrompt, loose, plainText, STATUS_TAG, statusOf, wikiLink } from "./model";
import { detailsItems, fairyCodes, placeKey, questMapPoints, splitDetails, stepWhere, waitMinutes } from "./steps";
import "./quest.css";
import { DockedChat } from "./DockedChat";
import TrackedQuests from "./TrackedQuests";
import { useTracking, type TrackingActions } from "./tracking";
import { WikiMissingNote } from "../WikiSync";

// Leaflet and the map load when a map is first opened.
const QuestMap = lazy(() => import("./QuestMap"));

interface Props {
  /** The quest whose guide is open (#quest/<name>); null for the landing page with the tracked quests (#quest). */
  quest: string | null;
  player: Player | null;
  onOpenAccount: () => void;
  /** Opens a quest's guide, or the landing page with null (updates the link). */
  onOpenQuest: (quest: string | null) => void;
  /** True when there's no local wiki copy, which the guides are read from. */
  wikiMissing: boolean;
  onDownloadWiki: () => void;
  /** The AI the docked chat uses, and why it can't answer if it can't. */
  provider: ProviderId | undefined;
  providerUnavailable?: string;
  /** The docked chat answered: the chat list needs refreshing. */
  onChatted: () => void;
  /** Starts a new chat with this message ready to send, to make a plan. */
  onPlan: (message: string) => void;
}

const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err));

/** What the docked chat is about, and its heading. */
type Dock = { target: ChatTarget; title: string };

export default function QuestGuideView({ quest, player, onOpenAccount, onOpenQuest, wikiMissing, onDownloadWiki, provider, providerUnavailable, onChatted, onPlan }: Props) {
  const { username, overview, loading, actions, setOverview } = useTracking();
  const [dock, setDock] = useState<Dock | null>(null);

  const questNames = useMemo(() => {
    const q = player?.quests;
    return q ? [...q.inProgress, ...q.notStarted, ...q.completed] : [];
  }, [player]);

  // One chat per quest: opening another quest's guide with the chat docked switches to that quest's chat.
  useEffect(() => {
    if (quest && dock && "quest" in dock.target && loose(dock.target.quest) !== loose(quest)) setDock({ target: { quest }, title: quest });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [quest]);

  function openDock(next: Dock) {
    if (!username) return onOpenAccount();
    setDock(next);
  }

  const note = wikiMissing && (
    <div className="banners">
      <WikiMissingNote onDownload={onDownloadWiki}>Quest guides come from the local wiki copy, which hasn't been downloaded yet.</WikiMissingNote>
    </div>
  );
  const current = quest ? overview?.quests.find((q) => loose(q.quest) === loose(quest))?.current : undefined;
  const page =
    quest === null ? (
      <TrackedQuests
        username={username}
        overview={overview}
        loading={loading}
        questNames={questNames}
        actions={actions}
        onOpenQuest={onOpenQuest}
        onOpenAccount={onOpenAccount}
        onChatGroup={(g) => openDock({ target: { group: g.id }, title: g.name })}
        onPlan={onPlan}
      />
    ) : (
      <Guide
        key={quest}
        quest={quest}
        player={player}
        overview={overview}
        questNames={questNames}
        actions={actions}
        onTicked={setOverview}
        onOpenAccount={onOpenAccount}
        onOpenQuest={onOpenQuest}
        onAsk={(title) => openDock({ target: { quest: title }, title })}
        onPlan={onPlan}
      />
    );
  if (!dock || !username) return <>{note}{page}</>;
  return (
    <>
    {note}
    <div className="quest-dock-layout">
      {page}
      <DockedChat
        username={username}
        target={dock.target}
        title={dock.title}
        placeholder={"quest" in dock.target && current ? `Ask about step ${current.id}, or say what you've done…` : "Ask what to do next…"}
        provider={provider}
        unavailable={providerUnavailable}
        onClose={() => setDock(null)}
        onReplied={onChatted}
      />
    </div>
    </>
  );
}

const ordinal = (n: number) => `${n}${n % 100 >= 11 && n % 100 <= 13 ? "th" : ["th", "st", "nd", "rd"][n % 10] ?? "th"}`;
const floor = (plane: number) => (plane === 0 ? "ground floor" : `${ordinal(plane)} floor (UK)`);


interface GuideProps {
  quest: string;
  player: Player | null;
  overview: TrackingOverview | null;
  questNames: string[];
  actions: TrackingActions;
  onTicked: (overview: TrackingOverview) => void;
  onOpenAccount: () => void;
  onOpenQuest: (quest: string | null) => void;
  /** Opens the chat docked beside the guide. */
  onAsk: (quest: string) => void;
  onPlan: (message: string) => void;
}

/**
 * One quest's guide, laid out for playing alongside the game (#77): the step to do now in full, the next two,
 * every step by stage, and beside them whether the account can do the quest and what to bring.
 */
function Guide({ quest, player, overview, questNames, actions, onTicked, onOpenAccount, onOpenQuest, onAsk, onPlan }: GuideProps) {
  const toast = useToast();
  const username = player?.username;
  const [guide, setGuide] = useState<QuestGuide | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [pick, setPick] = useState("");
  // A step picked from the list to look at; the Now card shows the first unticked step otherwise.
  const [viewing, setViewing] = useState<string | null>(null);
  // The quest's map, when open: centred on a place by its key, or on every place with null.
  const [mapFocus, setMapFocus] = useState<string | null | undefined>(undefined);
  const nowRef = useRef<HTMLElement>(null);

  useEffect(() => {
    let stale = false;
    setLoading(true);
    setError(null);
    api.questGuide(quest, username)
      .then((g) => !stale && setGuide(g))
      .catch((err) => {
        if (stale) return;
        setGuide(null);
        setError(errorText(err));
      })
      .finally(() => !stale && setLoading(false));
    return () => {
      stale = true;
    };
  }, [quest, username]);

  // Requirements against the account, and GE prices for the items; the guide shows without them.
  const [reqs, setReqs] = useState<QuestRequirement[] | null>(null);
  const [prices, setPrices] = useState<QuestPrices | null>(null);
  const accountKey = player ? `${player.username}:${player.totalLevel}:${player.quests?.completed.length ?? 0}` : "";
  useEffect(() => {
    let stale = false;
    api.questRequirements(quest, username).then((r) => !stale && setReqs(r), () => !stale && setReqs(null));
    return () => {
      stale = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [quest, accountKey]);
  useEffect(() => {
    let stale = false;
    api.questPrices(quest).then((p) => !stale && setPrices(p), () => !stale && setPrices(null));
    return () => {
      stale = true;
    };
  }, [quest]);

  const steps = useMemo(() => guide?.stages.flatMap((s) => s.steps) ?? [], [guide]);
  const current = steps.find((s) => !s.done) ?? null;
  const mapPoints = useMemo(() => questMapPoints(steps, current, guide?.questDetails?.start), [steps, current, guide]);
  const done = steps.filter((s) => s.done).length;
  const status = guide ? statusOf(player, guide.quest) : null;
  const tracked = guide ? overview?.quests.find((q) => loose(q.quest) === loose(guide.quest)) : undefined;
  const group = tracked && overview ? groupLabel(overview.groups, tracked.group) : undefined;

  // Ticks made elsewhere (the AI in the docked chat, a plan step) come in with the tracking: reload the guide when they differ.
  useEffect(() => {
    if (!tracked || !guide || !username || tracked.done === done) return;
    let stale = false;
    api.questGuide(quest, username).then((g) => !stale && setGuide(g), () => {});
    return () => {
      stale = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tracked?.done, tracked?.current?.id]);

  function setDone(ids: string[], value: boolean) {
    if (!guide) return;
    const set = new Set(ids);
    // Show the tick straight away; put it back if saving fails.
    const before = guide;
    setGuide({ ...guide, stages: guide.stages.map((s) => ({ ...s, steps: s.steps.map((st) => (set.has(st.id) ? { ...st, done: value } : st)) })) });
    if (!username) return;
    api.tickQuestSteps(username, guide.quest, ids, value).then(onTicked, (err) => {
      setGuide(before);
      toast({ tone: "danger", message: `Couldn't save that: ${errorText(err)}` });
    });
  }

  function view(id: string | null) {
    setViewing(id);
    nowRef.current?.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }

  function submitPick(e: FormEvent) {
    e.preventDefault();
    const name = pick.trim();
    if (!name) return;
    setPick("");
    onOpenQuest(name);
  }

  const picker = (
    <form className="quest-pick" onSubmit={submitPick}>
      <label className="sr-only" htmlFor="quest-pick">Quest</label>
      <Input id="quest-pick" size="sm" list="quest-pick-list" placeholder="Quest name, e.g. Dragon Slayer I" value={pick} onChange={(e) => setPick(e.target.value)} />
      <datalist id="quest-pick-list">
        {questNames.map((q) => <option key={q} value={q} />)}
      </datalist>
      <Button type="submit" size="sm" variant="secondary">Open guide</Button>
    </form>
  );

  const back = (
    <button type="button" className="quest-back link-button" onClick={() => onOpenQuest(null)}>
      <Icon name="arrowLeft" size={14} />{username ? "Your quests" : "Quest guide"}
    </button>
  );

  if (loading && !guide) return <section className="quest-view">{back}<p className="plan-loading">Loading the quest guide…</p></section>;

  if (!guide) {
    return (
      <section className="quest-view" aria-label="Quest guide">
        {back}
        <div className="quest-empty">
          <Icon name="book" size={22} />
          <h2>No guide for that quest</h2>
          <p className="muted">{error}</p>
          {picker}
        </div>
      </section>
    );
  }

  const allDone = guide.total > 0 && done >= guide.total;
  const focus = steps.find((s) => s.id === viewing) ?? current;
  const focusIndex = focus ? steps.indexOf(focus) : -1;
  const stageOf = (step: QuestStep) => guide.stages.find((s) => s.steps.includes(step));
  // The step before the current one, to untick with "Back a step".
  const previous = current ? steps.slice(0, steps.indexOf(current)).reverse().find((s) => s.done) : steps[steps.length - 1];
  const upcoming = focusIndex >= 0 ? steps.slice(focusIndex + 1).filter((s) => !s.done).slice(0, 2) : [];

  return (
    <section className="quest-view qg" aria-label={`${guide.quest} quest guide`}>
      {back}
      <header className="qg-head">
        <div className="qg-head-main">
          <div className="qg-eyebrow">
            {status && <Tag tone={STATUS_TAG[status].tone} icon={STATUS_TAG[status].icon}>{STATUS_TAG[status].label}</Tag>}
            {!status && username && <Tag variant="outline">No quest data for {username}</Tag>}
            <span>{tracked ? (group ? `Tracking · ${group}` : "Tracking") : "Quest guide"}</span>
            {tracked?.plan && tracked.planTitle && <a href={`#plan/${tracked.plan.id}`}><Icon name="listChecks" size={12} />{tracked.planTitle}</a>}
          </div>
          <h2 className="qg-title">{guide.quest}</h2>
          {guide.questDetails?.start && (
            <p className="qg-start">
              <span className="qg-label">Start</span>
              <span>{guide.questDetails.start.text}</span>
              {guide.questDetails.start.map && (
                <button type="button" className="link-button" onClick={() => setMapFocus("start")}><Icon name="map" size={12} />Map</button>
              )}
            </p>
          )}
        </div>
        <div className="qg-head-side">
          <div className="qg-progress-label">
            <span>{done} of {guide.total} steps done</span>
            <span className="num">{guide.total ? Math.round((done / guide.total) * 100) : 0}%</span>
          </div>
          <ProgressBar label="Steps done" value={done} max={guide.total || 1} valueText={`${done} of ${guide.total} steps done`} tone={allDone ? "ok" : "accent"} />
          <div className="qg-actions">
            {username && !tracked && <Button size="sm" variant="primary" icon="listChecks" onClick={() => actions.track(guide.quest)}>Track this quest</Button>}
            {username && <Button size="sm" icon="chat" onClick={() => onAsk(guide.quest)}>{current ? "Ask about this step" : "Ask about this quest"}</Button>}
            {mapPoints.length > 0 && <Button size="sm" icon="map" onClick={() => setMapFocus(null)}>Map</Button>}
            <a className="qg-wiki" href={guide.url} target="_blank" rel="noopener noreferrer">Wiki guide<Icon name="external" size={12} /></a>
            {tracked && <Button size="sm" variant="ghost" onClick={() => actions.untrack(guide.quest)}>Stop tracking</Button>}
          </div>
        </div>
      </header>

      {!username && (
        <p className="muted quest-hint">Tracking and ticks need your name loaded; until then they aren't saved. <Button size="sm" variant="ghost" onClick={onOpenAccount}>Load name</Button></p>
      )}
      {guide.fromWalkthrough && (
        <p className="banner quest-banner" role="note">
          <Icon name="info" size={16} />
          <span className="banner-text">
            The wiki has no quick guide for {guide.quest}, so these steps are its walkthrough, a paragraph each.
            {guide.questUrl && <> <a href={guide.questUrl} target="_blank" rel="noopener noreferrer">Quest page</a></>}
          </span>
        </p>
      )}
      {status === "completed" && !allDone && (
        <div className="banner banner-ok quest-banner" role="status">
          <Icon name="check" size={16} />
          <span className="banner-text">Your account shows {guide.quest} completed.</span>
          {username && <Button size="sm" onClick={() => setDone(steps.filter((s) => !s.done).map((s) => s.id), true)}>Tick every step</Button>}
        </div>
      )}

      <div className="qg-layout">
        <div className="qg-main">
          {focus ? (
            <NowCard
              ref={nowRef}
              key={focus.id}
              quest={guide.quest}
              step={focus}
              stage={stageOf(focus)?.heading}
              total={guide.total}
              isCurrent={focus === current}
              wikiItems={guide.details && !guide.questDetails ? detailsItems(guide.details) ?? undefined : undefined}
              canBack={!!previous}
              onDone={() => {
                setDone([focus.id], true);
                setViewing(null);
              }}
              onUntick={() => setDone([focus.id], false)}
              onBack={() => {
                if (!previous) return;
                setDone([previous.id], false);
                setViewing(null);
              }}
              onReturn={() => setViewing(null)}
              onMap={(key) => setMapFocus(key)}
            />
          ) : (
            <Card as="section" className="qg-finished">
              <Icon name="check" size={20} strokeWidth={3} />
              <div>
                <h3>Every step done</h3>
                <p className="muted">{guide.total ? `All ${guide.total} steps of ${guide.quest} are ticked.` : "This guide has no steps to tick."}</p>
              </div>
            </Card>
          )}

          {upcoming.length > 0 && (
            <section className="qg-then" aria-labelledby="qg-then-title">
              <h3 id="qg-then-title" className="qg-label">Then</h3>
              <ol>
                {upcoming.map((s) => (
                  <li key={s.id}>
                    <button type="button" onClick={() => view(s.id)}>
                      <span className="qg-then-num num">{s.id}</span>
                      <span className="qg-then-text">{plainText(s.text)}</span>
                      {stepWhere(s) && <span className="qg-then-where">{stepWhere(s)}</span>}
                    </button>
                  </li>
                ))}
              </ol>
            </section>
          )}

        </div>

        <AllSteps stages={guide.stages} quest={guide.quest} focus={focus} current={current} onView={view} onTick={(id, value) => setDone([id], value)} />

        <aside className="qg-side" id="qg-side">
          {reqs && reqs.length > 0 && (
            <Requirements
              reqs={reqs}
              canTrack={!!username}
              onTrack={(q) => actions.track(q, { before: guide.quest })}
              onOpen={(q) => onOpenQuest(q)}
              isTracked={(q) => !!overview?.quests.some((x) => loose(x.quest) === loose(q))}
              onPlan={username ? (levels) => onPlan(levelsPlanPrompt(levels, [guide.quest])) : undefined}
            />
          )}
          <Bring quest={guide.quest} stages={guide.stages} details={guide.questDetails} prices={prices} />
          {guide.details && !guide.questDetails && (
            <Collapsible title="From the wiki: requirements and items" headingLevel={3} defaultOpen={false} className="quest-details">
              <div className="answer"><Markdown>{guide.details}</Markdown></div>
            </Collapsible>
          )}
        </aside>
      </div>

      <Card tone="sunken" className="quest-switch">
        <h3>Another quest</h3>
        {picker}
      </Card>

      {mapFocus !== undefined && (
        <Suspense fallback={null}>
          <QuestMap open quest={guide.quest} points={mapPoints} focus={mapFocus} onClose={() => setMapFocus(undefined)} onView={view} />
        </Suspense>
      )}

      <nav className="qg-phone-nav" aria-label="Guide sections">
        <button type="button" onClick={() => document.getElementById("qg-now")?.scrollIntoView({ behavior: "smooth" })}>Now</button>
        <button type="button" onClick={() => document.getElementById("qg-all")?.scrollIntoView({ behavior: "smooth" })}>All steps</button>
        <button type="button" onClick={() => document.getElementById("qg-side")?.scrollIntoView({ behavior: "smooth" })}>Bring</button>
        {username && <button type="button" onClick={() => onAsk(guide.quest)}>Ask</button>}
      </nav>
    </section>
  );
}

function Images({ quest, images }: { quest: string; images: QuestStep["images"] }) {
  if (!images.length) return null;
  return (
    <div className="quest-images">
      {images.map((img) => (
        <figure key={img.path}>
          <a href={api.questImage(quest, img.path)} target="_blank" rel="noopener noreferrer">
            <img src={api.questImage(quest, img.path)} alt={img.caption || img.file} loading="lazy" />
          </a>
          {img.caption && <figcaption>{img.caption}</figcaption>}
        </figure>
      ))}
    </div>
  );
}

interface NowCardProps {
  quest: string;
  step: QuestStep;
  stage: string | undefined;
  total: number;
  /** The first unticked step, rather than one picked from the list to look at. */
  isCurrent: boolean;
  /** The quest page's Details, shown on a step that only says to bring the required items (until #74 lists them properly). */
  wikiItems?: string;
  canBack: boolean;
  onDone: () => void;
  onUntick: () => void;
  onBack: () => void;
  onReturn: () => void;
  /** Opens the quest's map on a place, by its key. */
  onMap: (key: string) => void;
  ref?: Ref<HTMLElement>;
}

/** The step to do now, in full: where, who, what to say, how long to wait and what to watch out for. */
function NowCard({ quest, step, stage, total, isCurrent, wikiItems, canBack, onDone, onUntick, onBack, onReturn, onMap, ref }: NowCardProps) {
  const loc = step.location;
  const codes = fairyCodes(step.text);
  const wait = waitMinutes(step.text);
  const { warnings, tips } = splitDetails(step.details);
  // Options the wiki gives only as numbers ({{Chat options|1|2|1}}) read as a key sequence; ones with words as a list.
  const said = step.chat.filter((c) => c.text);
  const keys = step.chat.filter((c) => !c.text && c.key);
  return (
    <section ref={ref} id="qg-now" className={cx("qg-now", !isCurrent && "is-viewing")} aria-labelledby="qg-now-title">
      <div className="qg-now-top">
        <span className="qg-now-label">{isCurrent ? "Now" : step.done ? "Done" : "Looking ahead"}</span>
        <span>Step {step.id} of {total}{stage ? ` · ${stage}` : ""}</span>
      </div>
      {/* A div rather than an h3: the step's markdown comes as paragraphs, which a heading can't hold. */}
      <div id="qg-now-title" className={cx("qg-now-text", step.text.length > 160 && "is-long")} role="heading" aria-level={3}><Markdown>{step.text}</Markdown></div>

      {(loc || step.npcs.length > 0 || codes.length > 0 || step.items.length > 0) && (
        <div className="qg-chips">
          {loc && (
            <button type="button" className="qg-chip" onClick={() => onMap(placeKey(loc))} title={`${loc.x}, ${loc.y}${loc.plane ? `, ${floor(loc.plane)}` : ""}: show it on the map`}>
              <Icon name="map" size={14} className="qg-chip-icon" />
              {loc.title}{loc.plane ? ` · ${floor(loc.plane)}` : ""}
              <span className="qg-chip-link">Map</span>
            </button>
          )}
          {step.npcs.filter((n) => n !== loc?.title).map((n) => (
            <a key={n} className="qg-chip" href={wikiLink(n)} target="_blank" rel="noopener noreferrer"><Icon name="user" size={14} />{n}</a>
          ))}
          {codes.length > 0 && (
            <span className="qg-chip is-ring">Fairy ring <span className="num">{codes.join(" → ")}</span></span>
          )}
          {step.items.map((n) => (
            <a key={n} className="qg-chip" href={wikiLink(n)} target="_blank" rel="noopener noreferrer"><Icon name="coins" size={14} />{n}</a>
          ))}
        </div>
      )}

      {(said.length > 0 || keys.length > 0) && (
        <div className="qg-dialogue">
          <span className="qg-label">In the chat, pick in order</span>
          {keys.length > 0 && (
            <p className="qg-keys" aria-label={`Dialogue options, in order: ${keys.map((c) => c.key).join(", ")}`}>
              {keys.map((c, i) => <kbd key={i}>{c.key}</kbd>)}
            </p>
          )}
          {said.length > 0 && (
            <ol aria-label="Dialogue options, in order">
              {said.map((c, i) => <li key={i}><kbd>{c.key || "•"}</kbd><span>{c.text}</span></li>)}
            </ol>
          )}
        </div>
      )}

      {wikiItems && /\b(required|needed|listed)\s+items\b/i.test(step.text) && (
        <Collapsible title="The items the wiki lists" variant="plain" headingLevel={4} defaultOpen className="qg-wiki-items">
          <div className="answer"><Markdown>{wikiItems}</Markdown></div>
        </Collapsible>
      )}

      {wait !== null && <Timer minutes={wait} />}

      {warnings.map((w) => (
        <div key={w} className="qg-warning" role="note"><Icon name="alert" size={16} /><div><Markdown>{w}</Markdown></div></div>
      ))}
      {tips.length > 0 && (
        <ul className="qg-tips">
          {tips.map((t) => <li key={t}><Markdown>{t}</Markdown></li>)}
        </ul>
      )}
      <Images quest={quest} images={step.images} />

      <div className="qg-now-actions">
        {step.done ? (
          <>
            <Button variant="secondary" onClick={onUntick}>Untick this step</Button>
            <Button variant="ghost" onClick={onReturn}>Back to the current step</Button>
          </>
        ) : (
          <>
            <button type="button" className="qg-done" onClick={onDone}>
              <Icon name="check" size={18} strokeWidth={2.5} />{isCurrent ? "Done, next step" : "Done"}
            </button>
            {isCurrent ? (
              canBack && <button type="button" className="qg-back" onClick={onBack} aria-label="Back a step"><Icon name="chevronLeft" size={18} /><span>Back a step</span></button>
            ) : (
              <Button variant="ghost" onClick={onReturn}>Back to the current step</Button>
            )}
          </>
        )}
      </div>
    </section>
  );
}

const pad = (n: number) => String(n).padStart(2, "0");

/** A countdown for a step that says to wait, in real time. */
function Timer({ minutes }: { minutes: number }) {
  const [endAt, setEndAt] = useState<number | null>(null);
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (endAt === null) return;
    const id = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, [endAt]);
  const left = endAt === null ? minutes * 60 : Math.max(0, Math.round((endAt - now) / 1000));
  const finished = endAt !== null && left === 0;
  return (
    <div className={cx("qg-timer", finished && "is-finished")} role="timer" aria-live={finished ? "polite" : "off"}>
      <Icon name="clock" size={20} />
      <span className="qg-timer-time num">{Math.floor(left / 60)}:{pad(left % 60)}</span>
      <span className="qg-timer-hint">{finished ? "Time's up" : endAt === null ? "Real time" : "Real time left"}</span>
      <Button size="sm" onClick={() => {
        setNow(Date.now());
        setEndAt(Date.now() + minutes * 60_000);
      }}>{endAt === null ? "Start timer" : "Restart"}</Button>
    </div>
  );
}

/** Every step by stage. A stage that's all done folds up; clicking a step shows it in the Now card. */
function AllSteps({ stages, quest, focus, current, onView, onTick }: {
  stages: QuestStage[];
  quest: string;
  focus: QuestStep | null;
  current: QuestStep | null;
  onView: (id: string | null) => void;
  onTick: (id: string, done: boolean) => void;
}) {
  return (
    <Card as="section" id="qg-all" className="qg-all" aria-labelledby="qg-all-title">
      <h3 id="qg-all-title">All steps</h3>
      {stages.map((stage, i) => {
        const stageDone = stage.steps.length > 0 && stage.steps.every((s) => s.done);
        const hasFocus = !!focus && stage.steps.includes(focus);
        const ticked = stage.steps.filter((s) => s.done).length;
        return (
          <Collapsible
            key={`${i}-${stage.path}-${hasFocus}`}
            variant="plain"
            headingLevel={4}
            className={cx("qg-stage", stageDone && "is-done")}
            title={<><span className="qg-stage-num num">{i + 1}</span>{stage.heading}</>}
            meta={stage.steps.length ? `${ticked} / ${stage.steps.length}` : undefined}
            defaultOpen={hasFocus || !stageDone}
          >
            {stage.notes.map((n) => <div key={n} className="quest-note"><Markdown>{n}</Markdown></div>)}
            <Images quest={quest} images={stage.images} />
            <ol className="qg-steps">
              {stage.steps.map((s) => (
                <li key={s.id} className={cx("qg-step", s.done && "is-done", s === focus && "is-focus", s === current && "is-current")} aria-current={s === current ? "step" : undefined}>
                  <span className="step-check-wrap">
                    <input type="checkbox" className="step-check" checked={s.done} aria-label={`Step ${s.id}: ${plainText(s.text)}`} onChange={(e) => onTick(s.id, e.target.checked)} />
                    {s.done && <Icon name="check" size={12} strokeWidth={3} className="step-check-tick" />}
                  </span>
                  <button type="button" className="qg-step-main" onClick={() => onView(s === current ? null : s.id)}>
                    <span className="qg-step-num num">{s.id}</span>
                    <span className="qg-step-text">{plainText(s.text)}</span>
                    {stepWhere(s) && <span className="qg-step-where">{stepWhere(s)}</span>}
                  </button>
                </li>
              ))}
            </ol>
          </Collapsible>
        );
      })}
    </Card>
  );
}

/** How many recommendations show before "Show all": some quests list a dozen, some of them paragraphs. */
const SHORT_LIST = 4;

/** "Silk (can be bought from Thessalia…)" -> "Silk", and its note "can be bought from Thessalia…". */
const itemName = (text: string) => text.replace(/\s*\(.*$/, "") || text;
const itemNote = (text: string) => text.slice(itemName(text).length).trim().replace(/^\(/, "").replace(")", "").trim();

/**
 * What to take, ticked off as it's packed (kept on this device): the quest page's items with GE prices, or
 * each stage's when the page lists none. Then what's picked up on the way, what's recommended and what to kill.
 */
function Bring({ quest, stages, details, prices }: { quest: string; stages: QuestStage[]; details: QuestDetails | undefined; prices: QuestPrices | null }) {
  const storeKey = `quest-packed:${loose(quest)}`;
  const [packed, setPacked] = useState<Set<string>>(() => {
    try {
      return new Set(JSON.parse(localStorage.getItem(storeKey) ?? "[]") as string[]);
    } catch {
      return new Set();
    }
  });
  const [allRecommended, setAllRecommended] = useState(false);
  const fromPage = details?.items.filter((i) => !i.obtained) ?? [];
  const obtained = details?.items.filter((i) => i.obtained) ?? [];
  const byStage = stages.flatMap((s, i) => s.itemsRequired.map((text) => ({ text, stage: s.heading, price: prices?.stages[i]?.items.find((x) => x.text === text) })));
  const items = fromPage.length
    ? fromPage.map((i) => ({ text: i.text, stage: undefined, price: prices?.items?.find((x) => x.text === i.text) }))
    : byStage;
  const recommended = [...new Set([...(details?.recommended.map((r) => r.text) ?? []), ...stages.flatMap((s) => s.recommended)])];
  const kills = details?.kills.map((k) => k.text) ?? [];
  const stageLists = fromPage.length ? stages.filter((s) => s.itemsRequired.length) : [];
  if (!items.length && !obtained.length && !recommended.length && !kills.length) return null;

  function toggle(text: string) {
    const next = new Set(packed);
    if (!next.delete(text)) next.add(text);
    setPacked(next);
    try {
      localStorage.setItem(storeKey, JSON.stringify([...next]));
    } catch {
      // Packing ticks are a convenience: without storage they last until the page closes.
    }
  }

  const seen = new Set<string>();
  const unique = items.filter((it) => !seen.has(it.text) && seen.add(it.text));
  const total = (fromPage.length ? prices?.itemsTotal : prices?.total) ?? 0;
  return (
    <Card as="section" className="qg-bring" aria-labelledby="qg-bring-title">
      <div className="qg-card-head">
        <h3 id="qg-bring-title">Bring</h3>
        {unique.length > 0 && <span className="muted">{unique.filter((it) => packed.has(it.text)).length} of {unique.length} packed</span>}
      </div>
      {unique.length > 0 ? (
        <ul className="qg-bring-list">
          {unique.map((it) => (
            <li key={it.text}>
              <label>
                <input type="checkbox" checked={packed.has(it.text)} onChange={() => toggle(it.text)} />
                <span className="qg-bring-name">
                  {itemName(it.text)}
                  {itemNote(it.text) && <span className="muted">{itemNote(it.text)}</span>}
                  {it.stage && stages.length > 1 && <span className="muted">{it.stage}</span>}
                </span>
                {it.price && it.price.item !== "Coins" && <span className="num muted">{formatGp(it.price.price * it.price.quantity)}</span>}
              </label>
            </li>
          ))}
        </ul>
      ) : (
        <p className="muted">Nothing you need to bring.</p>
      )}
      {total > 0 && (
        <div className="qg-bring-total"><span className="muted">On the GE</span><span className="num">≈ {formatGp(total)}</span></div>
      )}
      {obtained.length > 0 && (
        <div className="qg-bring-more">
          <span className="qg-label">You'll get during the quest</span>
          <ul>{obtained.map((o) => <li key={o.text}>{o.text.replace(/\s*\((obtained|obtainable|given|received|provided|acquired|found)\b[^)]*\)/i, "")}</li>)}</ul>
        </div>
      )}
      {recommended.length > 0 && (
        <div className="qg-bring-more">
          <span className="qg-label">Recommended</span>
          <ul>{(allRecommended ? recommended : recommended.slice(0, SHORT_LIST)).map((r) => <li key={r}>{r}</li>)}</ul>
          {recommended.length > SHORT_LIST && (
            <Button size="sm" variant="ghost" onClick={() => setAllRecommended(!allRecommended)}>
              {allRecommended ? "Show fewer" : `Show all ${recommended.length}`}
            </Button>
          )}
        </div>
      )}
      {kills.length > 0 && (
        <div className="qg-bring-more">
          <span className="qg-label">You'll fight</span>
          <ul>{kills.map((k) => <li key={k}>{k}</li>)}</ul>
        </div>
      )}
      {stageLists.length > 0 && (
        <Collapsible title="What each stage needs" variant="plain" headingLevel={4} defaultOpen={false} className="qg-bring-stages">
          <dl>
            {stageLists.map((s) => (
              <div key={s.path}><dt>{s.heading}</dt><dd>{s.itemsRequired.join(", ")}</dd></div>
            ))}
          </dl>
        </Collapsible>
      )}
    </Card>
  );
}

/** The quest's own requirements, met or not on the account; a missing prerequisite quest can be tracked ahead of this one. */
function Requirements({ reqs, canTrack, onTrack, onOpen, isTracked, onPlan }: {
  reqs: QuestRequirement[];
  canTrack: boolean;
  onTrack: (quest: string) => void;
  onOpen: (quest: string) => void;
  isTracked: (quest: string) => boolean;
  /** Asks the AI for a plan to get these levels; absent without a name loaded. */
  onPlan?: (levels: string[]) => void;
}) {
  const unmet = reqs.filter((r) => r.status === "unmet");
  const unknown = reqs.every((r) => r.status === "unknown");
  return (
    <Card as="section" className="qg-reqs" aria-labelledby="qg-reqs-title">
      <h3 id="qg-reqs-title">Can you do it?</h3>
      {!unknown && (
        <p className={cx("qg-verdict", unmet.length ? "is-unmet" : "is-met")}>
          {unmet.length
            ? `Not yet: ${unmet.length} requirement${unmet.length === 1 ? "" : "s"} to go.`
            : "Yes, you meet every requirement."}
        </p>
      )}
      <ul className="quest-req-list">
        {reqs.map((r) => (
          <li key={r.label} className={`is-${r.status}`}>
            <Icon name={r.status === "met" ? "check" : r.status === "unmet" ? "x" : "info"} size={14} strokeWidth={2.5} label={r.status === "met" ? "Met" : r.status === "unmet" ? "Not met" : "Can't check"} />
            <span>
              {r.check.type === "quest" && r.hasGuide ? <button type="button" className="link-button" onClick={() => onOpen(r.label)}>{r.label}</button> : r.label}
              {r.have !== undefined && r.status === "unmet" && <span className="muted"> (<span className="sr-only">you have </span>{r.have})</span>}
              {r.boostable && <span className="muted"> · boostable</span>}
            </span>
            {r.check.type === "quest" && r.status === "unmet" && r.hasGuide && canTrack && !isTracked(r.label) && (
              <Button size="sm" variant="ghost" icon="plus" onClick={() => onTrack(r.label)}>Track it</Button>
            )}
          </li>
        ))}
      </ul>
      {onPlan && unmet.some((r) => r.check.type === "skill") && (
        <Button size="sm" icon="chat" className="qg-reqs-plan" onClick={() => onPlan(unmet.filter((r) => r.check.type === "skill").map((r) => r.label))}>
          Plan for these levels
        </Button>
      )}
      {unknown && <p className="muted quest-hint">Load your name, with WikiSync or Quest State Exporter for quests, to see which of these you have.</p>}
    </Card>
  );
}
