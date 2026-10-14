import { useState } from "react";
import type { ChatSummary, PlanSummary } from "./api";
import "./sidebar.css";
import { Badge, Button, Icon, IconButton, Menu, ProgressBar, useConfirm, useTheme, type ThemeChoice } from "./ui";

interface Props {
  chats: ChatSummary[];
  activeId: string | null;
  plans: PlanSummary[];
  activePlanId: string | null;
  onSelectPlan: (id: string) => void;
  mapOpen: boolean;
  questOpen: boolean;
  onOpenQuest: () => void;
  open: boolean;
  onOpenMap: () => void;
  onSelect: (id: string) => void;
  onNew: () => void;
  onRename: (id: string, title: string) => void;
  onDelete: (id: string) => void;
  onClose: () => void;
  onOpenSettings: () => void;
}

function when(iso: string): string {
  const days = Math.floor((Date.now() - new Date(iso).getTime()) / 86_400_000);
  if (days < 1) return "Today";
  if (days < 2) return "Yesterday";
  if (days < 7) return "Previous 7 days";
  if (days < 30) return "Previous 30 days";
  return "Older";
}

const NEXT_THEME: Record<ThemeChoice, ThemeChoice> = { system: "light", light: "dark", dark: "system" };
const THEME_ICON = { system: "monitor", light: "sun", dark: "moon" } as const;
const PLANS_OPEN_KEY = "osrs-planner:sidebar-plans-open";

/** Whether the My plans dropdown is open, remembered between visits. Starts open. */
function usePlansOpen(): [boolean, (open: boolean) => void] {
  const [open, setOpen] = useState(() => {
    try {
      return localStorage.getItem(PLANS_OPEN_KEY) !== "0";
    } catch {
      return true;
    }
  });
  const set = (next: boolean) => {
    setOpen(next);
    try {
      localStorage.setItem(PLANS_OPEN_KEY, next ? "1" : "0");
    } catch {
      // Private mode: it falls back to open next time.
    }
  };
  return [open, set];
}

function PlanItem({ plan, active, onSelect }: { plan: PlanSummary; active: boolean; onSelect: () => void }) {
  const { done, total } = plan.progress;
  const complete = total > 0 && done >= total;
  const news = plan.newAutoDone.length;
  return (
    <li>
      <button type="button" className={`side-item plan-item${active ? " is-active" : ""}${complete ? " is-complete" : ""}`} aria-current={active ? "page" : undefined} onClick={onSelect} title={plan.title}>
        <span className="plan-item-top">
          {complete && <Icon name="check" size={14} strokeWidth={2.5} className="icon plan-item-check" />}
          <span className="side-item-title">{plan.title}</span>
          {news > 0 && <Badge tone="ok" aria-label={`${news} step${news === 1 ? "" : "s"} done since you last looked`}>{news}</Badge>}
          <span className="plan-item-count">{complete ? "Done" : `${done}/${total}`}</span>
        </span>
        <ProgressBar
          label={`${plan.title} progress`}
          value={done}
          max={total || 1}
          valueText={`${done} of ${total} steps done`}
          size="xs"
          tone={complete ? "ok" : "accent"}
        />
      </button>
    </li>
  );
}

