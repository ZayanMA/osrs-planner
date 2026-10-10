import { useState, type FormEvent } from "react";
import type { Player } from "./api";

interface Props {
  nameInput: string;
  onNameChange: (name: string) => void;
  onLoad: (name: string) => void;
  player: Player | null;
  error: string | null;
  open: boolean;
  onClose: () => void;
}

const icon = (file: string) => `https://oldschool.runescape.wiki/images/${file}`;

// Read across the rows, this is the order of the in-game Skills tab.
const SKILL_GRID = [
  "Attack", "Hitpoints", "Mining",
  "Strength", "Agility", "Smithing",
  "Defence", "Herblore", "Fishing",
  "Ranged", "Thieving", "Cooking",
  "Prayer", "Crafting", "Firemaking",
  "Magic", "Fletching", "Woodcutting",
  "Runecraft", "Slayer", "Farming",
  "Construction", "Hunter", "Sailing",
];

export default function PlayerPanel({ nameInput, onNameChange, onLoad, player, error, open, onClose }: Props) {
  const [tab, setTab] = useState<"stats" | "quests">("stats");

  function submit(e: FormEvent) {
    e.preventDefault();
    if (nameInput.trim()) onLoad(nameInput);
  }

  return (
    <>
      <div className={`scrim right${open ? " show" : ""}`} onClick={onClose} aria-hidden />
      <aside className={`player-panel${open ? " open" : ""}`} aria-label="Your account">
        <form onSubmit={submit}>
          <input
            value={nameInput}
            onChange={(e) => onNameChange(e.target.value)}
            placeholder="Your RuneScape name"
            maxLength={12}
            aria-label="RuneScape name"
          />
          <button type="submit">Load</button>
        </form>
        {error && <p className="error">{error}</p>}
        {!player && !error && <p className="panel-empty">Load your name to see your stats and quests here.</p>}

        {player && (
          <>
            <div className="player-head">
              <strong>{player.username}</strong>
              <span>Combat level {player.combatLevel}</span>
            </div>
            <div className="osrs-tabs" role="tablist">
              <button role="tab" aria-selected={tab === "stats"} className={tab === "stats" ? "active" : ""} onClick={() => setTab("stats")} title="Skills">
                <img src={icon("Stats_icon.png")} alt="Skills" />
              </button>
              <button role="tab" aria-selected={tab === "quests"} className={tab === "quests" ? "active" : ""} onClick={() => setTab("quests")} title="Quest List">
                <img src={icon("Quest_point_icon.png")} alt="Quest List" />
              </button>
            </div>
            <div className="osrs-frame" role="tabpanel">
              {tab === "stats" ? <SkillsTab player={player} /> : <QuestsTab player={player} />}
            </div>
          </>
        )}
      </aside>
    </>
  );
}

function SkillsTab({ player }: { player: Player }) {
  return (
    <div className="skills">
      {SKILL_GRID.map((skill) => {
        const level = player.levels[skill] ?? 1;
        return (
          <div key={skill} className="skill" title={`${skill}: ${level}`}>
            <img src={icon(`${skill}_icon.png`)} alt="" loading="lazy" />
            <span className="nums" aria-hidden>
              <span className="now">{level}</span>
              <span className="slash">/</span>
              <span className="base">{level}</span>
            </span>
          </div>
        );
      })}
      <div className="skill total">Total level: {player.totalLevel}</div>
    </div>
  );
}

function QuestsTab({ player }: { player: Player }) {
  if (!player.quests) {
    return (
      <p className="osrs-text quest-missing">
        No quest data. Install the WikiSync RuneLite plugin and log in once, then load your name again.
      </p>
    );
  }
  const { completed, inProgress, notStarted } = player.quests;
  const all = [
    ...completed.map((q) => [q, "done"] as const),
    ...inProgress.map((q) => [q, "started"] as const),
    ...notStarted.map((q) => [q, "todo"] as const),
  ].sort((a, b) => a[0].localeCompare(b[0]));

  return (
    <div className="quests">
      <div className="quest-title">Quest List</div>
      <div className="osrs-text quest-count">Completed: {completed.length}/{all.length}</div>
      <ul>
        {all.map(([name, status]) => (
          <li key={name}>
            <a className={status} href={`https://oldschool.runescape.wiki/w/${encodeURIComponent(name.replace(/ /g, "_"))}`} target="_blank" rel="noopener noreferrer">
              {name}
            </a>
          </li>
        ))}
      </ul>
    </div>
  );
}
