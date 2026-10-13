import { useEffect, useMemo, useState, type CSSProperties, type FormEvent } from "react";
import type { Player } from "./api";
import "./account.css";
import { QuestLink } from "./quest/QuestLink";
import { useOptionalTracking } from "./quest/tracking";
import { Button, Icon, IconButton, Input, ProgressBar, SegmentedControl, SKILLS, Tabs, Tag, skillColor, skillIcon, tabPanelProps } from "./ui";

interface Props {
  nameInput: string;
  onNameChange: (name: string) => void;
  onLoad: (name: string) => void;
  onRefresh: () => void;
  player: Player | null;
  /** When the account was last looked up (ms). */
  checkedAt: number | null;
  loading: boolean;
  error: string | null;
  open: boolean;
  onClose: () => void;
}

type Tab = "skills" | "quests" | "diaries";

const DIARY_AREAS = ["Ardougne", "Desert", "Falador", "Fremennik", "Kandarin", "Karamja", "Kourend & Kebos", "Lumbridge & Draynor", "Morytania", "Varrock", "Western Provinces", "Wilderness"];
const DIARY_TIERS = ["Easy", "Medium", "Hard", "Elite"];

const wikiLink = (page: string) => `https://oldschool.runescape.wiki/w/${encodeURIComponent(page.replace(/ /g, "_"))}`;

function ago(ms: number): string {
  const mins = Math.round((Date.now() - ms) / 60_000);
  if (mins < 1) return "just now";
  if (mins < 60) return `${mins} min ago`;
  return `${Math.round(mins / 60)} h ago`;
}

function initials(name: string): string {
  const parts = name.split(/[\s_-]+/).filter(Boolean);
  return (parts.length > 1 ? parts[0][0] + parts[1][0] : name.slice(0, 2)).toUpperCase();
}

export default function PlayerPanel({ nameInput, onNameChange, onLoad, onRefresh, player, checkedAt, loading, error, open, onClose }: Props) {
  const [tab, setTab] = useState<Tab>("skills");
  const [editing, setEditing] = useState(false);
  // Tick once a minute so "updated 2 min ago" stays true.
  const [, setNow] = useState(0);
  useEffect(() => {
    const t = window.setInterval(() => setNow((n) => n + 1), 60_000);
    return () => window.clearInterval(t);
  }, []);
  useEffect(() => {
    if (player) setEditing(false);
  }, [player]);

  function submit(e: FormEvent) {
    e.preventDefault();
    if (nameInput.trim()) onLoad(nameInput);
  }

  const showForm = !player || editing || !!error;

  return (
    <>
      <div className={`scrim right${open ? " show" : ""}`} onClick={onClose} aria-hidden />
      <aside className={`player-panel${open ? " open" : ""}`} aria-label="Your account">
        <div className="account-top">
          <h2 className="account-heading">Account</h2>
          <IconButton className="account-close" icon="x" size="sm" label="Close account panel" onClick={onClose} />
        </div>

        {showForm && (
          <form className="account-form" onSubmit={submit}>
            <label className="sr-only" htmlFor="account-name">RuneScape name</label>
            <Input
              id="account-name"
              value={nameInput}
              onChange={(e) => onNameChange(e.target.value)}
              placeholder="Your RuneScape name"
              maxLength={12}
              invalid={!!error}
              aria-describedby={error ? "account-error" : "account-hint"}
            />
            <Button type="submit" variant="primary" loading={loading}>Load</Button>
            {error ? (
              <p id="account-error" className="account-error" role="alert"><Icon name="alert" size={14} />{error}</p>
            ) : (
              <p id="account-hint" className="account-hint">From the Hiscores, plus quests and diaries if you use the WikiSync RuneLite plugin, and live quests with Quest State Exporter.</p>
            )}
            {player && editing && <Button size="sm" variant="ghost" onClick={() => setEditing(false)}>Cancel</Button>}
          </form>
        )}

        {!player && !error && !loading && (
          <div className="account-empty">
            <Icon name="user" size={20} />
            <p>Load your name to see your skills, quests and diaries here, and to get answers that fit your account.</p>
          </div>
        )}

        {player && (
          <>
            <div className="account-head">
              <span className="account-avatar" aria-hidden>{initials(player.username)}</span>
              <div className="account-id">
                <div className="account-name">{player.username}</div>
                <div className="account-meta">
                  Combat <span className="pixel">{player.combatLevel}</span> · Total <span className="pixel">{player.totalLevel}</span>
                </div>
              </div>
              <IconButton icon="refresh" size="sm" variant="secondary" label="Refresh account" onClick={onRefresh} disabled={loading} />
              {!editing && <IconButton icon="pencil" size="sm" variant="secondary" label="Change account" onClick={() => setEditing(true)} />}
            </div>
            <div className="account-sources">
              <Tag tone={player.sources.hiscores ? "ok" : "neutral"} icon={player.sources.hiscores ? "check" : "x"}>Hiscores</Tag>
              <Tag tone={player.sources.wikisync ? "ok" : "neutral"} icon={player.sources.wikisync ? "check" : "x"}>WikiSync</Tag>
              {player.sources.questExport && <Tag tone="ok" icon="check">Quest exporter</Tag>}
              {checkedAt && <span className="account-ago">{loading ? "Updating…" : `Updated ${ago(checkedAt)}`}</span>}
            </div>

            <Tabs<Tab>
              label="Account details"
              variant="underline"
              idPrefix="account"
              value={tab}
              onChange={setTab}
              items={[{ id: "skills", label: "Skills" }, { id: "quests", label: "Quests" }, { id: "diaries", label: "Diaries" }]}
            />
            <div className="account-panel" {...tabPanelProps("account", tab)}>
              {tab === "skills" && <SkillsTab player={player} />}
              {tab === "quests" && <QuestsTab player={player} />}
              {tab === "diaries" && <DiariesTab player={player} />}
            </div>
          </>
        )}
      </aside>
    </>
  );
}

