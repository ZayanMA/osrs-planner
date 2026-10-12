import { useState } from "react";
import type { ChatSummary, PlanSummary } from "./api";
import { useConfirm } from "./ui";

interface Props {
  chats: ChatSummary[];
  activeId: string | null;
  plans: PlanSummary[];
  activePlanId: string | null;
  onSelectPlan: (id: string) => void;
  mapOpen: boolean;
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

export default function Sidebar({ chats, activeId, plans, activePlanId, onSelectPlan, mapOpen, open, onOpenMap, onSelect, onNew, onRename, onDelete, onClose, onOpenSettings }: Props) {
  const [editing, setEditing] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const confirm = useConfirm();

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
      <aside className={`sidebar${open ? " open" : ""}`} aria-label="Chats">
        <button className="new-chat" onClick={onNew}>+ New chat</button>
        <button className={`map-link${mapOpen ? " active" : ""}`} aria-current={mapOpen ? "page" : undefined} onClick={onOpenMap}>
          🗺️ Wiki map <span className="wip-tag">Work in progress</span>
        </button>
        <nav>
          <section className="plans-section">
            <h2>My Plans</h2>
            {plans.length === 0 ? (
              <p className="sidebar-empty">Ask for a plan in chat, e.g. "Plan me towards Vorkath", and it'll show up here.</p>
            ) : (
              <ul>
                {plans.map((p) => {
                  const news = p.newAutoDone.length;
                  return (
                    <li key={p.id} className={p.id === activePlanId ? "active" : ""}>
                      <button className="chat-link plan-link" onClick={() => onSelectPlan(p.id)} title={p.title}>
                        <span className="plan-link-title">
                          {p.title}
                          {news > 0 && (
                            <span className="badge" aria-label={`${news} step${news === 1 ? "" : "s"} done since you last looked`}>{news}</span>
                          )}
                        </span>
                        <small>
                          {p.progress.done} / {p.progress.total}
                          {p.username && ` · ${p.username}`}
                        </small>
                        <span className="mini-bar" aria-hidden>
                          <span style={{ width: `${p.progress.total ? (p.progress.done / p.progress.total) * 100 : 0}%` }} />
                        </span>
                      </button>
                    </li>
                  );
                })}
              </ul>
            )}
          </section>
          <h2 className="chats-heading">Chats</h2>
          {chats.length === 0 &&<p className="sidebar-empty">Your chats will show up here.</p>}
          {groups.map(([label, items]) => (
            <section key={label}>
              <h2>{label}</h2>
              <ul>
                {items.map((c) => (
                  <li key={c.id} className={c.id === activeId ? "active" : ""}>
                    {editing === c.id ? (
                      <input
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
                        <button className="chat-link" onClick={() => onSelect(c.id)} onDoubleClick={() => startRename(c)} title={c.title}>
                          {c.title}
                          {c.username && <small>{c.username}</small>}
                        </button>
                        <div className="chat-actions">
                          <button aria-label={`Rename "${c.title}"`} title="Rename" onClick={() => startRename(c)}>✎</button>
                          <button
                            aria-label={`Delete "${c.title}"`}
                            title="Delete"
                            onClick={async () => {
                              const ok = await confirm({ title: "Delete this chat?", body: `"${c.title}" will be deleted. This can't be undone.`, confirmLabel: "Delete chat", danger: true });
                              if (ok) onDelete(c.id);
                            }}
                          >
                            🗑
                          </button>
                        </div>
                      </>
                    )}
                  </li>
                ))}
              </ul>
            </section>
          ))}
        </nav>
        <footer className="sidebar-footer">
          <button className="icon-button" aria-label="Settings" title="Settings" onClick={onOpenSettings}>⚙</button>
        </footer>
      </aside>
    </>
  );
}