export default function Sidebar({ chats, activeId, plans, activePlanId, onSelectPlan, mapOpen, questOpen, onOpenQuest, open, onOpenMap, onSelect, onNew, onRename, onDelete, onClose, onOpenSettings }: Props) {
  const [editing, setEditing] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const confirm = useConfirm();
  const [theme, setTheme] = useTheme();
  const [plansOpen, setPlansOpen] = usePlansOpen();
  // With the dropdown closed, the My plans row stands in for the open plan's active state.
  const planHidden = !plansOpen && plans.some((p) => p.id === activePlanId);

  function startRename(chat: ChatSummary) {
    setEditing(chat.id);
    setDraft(chat.title);
  }

  function finishRename(id: string) {
    const title = draft.trim();
    const current = chats.find((c) => c.id === id)?.title;
    if (title && title !== current) onRename(id, title);
    setEditing(null);
  }

  async function askDelete(chat: ChatSummary) {
    const ok = await confirm({ title: "Delete this chat?", body: `"${chat.title}" will be deleted. This can't be undone.`, confirmLabel: "Delete chat", danger: true });
    if (ok) onDelete(chat.id);
  }

  // Chats arrive newest first, so group headings come out in order.
  const groups: [string, ChatSummary[]][] = [];
  for (const chat of chats) {
    const label = when(chat.updatedAt);
    const last = groups[groups.length - 1];
    if (last?.[0] === label) last[1].push(chat);
    else groups.push([label, [chat]]);
  }

  return (
    <>
      <div className={`scrim${open ? " show" : ""}`} onClick={onClose} aria-hidden />
      <aside className={`sidebar${open ? " open" : ""}`} aria-label="Chats and plans">
        <div className="side-brand">
          <span className="side-logo" aria-hidden><Icon name="map" size={16} /></span>
          <span className="side-name">OSRS Planner</span>
          <IconButton className="side-close" icon="x" size="sm" label="Close menu" onClick={onClose} />
        </div>

        <nav className="side-scroll" aria-label="Navigation">
          <ul className="side-list">
            <li>
              <button type="button" className={`side-item side-link${mapOpen ? " is-active" : ""}`} aria-current={mapOpen ? "page" : undefined} onClick={onOpenMap}>
                <Icon name="graph" size={16} />
                <span className="side-item-title">Wiki map</span>
              </button>
            </li>
            <li>
              <button type="button" className={`side-item side-link${questOpen ? " is-active" : ""}`} aria-current={questOpen ? "page" : undefined} onClick={onOpenQuest}>
                <Icon name="book" size={16} />
                <span className="side-item-title">Quest guide</span>
              </button>
            </li>
            <li>
              <button
                type="button"
                className={`side-item side-link side-toggle${plansOpen ? " is-open" : ""}${planHidden ? " is-active" : ""}`}
                aria-expanded={plansOpen}
                aria-controls="side-plans"
                onClick={() => setPlansOpen(!plansOpen)}
              >
                <Icon name="listChecks" size={16} />
                <span className="side-item-title">My plans</span>
                {plans.length > 0 && <span className="side-heading-count">{plans.length}</span>}
                <Icon name="chevronRight" size={16} className="icon side-toggle-chevron" />
              </button>
              <div id="side-plans" className="side-dropdown" hidden={!plansOpen}>
                {plans.length === 0 ? (
                  <p className="side-empty">Ask for a plan in chat, e.g. "Plan me towards Vorkath", and it shows up here.</p>
                ) : (
                  <ul className="side-list" aria-label="My plans">
                    {plans.map((p) => <PlanItem key={p.id} plan={p} active={p.id === activePlanId} onSelect={() => onSelectPlan(p.id)} />)}
                  </ul>
                )}
              </div>
            </li>
          </ul>

          <section className="side-section side-chats" aria-labelledby="side-chats">
            <h2 id="side-chats" className="side-heading side-title">Chats</h2>
            <Button icon="plus" block onClick={onNew}>New chat</Button>
            {chats.length === 0 && <p className="side-empty">Your chats show up here.</p>}
            {groups.map(([label, items]) => (
              <div key={label} className="side-group">
                <h3 className="side-heading">{label}</h3>
                <ul className="side-list">
                  {items.map((c) => (
                    <li key={c.id} className={`chat-row${c.id === activeId ? " is-active" : ""}`}>
                      {editing === c.id ? (
                        <input
                          className="control control-sm"
                          autoFocus
                          value={draft}
                          maxLength={80}
                          aria-label="Chat title"
                          onChange={(e) => setDraft(e.target.value)}
                          onBlur={() => finishRename(c.id)}
                          onKeyDown={(e) => {
                            if (e.key === "Enter") finishRename(c.id);
                            if (e.key === "Escape") setEditing(null);
                          }}
                        />
                      ) : (
                        <>
                          <button
                            type="button"
                            className="side-item chat-item"
                            aria-current={c.id === activeId ? "page" : undefined}
                            data-chat-id={c.id}
                            onClick={() => onSelect(c.id)}
                            onDoubleClick={() => startRename(c)}
                            title={c.title}
                          >
                            <span className="side-item-title">{c.title}</span>
                            {c.username && <span className="side-item-meta">{c.username}</span>}
                          </button>
                          <Menu
                            className="chat-menu"
                            label={`Actions for "${c.title}"`}
                            size="sm"
                            triggerVariant="ghost"
                            items={[
                              { label: "Rename", icon: "pencil", onSelect: () => startRename(c) },
                              { label: "Delete", icon: "trash", danger: true, onSelect: () => askDelete(c) },
                            ]}
                          />
                        </>
                      )}
                    </li>
                  ))}
                </ul>
              </div>
            ))}
          </section>
        </nav>

        <footer className="side-footer">
          <Button variant="ghost" icon="settings" size="sm" onClick={onOpenSettings}>Settings</Button>
          <IconButton
            icon={THEME_ICON[theme]}
            size="sm"
            label={`Theme: ${theme === "system" ? "match the system" : theme}. Switch to ${NEXT_THEME[theme] === "system" ? "the system's" : NEXT_THEME[theme]}`}
            onClick={() => setTheme(NEXT_THEME[theme])}
          />
        </footer>
      </aside>
    </>
  );
}
