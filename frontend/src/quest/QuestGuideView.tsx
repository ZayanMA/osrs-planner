import { useEffect, useMemo, useRef, useState, type FormEvent, type Ref } from "react";
import { api, type Player, type QuestGuide, type QuestStep, type TrackingOverview } from "../api";
import { Markdown } from "../chat/Markdown";
import "../plan/plan.css";
import { Button, Card, Collapsible, Icon, Input, ProgressBar, Tag, cx, useToast } from "../ui";
import { groupLabel, loose, STATUS_TAG, statusOf, wikiLink } from "./model";
import "./quest.css";
import TrackedQuests, { type TrackingActions } from "./TrackedQuests";

interface Props {
  /** The quest whose guide is open (#quest/<name>); null for the landing page with the tracked quests (#quest). */
  quest: string | null;
  player: Player | null;
  onOpenAccount: () => void;
  /** Opens a quest's guide, or the landing page with null (updates the link). */
  onOpenQuest: (quest: string | null) => void;
  /** Starts a chat about the current step. */
  onAsk: (text: string) => void;
}

const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err));

export default function QuestGuideView({ quest, player, onOpenAccount, onOpenQuest, onAsk }: Props) {
  const toast = useToast();
  const username = player?.username;
  const [overview, setOverview] = useState<TrackingOverview | null>(null);
  const [loading, setLoading] = useState(false);

  // The tracked quests, again whenever the account changes (a quest finished in game can open a group).
  useEffect(() => {
    if (!username) return setOverview(null);
    let stale = false;
    setLoading(true);
    api.questTracking(username)
      .then((o) => !stale && setOverview(o))
      .catch((err) => !stale && toast({ tone: "danger", message: `Couldn't load your tracked quests: ${errorText(err)}` }))
      .finally(() => !stale && setLoading(false));
    return () => {
      stale = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [username, player]);

  /** Applies a change on the server and shows the overview it answers with. */
  async function change(run: (name: string) => Promise<TrackingOverview>, done?: string): Promise<boolean> {
    if (!username) {
      onOpenAccount();
      return false;
    }
    try {
      setOverview(await run(username));
      if (done) toast({ tone: "ok", message: done });
      return true;
    } catch (err) {
      toast({ tone: "danger", message: `Couldn't save that: ${errorText(err)}` });
      return false;
    }
  }

  const actions: TrackingActions = {
    track: async (q, opts) => void (await change((u) => api.trackQuest(u, q, opts), opts ? undefined : `Tracking ${q}`)),
    untrack: async (q) => void (await change((u) => api.untrackQuest(u, q))),
    moveQuest: async (q, by) => void (await change((u) => api.moveTrackedQuest(u, q, by))),
    createGroup: async (g) => void (await change((u) => api.createQuestGroup(u, g))),
    updateGroup: async (id, c) => void (await change((u) => api.updateQuestGroup(u, id, c))),
    removeGroup: async (id, untrack) => void (await change((u) => api.removeQuestGroup(u, id, untrack))),
    moveGroup: async (id, by) => void (await change((u) => api.moveQuestGroup(u, id, by))),
  };

  const questNames = useMemo(() => {
    const q = player?.quests;
    return q ? [...q.inProgress, ...q.notStarted, ...q.completed] : [];
  }, [player]);

  if (quest === null) {
    return (
      <TrackedQuests
        username={username}
        overview={overview}
        loading={loading}
        questNames={questNames}
        actions={actions}
        onOpenQuest={onOpenQuest}
        onOpenAccount={onOpenAccount}
      />
    );
  }
  return (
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
      onAsk={onAsk}
    />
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
  onAsk: (text: string) => void;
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

  const steps = useMemo(() => guide?.stages.flatMap((s) => s.steps) ?? [], [guide]);
  const current = steps.find((s) => !s.done) ?? null;
  const done = steps.filter((s) => s.done).length;
  const status = guide ? statusOf(player, guide.quest) : null;
  const tracked = guide ? overview?.quests.find((q) => loose(q.quest) === loose(guide.quest)) : undefined;
  const group = tracked && overview ? groupLabel(overview.groups, tracked.group) : undefined;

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
          </div>
        </div>
        <div className="quest-progress">
          <span className="quest-count num">{done} / {guide.total}</span>
          <ProgressBar label="Steps ticked" value={done} max={guide.total || 1} valueText={`${done} of ${guide.total} steps ticked`} tone={allDone ? "ok" : "accent"} />
        </div>
        <div className="plan-actions">
          {username && !tracked && <Button size="sm" variant="primary" icon="listChecks" onClick={() => actions.track(guide.quest)}>Track this quest</Button>}
          {tracked && <Button size="sm" variant="ghost" onClick={() => actions.untrack(guide.quest)}>Stop tracking</Button>}
          {current && <Button size="sm" icon="chat" onClick={() => onAsk(`I'm on step ${current.id} of ${guide.quest}. What do I do next?`)}>Ask about this step</Button>}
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

      {guide.details && (
        <Collapsible title="Requirements and items" headingLevel={3} defaultOpen={false} className="quest-details">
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
            defaultOpen={!stageDone || hasCurrent}
            className={cx("quest-stage", hasCurrent && "has-current", stageDone && "is-done")}
          >
            {(stage.itemsRequired.length > 0 || stage.recommended.length > 0) && (
              <dl className="quest-items">
                {stage.itemsRequired.length > 0 && (
                  <div><dt>Items needed</dt><dd>{stage.itemsRequired.map((item) => <Tag key={item}>{item}</Tag>)}</dd></div>
                )}
                {stage.recommended.length > 0 && (
                  <div><dt>Recommended</dt><dd>{stage.recommended.map((item) => <Tag key={item} variant="outline">{item}</Tag>)}</dd></div>
                )}
              </dl>
            )}
            {stage.notes.map((n) => <div key={n} className="quest-note"><Markdown>{n}</Markdown></div>)}
            <Images quest={guide.quest} images={stage.images} />
            <ol className="quest-steps">
              {stage.steps.map((step) => (
                <Step
                  key={step.id}
                  ref={step === current ? currentRef : undefined}
                  quest={guide.quest}
                  step={step}
                  current={step === current}
                  onTick={(value) => setDone([step.id], value)}
                />
              ))}
            </ol>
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

interface StepProps {
  quest: string;
  step: QuestStep;
  current: boolean;
  onTick: (done: boolean) => void;
  ref?: Ref<HTMLLIElement>;
}

function Step({ quest, step, current, onTick, ref }: StepProps) {
  const loc = step.location;
  return (
    <li ref={ref} className={cx("quest-step", step.done && "is-done", current && "is-current")} aria-current={current ? "step" : undefined}>
      <span className="step-check-wrap">
        <input type="checkbox" className="step-check" checked={step.done} aria-label={`Step ${step.id}: ${step.text}`} onChange={(e) => onTick(e.target.checked)} />
        {step.done && <Icon name="check" size={12} strokeWidth={3} className="step-check-tick" />}
      </span>
      <div className="quest-step-body">
        {current && <span className="quest-now">Current step</span>}
        <div className="quest-step-text"><span className="quest-step-num num">{step.id}.</span> <Markdown>{step.text}</Markdown></div>
        {step.chat.length > 0 && (
          <ol className="quest-chat" aria-label="Dialogue options, in order">
            {step.chat.map((c, i) => (
              <li key={i}><kbd>{c.key || "•"}</kbd><span>{c.text}</span></li>
            ))}
          </ol>
        )}
        {step.details.length > 0 && (
          <ul className="quest-sub">
            {step.details.map((d, i) => <li key={i} style={{ marginLeft: `${(d.length - d.trimStart().length) * 6}px` }}><Markdown>{d.trim()}</Markdown></li>)}
          </ul>
        )}
        {(loc || step.npcs.length > 0 || step.items.length > 0) && (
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
        <Images quest={quest} images={step.images} />
      </div>
    </li>
  );
}
