import { useEffect, useState, type FormEvent, type ReactNode } from "react";
import { api, type QuestBlocker, type QuestGroup, type QuestReadiness, type TrackedQuest, type TrackingOverview } from "../api";
import { Button, Card, Collapsible, Icon, Input, Menu, ProgressBar, Tag, cx, type MenuItem } from "../ui";
import { AddToGroupDialog, ConditionsDialog } from "./GroupDialogs";
import { STATUS_TAG, groupLabel, levelsPlanPrompt, plainText } from "./model";
import type { TrackingActions } from "./tracking";

interface Props {
  username: string | undefined;
  overview: TrackingOverview | null;
  loading: boolean;
  /** Quest names to suggest in the search box. */
  questNames: string[];
  actions: TrackingActions;
  onOpenQuest: (quest: string) => void;
  onOpenAccount: () => void;
  /** Opens the chat docked beside the page, about a group. */
  onChatGroup: (group: QuestGroup) => void;
  /** Starts a new chat with this message ready to send, to make a plan. */
  onPlan: (message: string) => void;
}

/** How many of the quests the account could start show before "Show all". */
const READY_SHOWN = 8;

/**
 * The quest guide's landing page: the quest to do next, the Tracked box (a line per tracked quest, in groups
 * once there are any, with groups not open yet folded away), quests started in game but not tracked, and a
 * search box to track another.
 */
