import { useEffect, useMemo, useRef, useState, type FormEvent, type Ref } from "react";
import { api, type ChatTarget, type Player, type ProviderId, type QuestGuide, type QuestPrices, type QuestRequirement, type QuestStep, type TrackingOverview } from "../api";
import { Markdown } from "../chat/Markdown";
import "../plan/plan.css";
import { Button, Card, Collapsible, Icon, Input, ProgressBar, Tag, cx, formatGp, useToast } from "../ui";
import { groupLabel, loose, STATUS_TAG, statusOf, wikiLink } from "./model";
import "./quest.css";
import { DockedChat } from "./DockedChat";
import TrackedQuests from "./TrackedQuests";
import { useTracking, type TrackingActions } from "./tracking";

interface Props {
  /** The quest whose guide is open (#quest/<name>); null for the landing page with the tracked quests (#quest). */
  quest: string | null;
  player: Player | null;
  onOpenAccount: () => void;
  /** Opens a quest's guide, or the landing page with null (updates the link). */
  onOpenQuest: (quest: string | null) => void;
  /** The AI the docked chat uses, and why it can't answer if it can't. */
  provider: ProviderId | undefined;
  providerUnavailable?: string;
  /** The docked chat answered: the chat list needs refreshing. */
  onChatted: () => void;
}

const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err));

/** What the docked chat is about, and its heading. */
type Dock = { target: ChatTarget; title: string };

export default function QuestGuideView({ quest, player, onOpenAccount, onOpenQuest, provider, providerUnavailable, onChatted }: Props) {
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

  const current = quest ? overview?.quests.find((q) => loose(q.quest) === loose(quest))?.current : undefined;
  const view =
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
      />
    );
  if (!dock || !username) return view;
  return (
    <div className="quest-dock-layout">
      {view}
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
  );
}

const ordinal = (n: number) => `${n}${n % 100 >= 11 && n % 100 <= 13 ? "th" : ["th", "st", "nd", "rd"][n % 10] ?? "th"}`;
const floor = (plane: number) => (plane === 0 ? "ground floor" : `${ordinal(plane)} floor (UK)`);

/** The wiki's interactive map at a point: zoom/plane/map/x/y. */
const mapLink = (l: NonNullable<QuestStep["location"]>) => `https://maps.runescape.wiki/osrs/#3/${l.plane}/${l.mapId ?? 0}/${l.x}/${l.y}`;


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
}

