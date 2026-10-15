import { useEffect, useMemo, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import { api, type Plan, type PlanEdit, type PlanStep } from "./api";
import { StepEditor, type StepDraft } from "./plan/StepEditor";
import { StepRow } from "./plan/StepRow";
import { groupNames, groupSteps, isAvailable, isDone, timeAgo, type Layout, type StepGroup } from "./plan/model";
import "./plan/plan.css";
import { useOptionalTracking } from "./quest/tracking";
import {
  Button, Card, Collapsible, Input, Menu, ProgressBar, ProgressRing, SegmentedControl, Switch, cx, useConfirm, useToast,
  type MenuItem,
} from "./ui";

interface Props {
  planId: string;
  /** The plan changed (ticked, renamed, seen): the sidebar's counts need refreshing. */
  onChanged: () => void;
  onDeleted: () => void;
  onDiscuss: (plan: Plan) => void;
  /** Opens a quest's guide, or the tracked quests with null. */
  onOpenQuest: (quest: string | null) => void;
}

/** Player data is cached for 5 minutes on the server, so checking more often than this finds nothing new. */
const POLL_MS = 3 * 60_000;
/** How long a step that just ticked itself stays highlighted. */
const FRESH_MS = 2600;
/** How many steps the Up next box shows. */
const UP_NEXT = 3;
/** How many steps a group lists before "Show all": ready ones sort first, so these are what matters. */
const GROUP_SHOWN = 5;
const PREFS_KEY = "osrs-planner.plan-view";

const reducedMotion = () => window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;

interface Prefs { layout: Layout; hideDone: boolean }

function loadPrefs(): Prefs {
  try {
    const p = JSON.parse(localStorage.getItem(PREFS_KEY) ?? "{}") as Partial<Prefs>;
    return { layout: p.layout === "order" ? "order" : "kind", hideDone: p.hideDone === true };
  } catch {
    return { layout: "kind", hideDone: false };
  }
}

function savePrefs(p: Prefs) {
  try {
    localStorage.setItem(PREFS_KEY, JSON.stringify(p));
  } catch {
    // Private mode or storage full: the choice just isn't remembered.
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

/** Re-renders every half minute so "checked 2 min ago" stays true. */
function useNow(): number {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 30_000);
    return () => clearInterval(timer);
  }, []);
  return now;
}

/** Whether a media query matches, following changes (the ring is smaller on phones). */
function useMedia(query: string): boolean {
  const [matches, setMatches] = useState(() => window.matchMedia?.(query).matches ?? false);
  useEffect(() => {
    const list = window.matchMedia?.(query);
    if (!list) return;
    const onChange = () => setMatches(list.matches);
    onChange();
    list.addEventListener("change", onChange);
    return () => list.removeEventListener("change", onChange);
  }, [query]);
  return matches;
}

const dateFormat =new Intl.DateTimeFormat(undefined, { day: "numeric", month: "short", year: "numeric" });
const timeFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;

type Editing = { mode: "edit"; id: string } | { mode: "add"; groupKey: string; group?: string; after?: string } | null;

const draftOf = (s?: PlanStep, group?: string): StepDraft => ({
  text: s?.text ?? "",
  method: s?.method ?? "",
  group: s?.group ?? group ?? "",
  notes: s?.notes ?? "",
});