export default function TrackedQuests({ username, overview, loading, questNames, actions, onOpenQuest, onOpenAccount, onChatGroup, onPlan }: Props) {
  const [pick, setPick] = useState("");
  const [readiness, setReadiness] = useState<QuestReadiness | null>(null);
  const [allReady, setAllReady] = useState(false);
  // Checked again when the tracked quests change; finishing a quest changes what's ready too.
  const trackedKey = overview?.quests.map((q) => `${q.quest}:${q.finished}`).join("|") ?? "";
  useEffect(() => {
    if (!username) return;
    let stale = false;
    api.questReadiness(username).then((r) => !stale && setReadiness(r), () => !stale && setReadiness(null));
    return () => {
      stale = true;
    };
  }, [username, trackedKey]);
  const [grouping, setGrouping] = useState<TrackedQuest | null>(null);
  const [conditions, setConditions] = useState<QuestGroup | null>(null);
  const [renaming, setRenaming] = useState<{ id: string; name: string } | null>(null);

  function submit(e: FormEvent) {
    e.preventDefault();
    const name = pick.trim();
    if (!name) return;
    setPick("");
    if (username) actions.track(name);
    else onOpenQuest(name);
  }

  const search = (
    <form className="quest-pick" onSubmit={submit}>
      <label className="sr-only" htmlFor="quest-pick">Quest</label>
      <Input id="quest-pick" size="sm" list="quest-pick-list" placeholder="Quest name, e.g. Dragon Slayer I" value={pick} onChange={(e) => setPick(e.target.value)} />
      <datalist id="quest-pick-list">{questNames.map((q) => <option key={q} value={q} />)}</datalist>
      <Button type="submit" size="sm" variant="primary" icon={username ? "plus" : undefined}>{username ? "Track" : "Open guide"}</Button>
    </form>
  );

  if (!username) {
    return (
      <section className="quest-view" aria-label="Quest guide">
        <div className="quest-empty">
          <Icon name="book" size={22} />
          <h2>Follow a quest step by step</h2>
          <p className="muted">
            Each quest's quick guide from the local wiki copy: where to go, who to talk to, which dialogue options to pick and what to bring.
          </p>
          {search}
          <p className="muted quest-hint">
            Tracking quests needs your name loaded: then your quests stay here with your place in each. <Button size="sm" variant="ghost" onClick={onOpenAccount}>Load name</Button>
          </p>
        </div>
      </section>
    );
  }

  const quests = overview?.quests ?? [];
  const groups = overview?.groups ?? [];
  const ungrouped = quests.filter((q) => !q.group);
  const inGroup = (id: string) => quests.filter((q) => q.group === id);

  function cardMenu(q: TrackedQuest): MenuItem[] {
    const peers = quests.filter((x) => x.group === q.group);
    const at = peers.indexOf(q);
    return [
      { label: "Open guide", icon: "book", onSelect: () => onOpenQuest(q.quest) },
      { label: q.group ? "Move to another group" : "Add to group", icon: "folder", onSelect: () => setGrouping(q) },
      ...(q.group ? [{ label: "Take out of group", icon: "x" as const, onSelect: () => actions.track(q.quest, { group: null }) }] : []),
      ...(peers.length > 1 ? [
        { label: "Move up", icon: "arrowUp" as const, disabled: at <= 0, onSelect: () => actions.moveQuest(q.quest, -1) },
        { label: "Move down", icon: "chevronDown" as const, disabled: at >= peers.length - 1, onSelect: () => actions.moveQuest(q.quest, 1) },
      ] : []),
      { label: "Stop tracking", icon: "trash", danger: true, onSelect: () => actions.untrack(q.quest) },
    ];
  }

  // Every tracked quest in the order the page lists them: ungrouped first, then each group's own before its sub-groups'.
  const ordered = [...ungrouped, ...groups.filter((g) => !g.parent).flatMap((g) => [...inGroup(g.id), ...groups.filter((s) => s.parent === g.id).flatMap((s) => inGroup(s.id))])];
  const stateOf = (q: TrackedQuest) => groups.find((g) => g.id === q.group)?.state;
  const next = ordered.find((q) => !q.finished && stateOf(q) !== "waiting");
  const nextGroup = groups.find((g) => g.id === next?.group);
  // The groups holding the next quest start open, so it's in view below too.
  const nextPath = new Set([nextGroup?.id, nextGroup?.parent].filter(Boolean));
  const firstWaiting = next ? undefined : ordered.find((q) => !q.finished);

  // A line per quest: the ones on the go first, finished ones after them.
  const rows = (list: TrackedQuest[]) =>
    list.length > 0 && (
      <ul className="quest-rows">
        {[...list.filter((q) => !q.finished), ...list.filter((q) => q.finished)].map((q) => (
          <QuestRow key={q.quest} quest={q} next={q === next} blockers={readiness?.tracked[q.quest]} menu={cardMenu(q)} onOpen={() => onOpenQuest(q.quest)} />
        ))}
      </ul>
    );

  // Open groups first; ones waiting on a level or quest folded away below them, then finished ones.
  function groupList(list: QuestGroup[], sub: boolean): ReactNode {
    const waiting = list.filter((g) => g.state === "waiting");
    return (
      <>
        {list.filter((g) => g.state === "open").map(groupBox)}
        {waiting.length > 0 && (
          <Collapsible
            variant="plain"
            headingLevel={sub ? 4 : 3}
            className={cx("quest-locked", sub && "is-sub")}
            title={<><Icon name="lock" size={14} /> Not open yet</>}
            meta={`${waiting.length} group${waiting.length === 1 ? "" : "s"}`}
            defaultOpen={false}
          >
            {waiting.map(groupBox)}
          </Collapsible>
        )}
        {list.filter((g) => g.state === "done").map(groupBox)}
      </>
    );
  }

  function groupMenu(g: QuestGroup): MenuItem[] {
    const peers = groups.filter((x) => x.parent === g.parent);
    const at = peers.indexOf(g);
    return [
      { label: "Chat about this group", icon: "chat", onSelect: () => onChatGroup(g) },
      { label: "Rename", icon: "pencil", onSelect: () => setRenaming({ id: g.id, name: g.name }) },
      { label: g.conditions?.length ? "Change when it opens" : "Wait for a level or quest", icon: "lock", onSelect: () => setConditions(g) },
      ...(peers.length > 1 ? [
        { label: "Move up", icon: "arrowUp" as const, disabled: at <= 0, onSelect: () => actions.moveGroup(g.id, -1) },
        { label: "Move down", icon: "chevronDown" as const, disabled: at >= peers.length - 1, onSelect: () => actions.moveGroup(g.id, 1) },
      ] : []),
      { label: "Ungroup (keep tracking)", icon: "x", onSelect: () => actions.removeGroup(g.id) },
      { label: "Stop tracking all", icon: "trash", danger: true, onSelect: () => actions.removeGroup(g.id, true) },
    ];
  }

  function groupBox(g: QuestGroup): ReactNode {
    const subs = groups.filter((s) => s.parent === g.id);
    const all = [...inGroup(g.id), ...subs.flatMap((s) => inGroup(s.id))];
    const finished = all.filter((q) => q.finished).length;
    return (
      <GroupBox key={g.id} group={g} done={finished} total={all.length} menu={groupMenu(g)} sub={!!g.parent} defaultOpen={nextPath.has(g.id)}>
        {renaming?.id === g.id && (
          <form
            className="quest-pick"
            onSubmit={(e) => {
              e.preventDefault();
              if (renaming.name.trim()) actions.updateGroup(g.id, { name: renaming.name.trim() });
              setRenaming(null);
            }}
          >
            <Input autoFocus size="sm" aria-label="Group name" value={renaming.name} maxLength={80} onChange={(e) => setRenaming({ id: g.id, name: e.target.value })} onKeyDown={(e) => e.key === "Escape" && setRenaming(null)} />
            <Button type="submit" size="sm" variant="primary">Rename</Button>
          </form>
        )}
        {rows(inGroup(g.id))}
        {groupList(subs, true)}
      </GroupBox>
    );
  }

  const unfinished = quests.filter((q) => !q.finished).length;
  return (
    <section className="quest-view" aria-label="Quest guide">
      <header className="quest-landing-head">
        <span className="plan-eyebrow">Quest guide</span>
        <h2 className="plan-title">Your quests</h2>
      </header>

      {(next || firstWaiting) && (
        <Card as="section" tone="accent" padding="md" className="plan-next quest-next" aria-labelledby="quest-next-title">
          <h3 id="quest-next-title" className="plan-next-title">Up next</h3>
          {next ? (
            <NextQuest quest={next} group={groupLabel(groups, next.group)} onOpen={() => onOpenQuest(next.quest)} />
          ) : (
            <p className="plan-next-empty">
              Everything left is in a group that isn't open yet
              {(() => {
                const g = groups.find((x) => x.id === firstWaiting?.group);
                const why = g?.waitingFor.length ? g.waitingFor : groups.find((x) => x.id === g?.parent)?.waitingFor;
                return why?.length ? `: it's waiting for ${why.join(", ")}.` : ".";
              })()}
            </p>
          )}
        </Card>
      )}

      <Card as="section" className="quest-tracked" aria-labelledby="quest-tracked-title">
        <div className="quest-tracked-head">
          <h3 id="quest-tracked-title">Tracked</h3>
          {quests.length > 0 && <span className="muted">{unfinished} on the go{quests.length > unfinished ? ` · ${quests.length - unfinished} finished` : ""}</span>}
        </div>
        {loading && !overview ? (
          <p className="muted">Loading your quests…</p>
        ) : quests.length === 0 ? (
          <p className="muted quest-tracked-empty">
            Nothing tracked yet. Track a quest below, or from the Quests tab in the account panel, and it stays here with your place in it.
          </p>
        ) : (
          <>
            {rows(ungrouped)}
            {groupList(groups.filter((g) => !g.parent), false)}
          </>
        )}
      </Card>

      {!!readiness?.gaps.length && (
        <Card as="section" className="quest-gaps" aria-labelledby="quest-gaps-title">
          <h3 id="quest-gaps-title">What's holding you back</h3>
          <p className="muted">Levels your tracked quests need, the ones that unlock the most first.</p>
          <ul>
            {readiness.gaps.map((g) => (
              <li key={g.skill}>
                <span className="quest-gap-head">
                  <span className="quest-gap-skill">{g.skill} <span className="num">{g.have} → {g.need}</span></span>
                  <span className="muted">{g.quests.length} quest{g.quests.length === 1 ? "" : "s"}{g.boostable ? " · boostable" : ""}</span>
                </span>
                <span className="muted">{g.quests.map((q) => `${q.quest} (${q.level})`).join(", ")}</span>
              </li>
            ))}
          </ul>
          <Button
            size="sm"
            icon="chat"
            className="quest-gaps-plan"
            onClick={() => onPlan(levelsPlanPrompt(readiness.gaps.map((g) => `${g.need} ${g.skill}`), [...new Set(readiness.gaps.flatMap((g) => g.quests.map((q) => q.quest)))]))}
          >
            Make a plan for these
          </Button>
        </Card>
      )}

      {!!readiness?.ready.length && (
        <section className="quest-ready" aria-labelledby="quest-ready-title">
          <div className="quest-tracked-head">
            <h3 id="quest-ready-title">You could start these now</h3>
            <span className="muted">You meet every requirement · {readiness.ready.length}</span>
          </div>
          <ul>
            {(allReady ? readiness.ready : readiness.ready.slice(0, READY_SHOWN)).map((q) => (
              <li key={q}>
                <button type="button" className="link-button" onClick={() => onOpenQuest(q)}>{q}</button>
                <Button size="sm" variant="ghost" icon="plus" onClick={() => actions.track(q)} aria-label={`Track ${q}`}>Track</Button>
              </li>
            ))}
          </ul>
          {readiness.ready.length > READY_SHOWN && (
            <Button size="sm" variant="ghost" className="quest-ready-more" onClick={() => setAllReady(!allReady)}>
              {allReady ? "Show fewer" : `Show all ${readiness.ready.length}`}
            </Button>
          )}
        </section>
      )}

      {!!overview?.inGame.length && (
        <section className="quest-ingame" aria-labelledby="quest-ingame-title">
          <h3 id="quest-ingame-title">In progress in game</h3>
          <ul>
            {overview.inGame.map((q) => (
              <li key={q}>
                <button type="button" className="link-button" onClick={() => onOpenQuest(q)}>{q}</button>
                <Button size="sm" variant="ghost" icon="plus" onClick={() => actions.track(q)} aria-label={`Track ${q}`}>Track</Button>
              </li>
            ))}
          </ul>
        </section>
      )}

      <section className="quest-search" aria-label="Track a quest">
        <h3>Track a quest</h3>
        {search}
      </section>

      <AddToGroupDialog
        quest={grouping?.quest ?? null}
        groups={groups}
        current={grouping?.group}
        onClose={() => setGrouping(null)}
        onPick={(group) => {
          if (grouping) actions.track(grouping.quest, { group });
          setGrouping(null);
        }}
        onCreate={(name, parent) => {
          if (grouping) actions.createGroup({ name, parent, quests: [grouping.quest] });
          setGrouping(null);
        }}
      />
      <ConditionsDialog
        group={conditions}
        questNames={questNames}
        onClose={() => setConditions(null)}
        onSave={(list) => {
          if (conditions) actions.updateGroup(conditions.id, { conditions: list.length ? list : null });
          setConditions(null);
        }}
      />
    </section>
  );
}