function SkillsTab({ player }: { player: Player }) {
  return (
    <div className="skill-grid">
      {SKILLS.map((skill) => {
        const level = player.levels[skill] ?? 1;
        return (
          <div key={skill} className="skill-tile" style={{ "--skill": skillColor(skill) } as CSSProperties} title={`${skill}: level ${level}`}>
            <img src={skillIcon(skill)} alt="" loading="lazy" width={20} height={20} />
            <span className="sr-only">{skill}</span>
            <span className="skill-level">{level}</span>
            <span className="skill-bar" aria-hidden><span style={{ width: `${(level / 99) * 100}%` }} /></span>
          </div>
        );
      })}
      <div className="skill-total">
        <span>Total level</span>
        <span className="pixel">{player.totalLevel}</span>
      </div>
    </div>
  );
}

type QuestFilter = "todo" | "started" | "done" | "all";

function QuestsTab({ player }: { player: Player }) {
  const [filter, setFilter] = useState<QuestFilter>("todo");
  const [query, setQuery] = useState("");
  const tracking = useOptionalTracking();
  const quests = player.quests;

  const list = useMemo(() => {
    if (!quests) return [];
    const all = [
      ...quests.completed.map((q) => [q, "done"] as const),
      ...quests.inProgress.map((q) => [q, "started"] as const),
      ...quests.notStarted.map((q) => [q, "todo"] as const),
    ];
    const q = query.trim().toLowerCase();
    return all
      .filter(([name, status]) => (filter === "all" || status === filter || (filter === "todo" && status === "started")) && (!q || name.toLowerCase().includes(q)))
      .sort((a, b) => (a[1] === "started" ? -1 : 0) - (b[1] === "started" ? -1 : 0) || a[0].localeCompare(b[0]));
  }, [quests, filter, query]);

  if (!quests) return <NoPluginData what="quests" />;
  const total = quests.completed.length + quests.inProgress.length + quests.notStarted.length;

  return (
    <div className="quest-tab">
      <div className="at-a-glance">
        <div className="glance-row"><span>Completed</span><span className="pixel">{quests.completed.length} / {total}</span></div>
        <ProgressBar label="Quests completed" value={quests.completed.length} max={total} valueText={`${quests.completed.length} of ${total}`} tone="ok" />
        <div className="glance-meta">{quests.inProgress.length} in progress · {quests.notStarted.length} not started</div>
        <QuestSource player={player} />
      </div>
      <SegmentedControl<QuestFilter>
        label="Show quests"
        size="sm"
        value={filter}
        onChange={setFilter}
        items={[{ id: "todo", label: "To do" }, { id: "done", label: "Done" }, { id: "all", label: "All" }]}
      />
      <label className="sr-only" htmlFor="quest-search">Find a quest</label>
      <Input id="quest-search" size="sm" type="search" placeholder="Find a quest" value={query} onChange={(e) => setQuery(e.target.value)} />
      <ul className="quest-list">
        {list.map(([name, status]) => (
          <li key={name} className={`quest-${status}`}>
            <span className="quest-dot" aria-hidden />
            <QuestLink quest={name} href={wikiLink(name)} />
            {status === "started" && <Tag tone="warn">In progress</Tag>}
            {tracking?.isTracked(name) && <Tag tone="accent" variant="outline">Tracked</Tag>}
            {status === "done" && <span className="sr-only">(completed)</span>}
          </li>
        ))}
        {list.length === 0 && <li className="quest-none">No quests match.</li>}
      </ul>
    </div>
  );
}

