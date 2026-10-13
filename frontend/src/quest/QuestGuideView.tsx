import { useEffect, useMemo, useRef, useState, type FormEvent, type Ref } from "react";
import { api, type Player, type QuestGuide, type QuestStep } from "../api";
import { Markdown } from "../chat/Markdown";
import "../plan/plan.css";
import { Button, Card, Collapsible, Icon, Input, ProgressBar, Tag, cx, useToast } from "../ui";
import "./quest.css";

interface Props {
  /** A quest to show from the link (#quest/<name>); otherwise the player's active quest. */
  quest: string | null;
  player: Player | null;
  onOpenAccount: () => void;
  /** Opens another quest's guide (updates the link). */
  onOpenQuest: (quest: string | null) => void;
  /** Starts a chat about the current step. */
  onAsk: (text: string) => void;
}

type Status = "completed" | "in progress" | "not started";

const loose = (s: string) => s.toLowerCase().replace(/[^a-z0-9]+/g, " ").trim();

/** What the account's live quest data (Quest State Exporter or WikiSync) says about a quest. */
function statusOf(player: Player | null, quest: string): Status | null {
  const q = player?.quests;
  if (!q) return null;
  const has = (list: string[]) => list.some((x) => loose(x) === loose(quest));
  return has(q.completed) ? "completed" : has(q.inProgress) ? "in progress" : has(q.notStarted) ? "not started" : null;
}

const STATUS_TAG = {
  completed: { tone: "ok", icon: "check", label: "Completed in game" },
  "in progress": { tone: "warn", icon: "sparkle", label: "Started in game" },
  "not started": { tone: "neutral", icon: undefined, label: "Not started in game" },
} as const;

const ordinal = (n: number) => `${n}${n % 100 >= 11 && n % 100 <= 13 ? "th" : ["th", "st", "nd", "rd"][n % 10] ?? "th"}`;
const floor = (plane: number) => (plane === 0 ? "ground floor" : `${ordinal(plane)} floor (UK)`);

/** The wiki's interactive map at a point: zoom/plane/map/x/y. */
const mapLink = (l: NonNullable<QuestStep["location"]>) => `https://maps.runescape.wiki/osrs/#3/${l.plane}/${l.mapId ?? 0}/${l.x}/${l.y}`;
const wikiLink = (page: string) => `https://oldschool.runescape.wiki/w/${encodeURIComponent(page.replace(/ /g, "_"))}`;