/** The step to do next across everything tracked (#77): the step itself first, then its quest and how far through it is. */
function NextQuest({ quest: q, group, onOpen }: { quest: TrackedQuest; group: string | undefined; onOpen: () => void }) {
  const status = q.status === "in progress" ? STATUS_TAG[q.status] : null;
  return (
    <div className="quest-next-body">
      <p className="quest-next-where">
        <span>{q.current ? `Step ${q.current.id} of ${q.total}` : `${q.total} steps`}</span>
        <span aria-hidden>·</span>
        <button type="button" className="link-button" onClick={onOpen}>{q.quest}</button>
        {group && <span className="quest-next-group"><Icon name="folder" size={12} />{group}</span>}
        {status && <Tag tone={status.tone} icon={status.icon}>{status.label}</Tag>}
      </p>
      <p className="quest-next-step">{q.current ? plainText(q.current.text) : "Every step ticked"}</p>
      <div className="quest-next-foot">
        <ProgressBar size="xs" value={q.done} max={q.total || 1} label={`${q.quest} progress`} valueText={`${q.done} of ${q.total} steps done`} />
        <span className="num muted">{q.done} / {q.total}</span>
        <button type="button" className="qg-done" onClick={onOpen}>{q.done ? "Carry on" : "Start"}</button>
      </div>
    </div>
  );
}

