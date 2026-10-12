import { useEffect, useRef, useState, type FormEvent } from "react";
import { api, type Plan, type PlanCheck, type PlanStep } from "./api";

interface Props {
  planId: string;
  /** The plan changed (ticked, renamed, seen): the sidebar's counts need refreshing. */
  onChanged: () => void;
  onDeleted: () => void;
  onDiscuss: (plan: Plan) => void;
}

/** Player data is cached for 5 minutes on the server, so checking more often than this finds nothing new. */
const POLL_MS = 3 * 60_000;
/** How long a step that just ticked itself stays highlighted. */
const FRESH_MS = 2600;

const reducedMotion = () => window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;

function describeCheck(c: PlanCheck): string {
  switch (c.type) {
    case "skill": return `${c.level} ${c.skill}`;
    case "combat": return `Combat level ${c.level}`;
    case "quest_points": return `${c.points} quest points`;
    case "quest": return c.quest;
    case "diary": return `${c.area} ${c.tier} diary`;
  }
}

/** Counts up to value over a moment, or jumps straight there with reduced motion. */
function useCountUp(value: number): number {
  const [shown, setShown] = useState(value);
  const from = useRef(value);
  useEffect(() => {
    const start = from.current;
    from.current = value;
    if (start === value || reducedMotion()) return setShown(value);
    const began = performance.now();
    let frame = 0;
    const tick = (now: number) => {
      const t = Math.min(1, (now - began) / 700);
      setShown(Math.round(start + (value - start) * (1 - (1 - t) ** 3)));
      if (t < 1) frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(frame);
  }, [value]);
  return shown;
}

export default function PlanView({ planId, onChanged, onDeleted, onDiscuss }: Props) {
  const [plan, setPlan] = useState<Plan | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  // Steps that just ticked themselves, highlighted for a moment.
  const [fresh, setFresh] = useState<Set<string>>(new Set());
  const [notice, setNotice] = useState<string | null>(null);
  const [renaming, setRenaming] = useState(false);
  const [titleDraft, setTitleDraft] = useState("");
  const [editingName, setEditingName] = useState(false);
  const [nameDraft, setNameDraft] = useState("");
  // Auto-done ids as of the last load, to spot steps that flip while the plan is open.
  const known = useRef<Set<string> | null>(null);
  const current = useRef(planId);

  /** Shows a newly loaded copy of the plan, highlighting steps that ticked themselves since the last one. */
  function show(next: Plan, announce?: (count: number) => string) {
    if (current.current !== next.id) return;
    const auto = next.steps.filter((s) => s.autoDone).map((s) => s.id);
    // First load: what's new since the player last looked. After that: what flipped while it was open.
    const flipped = known.current === null ? next.newAutoDone.map((s) => s.id) : auto.filter((id) => !known.current!.has(id));
    known.current = new Set(auto);
    setPlan(next);
    if (flipped.length) {
      setFresh(new Set(flipped));
      setTimeout(() => setFresh(new Set()), FRESH_MS);
      if (announce) setNotice(announce(flipped.length));
    }
    const seen = new Set(next.seenAutoDone);
    if (auto.length !== seen.size || auto.some((id) => !seen.has(id))) {
      api.markPlanSeen(next.id, auto).then(onChanged, () => {});
    }
  }

  async function load(announce?: (count: number) => string) {
    setRefreshing(true);
    try {
      show(await api.plan(planId), announce);
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setRefreshing(false);
    }
  }

  useEffect(() => {
    current.current = planId;
    known.current = null;
    setPlan(null);
    setNotice(null);
    setRenaming(false);
    setEditingName(false);
    load();
    const timer = setInterval(() => {
      if (document.visibilityState === "visible") load();
    }, POLL_MS);
    return () => clearInterval(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [planId]);

  const done = useCountUp(plan?.progress.done ?? 0);

  if (!plan) {
    return <main className="plan">{error ? <p className="error">{error}</p> : <p className="muted">Loading plan…</p>}</main>;
  }

  async function act(change: Promise<Plan>, announce?: (count: number) => string) {
    try {
      show(await change, announce);
      setError(null);
      onChanged();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  function tick(step: PlanStep, value: boolean) {
    // Show the tick straight away; the server's copy replaces it.
    setPlan((p) => p && { ...p, steps: p.steps.map((s) => (s.id === step.id ? { ...s, done: value } : s)) });
    act(api.tickStep(plan!.id, step.id, value));
  }

  function rename(e?: FormEvent) {
    e?.preventDefault();
    setRenaming(false);
    const title = titleDraft.trim();
    if (title && title !== plan!.title) act(api.updatePlan(plan!.id, { title }));
  }

  function changeName(e: FormEvent) {
    e.preventDefault();
    const username = nameDraft.trim();
    setEditingName(false);
    if (!username || username === plan!.username) return;
    setNotice(null);
    act(api.updatePlan(plan!.id, { username }), (n) => `${n} step${n === 1 ? " is" : "s are"} already done on ${username}'s account.`);
  }

  const byId = new Map(plan.steps.map((s) => [s.id, s]));
  const pct = plan.progress.total ? (plan.progress.done / plan.progress.total) * 100 : 0;
  const canCheck = plan.account?.found;

  return (
    <main className="plan">
      <header className="plan-head">
        {renaming ? (
          <form onSubmit={rename}>
            <input autoFocus value={titleDraft} maxLength={80} aria-label="Plan title" onChange={(e) => setTitleDraft(e.target.value)} onBlur={() => rename()}
              onKeyDown={(e) => e.key === "Escape" && setRenaming(false)} />
          </form>
        ) : (
          <h2 onDoubleClick={() => (setTitleDraft(plan.title), setRenaming(true))}>{plan.title}</h2>
        )}
        {plan.goal.trim().toLowerCase() !== plan.title.trim().toLowerCase() && <p className="plan-goal">{plan.goal}</p>}

        <div className="plan-account">
          {editingName ? (
            <form onSubmit={changeName}>
              <input autoFocus value={nameDraft} maxLength={12} placeholder="RuneScape name" aria-label="Account to track" onChange={(e) => setNameDraft(e.target.value)}
                onKeyDown={(e) => e.key === "Escape" && setEditingName(false)} />
              <button type="submit">Track</button>
              <button type="button" className="secondary" onClick={() => setEditingName(false)}>Cancel</button>
            </form>
          ) : (
            <>
              <span>
                {plan.username ? <>Tracking <strong>{plan.username}</strong></> : "Not tracking an account"}
                {plan.account && !plan.account.found && <span className="warn-text"> · {plan.account.error}</span>}
                {plan.account?.found && !plan.account.wikisync && <span className="warn-text"> · no WikiSync data, so quests and diaries are ticked by hand</span>}
              </span>
              <button className="link-button" onClick={() => (setNameDraft(plan.username ?? ""), setEditingName(true))}>Change</button>
            </>
          )}
        </div>

        <div className="plan-progress" aria-label={`${plan.progress.done} of ${plan.progress.total} steps done`}>
          <div className="bar"><div style={{ width: `${pct}%` }} /></div>
          <span className="count">{done} / {plan.progress.total}</span>
        </div>

        <div className="plan-actions">
          <button className="secondary" onClick={() => load()} disabled={refreshing}>{refreshing ? "Checking…" : "Refresh from account"}</button>
          <button className="secondary" onClick={() => onDiscuss(plan)}>Discuss in chat</button>
          <button className="secondary" onClick={() => (setTitleDraft(plan.title), setRenaming(true))}>Rename</button>
          <button
            className="secondary danger"
            onClick={async () => {
              if (!window.confirm(`Delete the plan "${plan.title}"? This can't be undone.`)) return;
              try {
                await api.deletePlan(plan.id);
                onDeleted();
              } catch (err) {
                setError(err instanceof Error ? err.message : String(err));
              }
            }}
          >
            Delete
          </button>
        </div>
      </header>

      {notice && (
        <p className="notice plan-notice">
          <span>{notice}</span>
          <button className="icon-button" aria-label="Dismiss" title="Dismiss" onClick={() => setNotice(null)}>✕</button>
        </p>
      )}
      {error && <p className="error">{error}</p>}

      <ol className="plan-steps">
        {plan.steps.map((s) => {
          const ticked = s.done || s.autoDone;
          const blocked = !ticked && s.blockedBy.length > 0;
          const cls = ["plan-step", ticked && "done", blocked && "blocked", fresh.has(s.id) && "fresh"].filter(Boolean).join(" ");
          return (
            <li key={s.id} className={cls}>
              <label className="check">
                <input
                  type="checkbox"
                  checked={ticked}
                  disabled={s.autoDone}
                  onChange={(e) => tick(s, e.target.checked)}
                  aria-describedby={`why-${s.id}`}
                />
                <span className="text">{s.text}</span>
              </label>
              <div className="meta" id={`why-${s.id}`}>
                {s.autoDone && <span className="tag ok">✓ Done on your account</span>}
                {s.check && !s.autoDone && s.checkStatus === "unmet" && <span className="tag">Checks {describeCheck(s.check)} on your account</span>}
                {s.check && s.checkStatus === "unknown" && canCheck && <span className="tag warn">{s.checkNote ?? "Can't check: tick by hand"}</span>}
                {blocked && <span className="tag blocked">Blocked by {s.blockedBy.map((id) => byId.get(id)?.text ?? id).join(", ")}</span>}
              </div>
              {s.notes && <p className="notes">{s.notes}</p>}
              {!!s.sources?.length && (
                <ul className="step-sources">
                  {s.sources.map((src) => (
                    <li key={src.url}><a href={src.url} target="_blank" rel="noopener noreferrer">{src.title}</a></li>
                  ))}
                </ul>
              )}
            </li>
          );
        })}
      </ol>
    </main>
  );
}