export default function QuestGuideView({ quest, player, onOpenAccount, onOpenQuest, onAsk }: Props) {
  const toast = useToast();
  const username = player?.username;
  const [guide, setGuide] = useState<QuestGuide | null>(null);
  const [active, setActive] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [pick, setPick] = useState("");
  const currentRef = useRef<HTMLLIElement>(null);
  const scrolledFor = useRef<string | null>(null);

  async function load() {
    setLoading(true);
    setError(null);
    // Opening another quest: don't leave the last one on screen while this one loads.
    if (quest && guide && loose(quest) !== loose(guide.quest)) setGuide(null);
    try {
      if (username) {
        const t = await api.questTracking(username);
        setActive(t.active);
        const shown = quest ?? t.active;
        if (!shown) setGuide(null);
        else if (t.guide && t.active && loose(shown) === loose(t.active)) setGuide(t.guide);
        else {
          // Another quest than the tracked one: its ticks, if any, come from the tracking file.
          const g = await api.questGuide(shown);
          const done = new Set(t.quests[g.quest]?.done ?? []);
          setGuide({ ...g, stages: g.stages.map((s) => ({ ...s, steps: s.steps.map((st) => ({ ...st, done: done.has(st.id) })) })) });
        }
      } else {
        setActive(null);
        setGuide(quest ? await api.questGuide(quest) : null);
      }
    } catch (err) {
      setGuide(null);
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [quest, username]);

  const steps = useMemo(() => guide?.stages.flatMap((s) => s.steps) ?? [], [guide]);
  const current = steps.find((s) => !s.done) ?? null;
  const done = steps.filter((s) => s.done).length;
  const status = guide ? statusOf(player, guide.quest) : null;
  const tracking = !!guide && !!active && loose(active) === loose(guide.quest);

  // Bring the current step into view once per guide, not on every tick.
  useEffect(() => {
    if (!guide || scrolledFor.current === guide.quest) return;
    scrolledFor.current = guide.quest;
    currentRef.current?.scrollIntoView({ block: "center", behavior: "auto" });
  }, [guide]);

  function setDone(ids: string[], value: boolean) {
    if (!guide) return;
    const set = new Set(ids);
    // Show the tick straight away; put it back if saving fails.
    const before = guide;
    setGuide({ ...guide, stages: guide.stages.map((s) => ({ ...s, steps: s.steps.map((st) => (set.has(st.id) ? { ...st, done: value } : st)) })) });
    if (!username) return;
    api.tickQuestSteps(username, guide.quest, ids, value).catch((err) => {
      setGuide(before);
      toast({ tone: "danger", message: `Couldn't save that: ${err instanceof Error ? err.message : String(err)}` });
    });
  }

  async function track(name: string | null) {
    if (!username) return onOpenAccount();
    try {
      await api.setActiveQuest(username, name);
      if (name) onOpenQuest(null);
      await load();
    } catch (err) {
      toast({ tone: "danger", message: `Couldn't change the tracked quest: ${err instanceof Error ? err.message : String(err)}` });
    }
  }

  function submitPick(e: FormEvent) {
    e.preventDefault();
    const name = pick.trim();
    if (!name) return;
    setPick("");
    if (username) track(name);
    else onOpenQuest(name);
  }

  const questNames = useMemo(() => {
    const q = player?.quests;
    return q ? [...q.inProgress, ...q.notStarted, ...q.completed] : [];
  }, [player]);

  const picker = (
    <form className="quest-pick" onSubmit={submitPick}>
      <label className="sr-only" htmlFor="quest-pick">Quest</label>
      <Input id="quest-pick" size="sm" list="quest-pick-list" placeholder="Quest name, e.g. Dragon Slayer I" value={pick} onChange={(e) => setPick(e.target.value)} />
      <datalist id="quest-pick-list">
        {questNames.map((q) => <option key={q} value={q} />)}
      </datalist>
      <Button type="submit" size="sm" variant={guide ? "secondary" : "primary"}>{username ? "Track" : "Open guide"}</Button>
    </form>
  );

  if (loading && !guide) return <section className="quest-view"><p className="plan-loading">Loading the quest guide…</p></section>;

  if (!guide) {
    return (
      <section className="quest-view" aria-label="Quest guide">
        <div className="quest-empty">
          <Icon name="book" size={22} />
          <h2>{error ? "No guide for that quest" : "Pick a quest to follow"}</h2>
          <p className="muted">
            {error ?? "Follow a quest's quick guide from the local wiki copy step by step: where to go, who to talk to, which dialogue options to pick and what to bring."}
          </p>
          {picker}
          {!username && <p className="muted quest-hint">Load your name in the account panel to save your progress and see whether you've started the quest. <Button size="sm" variant="ghost" onClick={onOpenAccount}>Load name</Button></p>}
        </div>
      </section>
    );
  }

  const allDone = guide.total > 0 && done >= guide.total;
  return (
    <section className="quest-view" aria-label={`${guide.quest} quest guide`}>
      <header className="quest-head">
        <div className="quest-head-main">
          <span className="plan-eyebrow">{tracking ? "Tracking" : "Quest guide"}</span>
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
          {username && !tracking && <Button size="sm" variant="primary" icon="listChecks" onClick={() => track(guide.quest)}>Track this quest</Button>}
          {tracking && <Button size="sm" variant="ghost" onClick={() => track(null)}>Stop tracking</Button>}
          {current && <Button size="sm" icon="chat" onClick={() => onAsk(`I'm on step ${current.id} of ${guide.quest}. What do I do next?`)}>Ask about this step</Button>}
        </div>
        {!username && (
          <p className="muted quest-hint">Ticks aren't saved until you load your name. <Button size="sm" variant="ghost" onClick={onOpenAccount}>Load name</Button></p>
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