function DiariesTab({ player }: { player: Player }) {
  const diaries = player.diaries;
  if (!diaries) return <NoPluginData what="diaries" />;
  const done = Object.values(diaries).reduce((n, tiers) => n + tiers.length, 0);
  return (
    <div className="diary-tab">
      <div className="at-a-glance">
        <div className="glance-row"><span>Tiers completed</span><span className="pixel">{done} / {DIARY_AREAS.length * DIARY_TIERS.length}</span></div>
        <ProgressBar label="Diary tiers completed" value={done} max={DIARY_AREAS.length * DIARY_TIERS.length} tone="ok" />
      </div>
      <table className="diary-table">
        <thead>
          <tr>
            <th scope="col"><span className="sr-only">Area</span></th>
            {DIARY_TIERS.map((t) => <th key={t} scope="col">{t[0]}<span className="sr-only">{t.slice(1)}</span></th>)}
          </tr>
        </thead>
        <tbody>
          {DIARY_AREAS.map((area) => (
            <tr key={area}>
              <th scope="row"><a href={wikiLink(`${area} Diary`)} target="_blank" rel="noopener noreferrer">{area}</a></th>
              {DIARY_TIERS.map((tier) => {
                const complete = diaries[area]?.includes(tier);
                return (
                  <td key={tier} className={complete ? "is-done" : undefined}>
                    {complete ? <Icon name="check" size={14} strokeWidth={3} label={`${tier} done`} /> : <span className="sr-only">{tier} not done</span>}
                  </td>
                );
              })}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function NoPluginData({ what }: { what: "quests" | "diaries" }) {
  return (
    <div className="account-empty">
      <Icon name="info" size={20} />
      <p>
        No {what} yet. Install the WikiSync plugin in RuneLite and log in once, then refresh.
        {what === "quests" && " For live quest progress on this computer, also install Quest State Exporter."}
      </p>
    </div>
  );
}

/** Which plugin the quest lists came from, and how fresh they are. */
function QuestSource({ player }: { player: Player }) {
  const { quests, questExportUpdated, wikisyncUpdated } = player.sources;
  if (!quests) return null;
  const at = quests === "quest-state-exporter" ? questExportUpdated : wikisyncUpdated;
  return (
    <div className="glance-meta">
      {quests === "quest-state-exporter" ? "Live from Quest State Exporter" : "From WikiSync"}
      {at && `, updated ${ago(Date.parse(at))}`}
    </div>
  );
}