/** One tracked quest: its name, the step it's at and how many steps are done. Clicking it opens the guide. */
function QuestRow({ quest: q, next, blockers, menu, onOpen }: { quest: TrackedQuest; next: boolean; blockers: QuestBlocker[] | undefined; menu: MenuItem[]; onOpen: () => void }) {
  const blocked = !q.finished && !!blockers?.length;
  const why = blockers?.map((b) => (b.have !== undefined ? `${b.label} (${b.have})` : b.label)).join(", ");
  const started = q.status === "in progress" && !q.finished;
  return (
    <li className={cx("quest-row", q.finished && "is-finished", next && "is-next")}>
      <button type="button" className="quest-row-main" onClick={onOpen}>
        {q.finished ? <Icon name="check" size={14} strokeWidth={3} className="quest-row-tick" /> : <span className="quest-row-dot" aria-hidden />}
        <span className="quest-row-text">
          <span className="quest-row-title">
            <span className="quest-row-name">{q.quest}</span>
            {next && <span className="quest-row-next">Up next</span>}
            {started && <Icon name="sparkle" size={12} className="quest-row-started" label="Started in game" />}
          </span>
          {blocked ? (
            <span className="quest-row-step">Needs {why}</span>
          ) : (
            !q.finished && q.current && <span className="quest-row-step">Step {q.current.id} · {plainText(q.current.text)}</span>
          )}
        </span>
      </button>
      {blocked ? (
        <Tag tone="warn" icon="lock" className="quest-row-tag" title={`Needs ${why}`}>{blockers!.length === 1 ? "1 requirement" : `${blockers!.length} requirements`}</Tag>
      ) : !q.finished && blockers && !q.done ? (
        <Tag tone="ok" className="quest-row-tag">Can do now</Tag>
      ) : null}
      {q.finished ? (
        <span className="quest-row-count muted">Finished</span>
      ) : (
        <span className="quest-row-count">
          <ProgressBar size="xs" value={q.done} max={q.total || 1} label={`${q.quest} progress`} valueText={`${q.done} of ${q.total} steps ticked`} />
          <span className="num">{q.done}/{q.total}</span>
        </span>
      )}
      <Menu className="quest-row-menu" items={menu} label={`Actions for ${q.quest}`} size="sm" triggerVariant="ghost" />
    </li>
  );
}