/** One quest's guide: its stages and steps, ticked as far as the player has got. */
function Guide({ quest, player, overview, questNames, actions, onTicked, onOpenAccount, onOpenQuest, onAsk }: GuideProps) {
  const toast = useToast();
  const username = player?.username;
  const [guide, setGuide] = useState<QuestGuide | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [pick, setPick] = useState("");
  const currentRef = useRef<HTMLLIElement>(null);
  const scrolled = useRef(false);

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

  // Bring the current step into view once, not on every tick.
  useEffect(() => {
    if (!guide || scrolled.current) return;
    scrolled.current = true;
    currentRef.current?.scrollIntoView({ block: "center", behavior: "auto" });
  }, [guide]);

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
  return (
    <section className="quest-view" aria-label={`${guide.quest} quest guide`}>
      {back}
      <header className="quest-head">
        <div className="quest-head-main">
          <span className="plan-eyebrow">{tracked ? (group ? `Tracking · ${group}` : "Tracking") : "Quest guide"}</span>
          <h2 className="plan-title">{guide.quest}</h2>
          <div className="quest-meta">
            {status && <Tag tone={STATUS_TAG[status].tone} icon={STATUS_TAG[status].icon}>{STATUS_TAG[status].label}</Tag>}
            {!status && username && <Tag variant="outline">No quest data for {username}</Tag>}
            <a href={guide.url} target="_blank" rel="noopener noreferrer">Quick guide<Icon name="external" size={12} /></a>
            {guide.questUrl && <a href={guide.questUrl} target="_blank" rel="noopener noreferrer">Quest page<Icon name="external" size={12} /></a>}
            {tracked?.plan && tracked.planTitle && <a href={`#plan/${tracked.plan.id}`}><Icon name="listChecks" size={12} />From your plan “{tracked.planTitle}”</a>}
          </div>
        </div>
        <div className="quest-progress">
          <span className="quest-count num">{done} / {guide.total}</span>
          <ProgressBar label="Steps ticked" value={done} max={guide.total || 1} valueText={`${done} of ${guide.total} steps ticked`} tone={allDone ? "ok" : "accent"} />
        </div>
        <div className="plan-actions">
          {username && !tracked && <Button size="sm" variant="primary" icon="listChecks" onClick={() => actions.track(guide.quest)}>Track this quest</Button>}
          {tracked && <Button size="sm" variant="ghost" onClick={() => actions.untrack(guide.quest)}>Stop tracking</Button>}
          {username && <Button size="sm" icon="chat" onClick={() => onAsk(guide.quest)}>{current ? "Ask about this step" : "Ask about this quest"}</Button>}
        </div>
        {!username && (
          <p className="muted quest-hint">Tracking and ticks need your name loaded; until then they aren't saved. <Button size="sm" variant="ghost" onClick={onOpenAccount}>Load name</Button></p>
        )}
        {status === "completed" && !allDone && (
          <div className="banner banner-ok quest-banner" role="status">
            <Icon name="check" size={16} />
            <span className="banner-text">Your account shows {guide.quest} completed.</span>
            {username && <Button size="sm" onClick={() => setDone(steps.filter((s) => !s.done).map((s) => s.id), true)}>Tick every step</Button>}
          </div>
        )}
      </header>

      {reqs && reqs.length > 0 && (
        <Requirements
          reqs={reqs}
          canTrack={!!username}
          onTrack={(q) => actions.track(q, { before: guide.quest })}
          onOpen={(q) => onOpenQuest(q)}
          isTracked={(q) => !!overview?.quests.some((x) => loose(x.quest) === loose(q))}
        />
      )}

      {guide.details && (
        <Collapsible title="From the wiki: requirements and items" headingLevel={3} defaultOpen={false} className="quest-details">
          <div className="answer"><Markdown>{guide.details}</Markdown></div>
        </Collapsible>
      )}

      {guide.stages.map((stage, i) => {
        const stageDone = stage.steps.length > 0 && stage.steps.every((s) => s.done);
        const hasCurrent = !!current && stage.steps.includes(current);
        return (
          <Collapsible
            key={`${i}-${stage.path}`}
            title={stage.heading}
            headingLevel={3}
            meta={stage.steps.length ? `${stage.steps.filter((s) => s.done).length} / ${stage.steps.length}` : undefined}
            defaultOpen={hasCurrent || (!stageDone && guide.stages.length <= 3)}
            className={cx("quest-stage", hasCurrent && "has-current", stageDone && "is-done")}
          >
            {(stage.itemsRequired.length > 0 || stage.recommended.length > 0) && (
              <dl className="quest-items">
                {stage.itemsRequired.length > 0 && (
                  <div>
                    <dt>Items needed</dt>
                    <dd>
                      {stage.itemsRequired.map((item) => {
                        const p = prices?.stages[i]?.items.find((x) => x.text === item);
                        return <Tag key={item} title={p ? `${p.item}: ${formatGp(p.price)} each on the GE` : undefined}>{item}{p && p.item !== "Coins" && <span className="quest-price num">{formatGp(p.price * p.quantity)}</span>}</Tag>;
                      })}
                      {!!prices?.stages[i]?.total && <span className="quest-price-total">≈ <span className="num">{formatGp(prices.stages[i].total)}</span> on the GE</span>}
                    </dd>
                  </div>
                )}
                {stage.recommended.length > 0 && (
                  <div><dt>Recommended</dt><dd>{stage.recommended.map((item) => <Tag key={item} variant="outline">{item}</Tag>)}</dd></div>
                )}
              </dl>
            )}
            {stage.notes.map((n) => <div key={n} className="quest-note"><Markdown>{n}</Markdown></div>)}
            <Images quest={guide.quest} images={stage.images} />
            <Steps quest={guide.quest} steps={stage.steps} current={current} currentRef={currentRef} onTick={(id, value) => setDone([id], value)} />
          </Collapsible>
        );
      })}

      <Card tone="sunken" className="quest-switch">
        <h3>Another quest</h3>
        {picker}
      </Card>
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

/** How many ticked steps in a row, at the top of a stage, fold into one "Steps 1–4 ticked" line. */
const FOLD_DONE = 2;

/** A stage's steps. Ticked ones at the top fold into one line until shown; the rest follow, the current one in full. */
function Steps({ quest, steps, current, currentRef, onTick }: {
  quest: string;
  steps: QuestStep[];
  current: QuestStep | null;
  currentRef: Ref<HTMLLIElement>;
  onTick: (id: string, done: boolean) => void;
}) {
  const [showDone, setShowDone] = useState(false);
  const lead = steps.findIndex((s) => !s.done);
  // Only while the stage has steps left: a finished stage is folded away whole.
  const folded = !showDone && lead >= FOLD_DONE ? lead : 0;
  return (
    <ol className="quest-steps">
      {folded > 0 && (
        <li className="quest-steps-folded">
          <Icon name="check" size={14} strokeWidth={3} className="quest-row-tick" />
          <span>Steps {steps[0].id}–{steps[folded - 1].id} ticked</span>
          <Button size="sm" variant="ghost" onClick={() => setShowDone(true)}>Show</Button>
        </li>
      )}
      {steps.slice(folded).map((step) => (
        <Step key={step.id} ref={step === current ? currentRef : undefined} quest={quest} step={step} current={step === current} onTick={(value) => onTick(step.id, value)} />
      ))}
    </ol>
  );
}

interface StepProps {
  quest: string;
  step: QuestStep;
  current: boolean;
  onTick: (done: boolean) => void;
  ref?: Ref<HTMLLIElement>;
}

/** A guide step. The current one shows everything; others show their text, with the rest a click away; ticked ones are a line. */
function Step({ quest, step, current, onTick, ref }: StepProps) {
  const [open, setOpen] = useState(false);
  const loc = step.location;
  // Options the wiki gives only as numbers ({{Chat options|1|2|1}}) read as a key sequence; ones with words as a list.
  const said = step.chat.filter((c) => c.text);
  const keys = step.chat.filter((c) => !c.text && c.key);
  const extra = step.chat.length > 0 || step.details.length > 0 || !!loc || step.npcs.length > 0 || step.items.length > 0 || step.images.length > 0;
  const full = current || (open && !step.done);
  return (
    <li ref={ref} className={cx("quest-step", step.done && "is-done", current && "is-current", full && "is-open")} aria-current={current ? "step" : undefined}>
      <span className="step-check-wrap">
        <input type="checkbox" className="step-check" checked={step.done} aria-label={`Step ${step.id}: ${step.text}`} onChange={(e) => onTick(e.target.checked)} />
        {step.done && <Icon name="check" size={12} strokeWidth={3} className="step-check-tick" />}
      </span>
      <div className="quest-step-body">
        {current && <span className="quest-now">Current step</span>}
        <div className="quest-step-text">
          <span className="quest-step-num num">{step.id}.</span> <Markdown>{step.text}</Markdown>
        </div>
        {!current && !step.done && extra && (
          <button type="button" className="quest-step-more link-button" aria-expanded={open} onClick={() => setOpen(!open)}>
            {open ? "Less" : step.chat.length ? "Dialogue and details" : "Details"}
          </button>
        )}
        {full && keys.length > 0 && (
          <p className="quest-chat-keys" aria-label={`Dialogue options, in order: ${keys.map((c) => c.key).join(", ")}`}>
            <span className="muted">Options</span>
            {keys.map((c, i) => <kbd key={i}>{c.key}</kbd>)}
          </p>
        )}
        {full && said.length > 0 && (
          <ol className="quest-chat" aria-label="Dialogue options, in order">
            {said.map((c, i) => (
              <li key={i}><kbd>{c.key || "•"}</kbd><span>{c.text}</span></li>
            ))}
          </ol>
        )}
        {full && step.details.length > 0 && (
          <ul className="quest-sub">
            {step.details.map((d, i) => <li key={i} style={{ marginLeft: `${(d.length - d.trimStart().length) * 6}px` }}><Markdown>{d.trim()}</Markdown></li>)}
          </ul>
        )}
        {full && (loc || step.npcs.length > 0 || step.items.length > 0) && (
          <div className="quest-step-meta">
            {loc && (
              <a href={mapLink(loc)} target="_blank" rel="noopener noreferrer" title="Open on the wiki's world map">
                <Icon name="map" size={13} />
                {loc.title} · {loc.x}, {loc.y}{loc.plane ? ` · ${floor(loc.plane)}` : ""}
              </a>
            )}
            {step.npcs.filter((n) => n !== loc?.title).map((n) => (
              <a key={n} href={wikiLink(n)} target="_blank" rel="noopener noreferrer"><Icon name="user" size={13} />{n}</a>
            ))}
            {step.items.map((n) => (
              <a key={n} href={wikiLink(n)} target="_blank" rel="noopener noreferrer"><Icon name="coins" size={13} />{n}</a>
            ))}
          </div>
        )}
        {full && <Images quest={quest} images={step.images} />}
      </div>
    </li>
  );
}

/** The quest's own requirements, met or not on the account; a missing prerequisite quest can be tracked ahead of this one. */
function Requirements({ reqs, canTrack, onTrack, onOpen, isTracked }: {
  reqs: QuestRequirement[];
  canTrack: boolean;
  onTrack: (quest: string) => void;
  onOpen: (quest: string) => void;
  isTracked: (quest: string) => boolean;
}) {
  const unmet = reqs.filter((r) => r.status === "unmet").length;
  const unknown = reqs.every((r) => r.status === "unknown");
  return (
    <Collapsible
      // Opens by itself once the account's loaded and something's missing.
      key={unmet > 0 ? "missing" : "complete"}
      title="Requirements"
      headingLevel={3}
      meta={unknown ? undefined : unmet ? `${unmet} to go` : "all met"}
      defaultOpen={unmet > 0}
      className="quest-details quest-reqs"
    >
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
      {unknown && <p className="muted quest-hint">Load your name, with WikiSync or Quest State Exporter for quests, to see which of these you have.</p>}
    </Collapsible>
  );
}