export default function PlanView({ planId, onChanged, onDeleted, onDiscuss, onOpenQuest }: Props) {
  const toast = useToast();
  const tracking = useOptionalTracking();
  const confirm = useConfirm();
  const now = useNow();
  const narrow = useMedia("(max-width: 560px)");
  const [plan, setPlan] = useState<Plan | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  // Steps that just ticked themselves, highlighted for a moment.
  const [fresh, setFresh] = useState<Set<string>>(new Set());
  // The step a "Waiting on" link just jumped to.
  const [flash, setFlash] = useState<string | null>(null);
  const [renaming, setRenaming] = useState(false);
  const [titleDraft, setTitleDraft] = useState("");
  const [editingName, setEditingName] = useState(false);
  const [nameDraft, setNameDraft] = useState("");
  const [prefs, setPrefs] = useState(loadPrefs);
  // Groups the player opened or closed; others are open while they have steps left.
  const [openGroups, setOpenGroups] = useState<Record<string, boolean>>({});
  const [editing, setEditing] = useState<Editing>(null);
  // Groups listing every step rather than the first few.
  const [fullGroups, setFullGroups] = useState<Record<string, boolean>>({});
  // Steps whose details are open.
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  // Auto-done ids as of the last load, to spot steps that flip while the plan is open.
  const known = useRef<Set<string> | null>(null);
  const current = useRef(planId);
  // A step to scroll to (and focus) once the render that opens its group is on screen.
  const pendingJump = useRef<string | null>(null);
  // A step whose checkbox should keep focus after a reorder moves it.
  const pendingFocus = useRef<string | null>(null);

  function updatePrefs(change: Partial<Prefs>) {
    setPrefs((p) => {
      const next = { ...p, ...change };
      savePrefs(next);
      return next;
    });
  }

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
      if (announce) toast({ message: announce(flipped.length), tone: "ok" });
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
    setRenaming(false);
    setEditingName(false);
    setEditing(null);
    setOpenGroups({});
    setFullGroups({});
    setExpanded(new Set());
    load();
    const timer = setInterval(() => {
      if (document.visibilityState === "visible") load();
    }, POLL_MS);
    return () => clearInterval(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [planId]);

  // After a render: finish a jump to a blocking step, or put focus back on a step that moved.
  useEffect(() => {
    const jump = pendingJump.current;
    if (jump) {
      pendingJump.current = null;
      const el = document.getElementById(`step-${jump}`);
      if (el) {
        el.scrollIntoView({ block: "center", behavior: reducedMotion() ? "auto" : "smooth" });
        el.querySelector<HTMLElement>(".step-check")?.focus({ preventScroll: true });
        setFlash(jump);
        setTimeout(() => setFlash((f) => (f === jump ? null : f)), 1600);
      }
    }
    const focus = pendingFocus.current;
    if (focus) {
      pendingFocus.current = null;
      document.querySelector<HTMLElement>(`#step-${CSS.escape(focus)} .step-check`)?.focus();
    }
  });

  const done = useCountUp(plan?.progress.done ?? 0);
  const groups = useMemo(() => (plan ? groupSteps(plan.steps, prefs.layout) : []), [plan, prefs.layout]);

  if (!plan) {
    return (
      <main className="plan-view">
        {error ? <p className="plan-error" role="alert">{error}</p> : <p className="plan-loading">Loading plan…</p>}
      </main>
    );
  }
  const p = plan;

  function fail(err: unknown) {
    toast({ message: err instanceof Error ? err.message : String(err), tone: "danger" });
  }

  async function act(change: Promise<Plan>, announce?: (count: number) => string): Promise<boolean> {
    try {
      show(await change, announce);
      setError(null);
      onChanged();
      return true;
    } catch (err) {
      fail(err);
      return false;
    }
  }

  async function edit(change: PlanEdit, done?: string): Promise<boolean> {
    try {
      const next = await api.editPlan(p.id, change);
      show(next);
      onChanged();
      if (next.warnings?.length) toast({ message: next.warnings.join(" "), tone: "neutral" });
      else if (done) toast({ message: done, tone: "ok" });
      return true;
    } catch (err) {
      fail(err);
      return false;
    }
  }

  function tick(step: PlanStep, value: boolean) {
    // Show the tick straight away; the server's copy replaces it.
    setPlan((cur) => cur && { ...cur, steps: cur.steps.map((s) => (s.id === step.id ? { ...s, done: value } : s)) });
    act(api.tickStep(p.id, step.id, value));
  }

  function rename(e?: FormEvent) {
    e?.preventDefault();
    setRenaming(false);
    const title = titleDraft.trim();
    if (title && title !== p.title) act(api.updatePlan(p.id, { title }));
  }

  function changeName(e: FormEvent) {
    e.preventDefault();
    const username = nameDraft.trim();
    setEditingName(false);
    if (!username || username === p.username) return;
    act(api.updatePlan(p.id, { username }), (n) => `${plural(n, "step")} ${n === 1 ? "is" : "are"} already done on ${username}'s account.`);
  }

  async function remove() {
    const ok = await confirm({
      title: "Delete this plan?",
      body: `“${p.title}” and its ${plural(p.steps.length, "step")} will be deleted. This can't be undone.`,
      confirmLabel: "Delete plan",
      danger: true,
    });
    if (!ok) return;
    try {
      await api.deletePlan(p.id);
      toast({ message: `Deleted “${p.title}”`, tone: "ok" });
      onDeleted();
    } catch (err) {
      fail(err);
    }
  }

  const byId = new Map(p.steps.map((s) => [s.id, s]));
  const groupOf = new Map(groups.flatMap((g) => g.steps.map((s) => [s.id, g.key] as const)));
  const available = p.steps.filter(isAvailable);
  const complete = p.progress.total > 0 && p.progress.done === p.progress.total;
  const canCheck = !!p.account?.found;
  const isOpen = (g: StepGroup) => openGroups[g.key] ?? g.done < g.total;

  function jump(id: string) {
    const key = groupOf.get(id);
    if (key) {
      setOpenGroups((o) => ({ ...o, [key]: true }));
      setFullGroups((o) => ({ ...o, [key]: true }));
    }
    pendingJump.current = id;
    // Opening the group re-renders; if it was open already, force the render that runs the jump.
    setFlash(null);
  }

  function setStepExpanded(id: string, open: boolean) {
    setExpanded((cur) => {
      const next = new Set(cur);
      if (open) next.add(id);
      else next.delete(id);
      return next;
    });
  }

  function move(step: PlanStep, by: -1 | 1) {
    const ids = p.steps.map((s) => s.id);
    const at = ids.indexOf(step.id);
    const to = at + by;
    if (to < 0 || to >= ids.length) return;
    [ids[at], ids[to]] = [ids[to], ids[at]];
    pendingFocus.current = step.id;
    setPlan((cur) => cur && { ...cur, steps: ids.map((id) => byId.get(id)!) });
    edit({ order: ids });
  }

  /** Tracks the plan's quests in the quest guide as a group, then shows them there. */
  async function trackQuests() {
    try {
      const made = await api.trackPlanQuests(p.id);
      tracking?.reload();
      const n = made.stages.reduce((sum, s) => sum + s.quests.length, 0);
      const left = made.skipped.length ? `; left out ${made.skipped.map((s) => `${s.quest} (${s.reason})`).join(", ")}` : "";
      toast({ tone: "ok", message: `Tracking ${plural(n, "quest")} in “${made.group.name}”${made.stages.length > 1 ? ` in ${made.stages.length} stages` : ""}${left}` });
      onOpenQuest(null);
    } catch (err) {
      fail(err);
    }
  }

  async function removeStep(step: PlanStep) {
    const ok = await confirm({ title: "Remove this step?", body: `“${step.text}” will be taken off the plan.`, confirmLabel: "Remove step", danger: true });
    if (ok) edit({ remove: [step.id] }, "Step removed");
  }

  async function saveStep(step: PlanStep, d: StepDraft) {
    const ok = await edit({ edit: [{ id: step.id, text: d.text, method: d.method || null, group: d.group || null, notes: d.notes || null }] }, "Step saved");
    if (ok) {
      setEditing(null);
      pendingFocus.current = step.id;
    }
  }

  async function addStep(d: StepDraft, after?: string) {
    const ok = await edit({ add: [{ text: d.text, method: d.method || undefined, group: d.group || undefined, notes: d.notes || undefined, after }] }, "Step added");
    if (ok) setEditing(null);
  }

  function stepActions(step: PlanStep): MenuItem[] {
    const index = p.steps.indexOf(step);
    const items: MenuItem[] = [{ label: "Edit step", icon: "pencil", onSelect: () => setEditing({ mode: "edit", id: step.id }) }];
    const c = step.check;
    if (c?.type === "quest" && (tracking?.hasGuide(c.quest) ?? true)) items.unshift({ label: "Open guide", icon: "book", onSelect: () => onOpenQuest(c.quest) });
    if (prefs.layout === "order") {
      items.push(
        { label: "Move up", icon: "arrowUp", onSelect: () => move(step, -1), disabled: index <= 0 },
        { label: "Move down", icon: "chevronDown", onSelect: () => move(step, 1), disabled: index >= p.steps.length - 1 },
      );
    }
    items.push({ label: "Remove step", icon: "trash", danger: true, onSelect: () => removeStep(step) });
    return items;
  }

  /** Alt+Up / Alt+Down move a step while the plan is shown in order. */
  function reorderKeys(step: PlanStep) {
    if (prefs.layout !== "order") return undefined;
    return (e: KeyboardEvent<HTMLLIElement>) => {
      if (!e.altKey || (e.key !== "ArrowUp" && e.key !== "ArrowDown")) return;
      e.preventDefault();
      move(step, e.key === "ArrowUp" ? -1 : 1);
    };
  }

  function addButton(g: StepGroup) {
    const phase = g.key.startsWith("phase:") && g.title !== "Other steps" ? g.title : undefined;
    // New steps go after the group's last step in plan order, so a phase stays together.
    const last = [...p.steps].reverse().find((s) => groupOf.get(s.id) === g.key);
    return (
      <Button
        variant="ghost"
        size="sm"
        icon="plus"
        className="plan-add-step"
        onClick={() => setEditing({ mode: "add", groupKey: g.key, group: phase, after: g.key === "order" ? undefined : last?.id })}
      >
        Add a step{phase ? ` to ${phase}` : ""}
      </Button>
    );
  }

  const names = groupNames(p.steps);
  const editorFor = (step?: PlanStep, group?: string) => ({
    showMethod: step ? step.check?.type === "skill" || !!step.method : false,
    showGroup: !step?.check,
    groupOptions: names,
    initial: draftOf(step, group),
  });

  const showAddForm = (key: string) => editing?.mode === "add" && editing.groupKey === key;
  const addForm = (key: string) =>
    editing?.mode === "add" && editing.groupKey === key ? (
      <StepEditor
        heading="Add a step"
        saveLabel="Add step"
        {...editorFor(undefined, editing.group)}
        onSave={(d) => addStep(d, editing.after)}
        onCancel={() => setEditing(null)}
      />
    ) : null;

  const next = available.slice(0, UP_NEXT);
  const hasQuests = p.steps.some((s) => s.check?.type === "quest" && !s.autoDone);
  // The plan's quests left to do, and how many of them the quest tracker already has.
  const planQuests = p.steps.flatMap((s) => (s.check?.type === "quest" && !isDone(s) ? [s.check.quest] : []));
  const trackedCount = tracking ? planQuests.filter((q) => tracking.isTracked(q)).length : 0;
  const someTracked = trackedCount > 0;
  const allTracked = planQuests.length > 0 && trackedCount === planQuests.length;
  const checkedAt = p.account?.checkedAt;
  const syncedAt = p.account?.syncedAt;

  return (
    <main className="plan-view">
      <Card as="section" padding="md" className="plan-head" aria-labelledby="plan-title">
        <div className="plan-head-top">
          <div className="plan-eyebrow">Plan · made {dateFormat.format(new Date(p.createdAt))}</div>
          {renaming ? (
            <form className="plan-inline-form" onSubmit={rename}>
              <Input
                autoFocus
                value={titleDraft}
                maxLength={80}
                aria-label="Plan title"
                onChange={(e) => setTitleDraft(e.target.value)}
                onBlur={() => rename()}
                onKeyDown={(e) => e.key === "Escape" && setRenaming(false)}
              />
            </form>
          ) : (
            <h2 id="plan-title" className="plan-title" onDoubleClick={() => (setTitleDraft(p.title), setRenaming(true))}>{p.title}</h2>
          )}
          {p.goal.trim().toLowerCase() !== p.title.trim().toLowerCase() && <p className="plan-goal">{p.goal}</p>}
        </div>

        <div className="plan-head-bottom">
          {editingName ? (
            <form className="plan-inline-form" onSubmit={changeName}>
              <Input
                autoFocus
                size="sm"
                value={nameDraft}
                maxLength={12}
                placeholder="RuneScape name"
                aria-label="Account to track"
                onChange={(e) => setNameDraft(e.target.value)}
                onKeyDown={(e) => e.key === "Escape" && setEditingName(false)}
              />
              <Button type="submit" size="sm" variant="primary">Track</Button>
              <Button size="sm" onClick={() => setEditingName(false)}>Cancel</Button>
            </form>
          ) : (
            <div className="plan-account">
              {p.username ? (
                <span className="plan-account-chip">
                  <span className={cx("plan-account-dot", canCheck ? "is-ok" : "is-warn")} aria-hidden />
                  {p.username}
                </span>
              ) : (
                <span>Not tracking an account</span>
              )}
              {checkedAt && (
                <span title={`Levels fetched ${timeFormat.format(new Date(checkedAt))}`}>Checked {timeAgo(checkedAt, now)}</span>
              )}
              {syncedAt && (
                <span title={`WikiSync data from ${timeFormat.format(new Date(syncedAt))}`}>WikiSync {timeAgo(syncedAt, now)}</span>
              )}
              <Button variant="ghost" size="sm" className="plan-account-change" onClick={() => (setNameDraft(p.username ?? ""), setEditingName(true))}>
                {p.username ? "Change" : "Track an account"}
              </Button>
            </div>
          )}
          {p.account && !p.account.found && <p className="plan-warn">{p.account.error}</p>}
          {p.account?.found && !p.account.wikisync && (
            <p className="plan-warn">No quest or diary data for this account (WikiSync or Quest State Exporter), so they are ticked by hand.</p>
          )}

          <div className="plan-actions">
            <Button variant="primary" icon="chat" onClick={() => onDiscuss(p)}>Discuss in chat</Button>
            {hasQuests && p.username && !allTracked && <Button icon="listChecks" onClick={trackQuests}>Track these quests</Button>}
            {planQuests.length > 0 && (
              <Button icon="book" onClick={() => onOpenQuest(null)}>{someTracked ? "Open quest tracker" : "Quest tracker"}</Button>
            )}
            <Button icon="refresh" loading={refreshing} onClick={() => load((n) => `${plural(n, "step")} ticked ${n === 1 ? "itself" : "themselves"} from your account.`)}>
              {refreshing ? "Checking…" : "Refresh from account"}
            </Button>
            <Menu
              label="More plan actions"
              items={[
                { label: "Rename", icon: "pencil", onSelect: () => (setTitleDraft(p.title), setRenaming(true)) },
                { label: "Change account", icon: "user", onSelect: () => (setNameDraft(p.username ?? ""), setEditingName(true)) },
                { label: "Add a step", icon: "plus", onSelect: () => setEditing({ mode: "add", groupKey: "end" }) },
                { label: "Delete plan", icon: "trash", danger: true, onSelect: remove },
              ]}
            />
          </div>
        </div>
        <ProgressRing
          className="plan-ring"
          value={p.progress.done}
          max={Math.max(1, p.progress.total)}
          size={narrow ? 64 : 84}
          thickness={narrow ? 6 : 8}
          tone={complete ? "ok" : "accent"}
          label="Plan progress"
          valueText={`${p.progress.done} of ${plural(p.progress.total, "step")} done`}
        >
          <span className="plan-ring-count num">{done}/{p.progress.total}</span>
          <span className="plan-ring-caption">steps done</span>
        </ProgressRing>
      </Card>

      {error && <p className="plan-error" role="alert">{error}</p>}

      <div className="plan-toolbar">
        <SegmentedControl
          label="Show steps"
          size="sm"
          value={prefs.layout}
          onChange={(layout) => updatePrefs({ layout })}
          items={[{ id: "kind", label: "By kind" }, { id: "order", label: "In order" }]}
        />
        <Switch label="Hide done steps" checked={prefs.hideDone} onChange={(hideDone) => updatePrefs({ hideDone })} />
        {/* Stays in view while the list scrolls, so overall progress is never far away. */}
        <span className="plan-toolbar-count" aria-live="polite">
          <span className="plan-toolbar-progress">
            <ProgressBar value={p.progress.done} max={Math.max(1, p.progress.total)} size="xs" tone="ok" label="Plan progress" valueText={`${p.progress.done} of ${p.progress.total} done`} />
            <span className="num">{p.progress.done}/{p.progress.total} done</span>
          </span>
          <span>{complete ? "Every step is done" : `${plural(available.length, "step")} you can do now`}</span>
        </span>
      </div>

      {!complete && (
        <Card as="section" padding="none" className="plan-next" aria-labelledby="plan-next-title">
          <h3 id="plan-next-title" className="plan-next-title">Up next</h3>
          {next.length ? (
            <ul className="plan-next-list">
              {next.map((s) => (
                <StepRow key={s.id} step={s} byId={byId} canCheck={canCheck} onTick={tick} onJump={jump} variant="next" fresh={fresh.has(s.id)} />
              ))}
            </ul>
          ) : (
            <p className="plan-next-empty">Every step left is waiting on another one. Check the blocked steps below for what they need.</p>
          )}
          {available.length > next.length && (
            <p className="plan-next-more">and {plural(available.length - next.length, "more step")} you can do now, listed below.</p>
          )}
        </Card>
      )}

      <div className="plan-groups">
        {groups.map((g) => {
          const shown = prefs.hideDone ? g.steps.filter((s) => !isDone(s)) : g.steps;
          const hiddenDone = g.steps.length - shown.length;
          // By kind, a group lists its first few; In order is the full list, so steps can be moved about.
          const capped = prefs.layout === "kind" && !fullGroups[g.key] && shown.length > GROUP_SHOWN + 1;
          const listed = capped ? shown.slice(0, GROUP_SHOWN) : shown;
          const toggleable = (capped || !!fullGroups[g.key]) && shown.length > GROUP_SHOWN + 1;
          const phase = g.key.startsWith("phase:") || g.key === "order";
          return (
            <Collapsible
              key={g.key}
              id={`group-${g.key.replace(/[^\w-]/g, "-")}`}
              headingLevel={3}
              title={g.title}
              meta={<span aria-label={`${g.done} of ${g.total} done`}>{g.done} / {g.total}</span>}
              aside={<ProgressBar value={g.done} max={g.total} size="xs" tone="ok" label={`${g.title} progress`} valueText={`${g.done} of ${g.total} done`} />}
              open={isOpen(g)}
              onOpenChange={(open) => setOpenGroups((o) => ({ ...o, [g.key]: open }))}
              className="plan-group"
            >
              {shown.length > 0 && (
                <ul className="plan-steps">
                  {listed.map((s) =>
                    editing?.mode === "edit" && editing.id === s.id ? (
                      <li key={s.id} id={`step-${s.id}`} className="step step-editing">
                        <StepEditor
                          heading="Edit step"
                          saveLabel="Save"
                          {...editorFor(s)}
                          onSave={(d) => saveStep(s, d)}
                          onCancel={() => {
                            setEditing(null);
                            pendingFocus.current = s.id;
                          }}
                        />
                      </li>
                    ) : (
                      <StepRow
                        key={s.id}
                        step={s}
                        byId={byId}
                        canCheck={canCheck}
                        onTick={tick}
                        onJump={jump}
                        fresh={fresh.has(s.id)}
                        flash={flash === s.id}
                        expanded={expanded.has(s.id)}
                        onExpandedChange={(open) => setStepExpanded(s.id, open)}
                        actions={stepActions(s)}
                        onKeyDown={reorderKeys(s)}
                      />
                    ),
                  )}
                </ul>
              )}
              {(toggleable || g.key === "kind:quests") && (
                <div className="plan-group-foot">
                  {toggleable && (
                    <Button
                      variant="ghost"
                      size="sm"
                      icon={capped ? "chevronDown" : "arrowUp"}
                      className="plan-show-all"
                      onClick={() => setFullGroups((o) => ({ ...o, [g.key]: capped }))}
                    >
                      {capped ? `Show all ${shown.length}` : "Show fewer"}
                    </Button>
                  )}
                  {g.key === "kind:quests" && (
                    <Button variant="ghost" size="sm" icon="listChecks" className="plan-open-tracker" onClick={() => onOpenQuest(null)}>
                      Open quest tracker
                    </Button>
                  )}
                </div>
              )}
              {hiddenDone > 0 && (
                <p className="plan-group-note">
                  {shown.length ? `${plural(hiddenDone, "done step")} hidden.` : `All ${plural(hiddenDone, "step")} done.`}
                </p>
              )}
              {addForm(g.key)}
              {phase && !showAddForm(g.key) && <div className="plan-group-foot">{addButton(g)}</div>}
            </Collapsible>
          );
        })}
        {editing?.mode === "add" && editing.groupKey === "end" ? (
          <Card padding="none" className="plan-add-card">{addForm("end")}</Card>
        ) : (
          prefs.layout === "kind" && (
            <Button icon="plus" className="plan-add-end" onClick={() => setEditing({ mode: "add", groupKey: "end" })}>Add a step</Button>
          )
        )}
      </div>
    </main>
  );
}
