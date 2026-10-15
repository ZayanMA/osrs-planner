import { useState, type FormEvent, type ReactNode } from "react";
import type { QuestGroup, TrackedQuest, TrackingOverview } from "../api";
import { Button, Card, Collapsible, Icon, Input, Menu, ProgressBar, Tag, cx, type MenuItem } from "../ui";
import { AddToGroupDialog, ConditionsDialog } from "./GroupDialogs";
import { STATUS_TAG, plainText } from "./model";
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
}

/**
 * The quest guide's landing page: the Tracked box (a card per tracked quest, in groups once there are any),
 * quests started in game but not tracked, and a search box to track another.
 */
export default function TrackedQuests({ username, overview, loading, questNames, actions, onOpenQuest, onOpenAccount, onChatGroup }: Props) {
  const [pick, setPick] = useState("");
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

  // Quests on the go as cards; finished ones after them, a line each.
  const cards = (list: TrackedQuest[]) => (
    <>
      {list.some((q) => !q.finished) && (
        <ul className="quest-cards">
          {list.filter((q) => !q.finished).map((q) => <QuestCard key={q.quest} quest={q} menu={cardMenu(q)} onOpen={() => onOpenQuest(q.quest)} />)}
        </ul>
      )}
      {list.some((q) => q.finished) && (
        <ul className="quest-cards is-finished">
          {list.filter((q) => q.finished).map((q) => <QuestCard key={q.quest} quest={q} menu={cardMenu(q)} onOpen={() => onOpenQuest(q.quest)} />)}
        </ul>
      )}
    </>
  );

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
      <GroupBox key={g.id} group={g} done={finished} total={all.length} menu={groupMenu(g)} sub={!!g.parent}>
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
        {cards(inGroup(g.id))}
        {subs.map(groupBox)}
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
            {cards(ungrouped)}
            {groups.filter((g) => !g.parent).map(groupBox)}
          </>
        )}
      </Card>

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

/** One tracked quest: its name, current step and progress, or one line once it's finished. Clicking it opens the guide. */
function QuestCard({ quest: q, menu, onOpen }: { quest: TrackedQuest; menu: MenuItem[]; onOpen: () => void }) {
  const status = q.status && q.status !== "not started" ? STATUS_TAG[q.status] : null;
  return (
    <li className={cx("quest-card", q.finished && "is-finished")}>
      <button type="button" className="quest-card-main" onClick={onOpen}>
        {q.finished && <Icon name="check" size={14} strokeWidth={3} className="quest-card-tick" />}
        <span className="quest-card-name">{q.quest}</span>
        {q.planTitle && !q.finished && <span className="quest-card-plan">From your plan “{q.planTitle}”</span>}
        {q.finished ? (
          <span className="quest-card-step">Finished</span>
        ) : (
          <span className="quest-card-step">
            {q.current ? <>Step {q.current.id}/{q.total} · {plainText(q.current.text)}</> : `Every step ticked`}
          </span>
        )}
      </button>
      {!q.finished && (
        <div className="quest-card-foot">
          <ProgressBar size="xs" value={q.done} max={q.total || 1} label={`${q.quest} progress`} valueText={`${q.done} of ${q.total} steps ticked`} />
          {status && <Tag tone={status.tone} icon={status.icon}>{status.label}</Tag>}
        </div>
      )}
      <Menu className="quest-card-menu" items={menu} label={`Actions for ${q.quest}`} size="sm" triggerVariant="ghost" />
    </li>
  );
}

/** A group of tracked quests: open, waiting on a condition (with the reason), or done (collapsed to one line). */
function GroupBox({ group: g, done, total, menu, sub, children }: { group: QuestGroup; done: number; total: number; menu: MenuItem[]; sub: boolean; children: ReactNode }) {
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
            {/* Short here so the name keeps its room; what it waits for is listed inside, and in the tooltip. */}
            {g.state === "waiting" && (
              <Tag tone="warn" icon="lock" title={g.waitingFor.length ? `Waiting for ${g.waitingFor.join(", ")}` : undefined}>
                <span className="quest-group-locked">Locked{g.waitingFor.length > 1 ? ` · ${g.waitingFor.length}` : ""}</span>
              </Tag>
            )}
            {g.state === "open" && !!g.conditions?.length && <Tag tone="ok" variant="outline">Open</Tag>}
          </span>
        }
        open={open ?? false}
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