/** A group of tracked quests: open, waiting on a condition (with the reason), or done (collapsed to one line). */
function GroupBox({ group: g, done, total, menu, sub, defaultOpen, children }: { group: QuestGroup; done: number; total: number; menu: MenuItem[]; sub: boolean; defaultOpen: boolean; children: ReactNode }) {
  // Follows defaultOpen (the group holding the next quest) until it's opened or closed by hand.
  const [open, setOpen] = useState<boolean | null>(null);
  return (
    <div className={cx("quest-group", sub && "is-sub", `is-${g.state}`)}>
      <Collapsible
        variant="plain"
        headingLevel={sub ? 4 : 3}
        title={<><Icon name="folder" size={14} /> <span className="quest-group-name" title={g.name}>{g.name}</span></>}
        meta={
          <span className="quest-group-meta">
            <span className="num">{done} / {total}</span>
            {g.state === "done" && <Tag tone="ok" icon="check">Done</Tag>}
            {/* Short here so the name keeps its room; what it waits for is listed inside. */}
            {g.state === "waiting" && (
              <Tag tone="warn" icon="lock">
                <span className="quest-group-locked">Locked{g.waitingFor.length > 1 ? ` · ${g.waitingFor.length}` : ""}</span>
              </Tag>
            )}
            {g.state === "open" && !!g.conditions?.length && <Tag tone="ok" variant="outline">Open</Tag>}
          </span>
        }
        open={open ?? defaultOpen}
        onOpenChange={setOpen}
      >
        {g.state === "waiting" && g.waitingFor.length > 0 && (
          <div className="quest-group-waiting">
            <span className="quest-group-waiting-label">Opens at</span>
            {g.waitingFor.map((w) => <span key={w} className="quest-group-need">{w}</span>)}
          </div>
        )}
        {children}
      </Collapsible>
      {/* Beside the heading rather than in it, so the heading reads as just the group. */}
      <Menu className="quest-group-menu" items={menu} label={`Actions for the ${g.name} group`} size="sm" triggerVariant="ghost" />
    </div>
  );
}
