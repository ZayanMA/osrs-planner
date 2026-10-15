import { useEffect, useState } from "react";
import type { EdgeKind, Player, WikiStatus } from "../api";
import Explore, { DEFAULT_EXPLORE, type ExploreState } from "./Explore";
import Overview from "./Overview";
import PageSearch from "./PageSearch";
import { EDGE_KINDS, GROUPS, type GroupId } from "./palette";
import QuestTree from "./QuestTree";
import "./map.css";

/** One line per view for a first visit, until dismissed. */
const INTRO: Record<"overview" | "explore" | "quests", string> = {
  overview: "Overview: what's in your wiki copy and how its topics link. Click a folder to look inside, or a grid cell for example links.",
  explore: "Explore: the pages linked to one page. Click a dot to see its details; double-click it to add its own links.",
  quests: "Quest tree: every quest and the quests it needs. Load your name to see what's done and what you can start next.",
};
const INTRO_KEY = "osrs-planner:map-intro-seen";

function useIntro(): [boolean, () => void] {
  const [seen, setSeen] = useState(() => {
    try {
      return localStorage.getItem(INTRO_KEY) === "1";
    } catch {
      return false;
    }
  });
  const dismiss = () => {
    setSeen(true);
    try {
      localStorage.setItem(INTRO_KEY, "1");
    } catch {
      // Private mode: it'll show again next time.
    }
  };
  return [!seen, dismiss];
}

type Tab = "overview" | "explore" | "quests";

interface Route {
  tab: Tab;
  explore: ExploreState | null;
  quest: string | null;
}

/** The map's place lives in the URL hash (#/map/explore?focus=…), so it survives a reload and the back button works. */
function parseRoute(hash: string): Route {
  const [path, query = ""] = hash.replace(/^#\/map\/?/, "").split("?");
  const q = new URLSearchParams(query);
  const tab: Tab = path === "explore" || path === "quests" ? path : "overview";
  const focus = q.get("focus");
  const listOf = <T extends string>(key: string, allowed: readonly T[], fallback: T[]) => {
    const v = q.get(key);
    return v === null ? fallback : (v.split(",").filter((x) => (allowed as readonly string[]).includes(x)) as T[]);
  };
  return {
    tab,
    explore: tab === "explore" && focus ? {
      focus,
      depth: Math.min(Math.max(Number(q.get("depth")) || DEFAULT_EXPLORE.depth, 1), 3),
      kinds: listOf<EdgeKind>("kinds", EDGE_KINDS, DEFAULT_EXPLORE.kinds),
      groups: listOf<GroupId>("groups", GROUPS.map((g) => g.id), DEFAULT_EXPLORE.groups),
      limit: Number(q.get("limit")) || DEFAULT_EXPLORE.limit,
    } : null,
    quest: tab === "quests" ? focus : null,
  };
}

function hashOf(r: Route): string {
  if (r.tab === "explore" && r.explore) {
    const e = r.explore;
    const q = new URLSearchParams({ focus: e.focus });
    if (e.depth !== DEFAULT_EXPLORE.depth) q.set("depth", String(e.depth));
    if (e.kinds.join() !== DEFAULT_EXPLORE.kinds.join()) q.set("kinds", e.kinds.join(","));
    if (e.groups.length !== GROUPS.length) q.set("groups", e.groups.join(","));
    if (e.limit !== DEFAULT_EXPLORE.limit) q.set("limit", String(e.limit));
    return `#/map/explore?${q}`;
  }
  if (r.tab === "quests") return `#/map/quests${r.quest ? `?${new URLSearchParams({ focus: r.quest })}` : ""}`;
  return `#/map/${r.tab}`;
}

interface Props {
  wiki: WikiStatus | null;
  player: Player | null;
  onOpenSettings: () => void;
  /** Starts the wiki download (or the sync that rebuilds its database). */
  onDownload: () => void;
}

export default function WikiMapView({ wiki, player, onOpenSettings, onDownload }: Props) {
  const [route, setRoute] = useState(() => parseRoute(location.hash));
  // Explore's last graph, so switching tabs and back doesn't lose it.
  const [lastExplore, setLastExplore] = useState<ExploreState | null>(route.explore);
  const [showIntro, dismissIntro] = useIntro();

  useEffect(() => {
    const onHash = () => {
      const r = parseRoute(location.hash);
      setRoute(r);
      if (r.explore) setLastExplore(r.explore);
    };
    addEventListener("hashchange", onHash);
    return () => removeEventListener("hashchange", onHash);
  }, []);

  /** push: a new place worth going back to (a new focus or tab); otherwise a filter tweak that replaces the current entry. */
  function go(r: Route, push = true) {
    const hash = hashOf(r);
    if (push) location.hash = hash;
    else history.replaceState(null, "", hash);
    setRoute(r);
    if (r.explore) setLastExplore(r.explore);
  }

  const explore = (focus: string) => go({ tab: "explore", explore: { ...(lastExplore ?? DEFAULT_EXPLORE), focus }, quest: null });
  const questTree = (quest: string | null) => go({ tab: "quests", explore: null, quest });

  if (!wiki) return <p className="muted map-message">Loading…</p>;
  if (wiki.running && (!wiki.available || wiki.needsDatabase)) {
    return (
      <div className="map-empty">
        <h2>Downloading the wiki</h2>
        <p>The map shows up once the local wiki copy has finished downloading. The ring in the top bar shows how far it's got.</p>
      </div>
    );
  }
  if (!wiki.available || wiki.needsDatabase) {
    return (
      <div className="map-empty">
        <h2>The wiki map needs a local wiki copy</h2>
        <p>
          {wiki.available
            ? "Your local wiki copy is from an older version of the app and has no database for the map yet. A sync downloads it again (about 15 minutes)."
            : "The map draws the pages in your local copy of the OSRS Wiki and how they link: quests and their prerequisites, where NPCs are, what monsters drop. Download the copy first (about 15 minutes)."}
        </p>
        <div className="map-empty-actions">
          <button onClick={onDownload}>{wiki.partial ? "Resume download" : wiki.available ? "Sync now" : "Download the wiki"}</button>
          <button onClick={onOpenSettings}>Open Settings → Local wiki copy</button>
        </div>
      </div>
    );
  }

  const tabs: { id: Tab; label: string }[] = [
    { id: "overview", label: "Overview" },
    { id: "explore", label: "Explore" },
    { id: "quests", label: "Quest tree" },
  ];

  return (
    <div className="wiki-map">
      <div className="map-toolbar">
        <div className="map-tabs" role="tablist" aria-label="Wiki map views">
          {tabs.map((t) => (
            <button
              key={t.id}
              role="tab"
              aria-selected={route.tab === t.id}
              className={route.tab === t.id ? "active" : ""}
              onClick={() => {
                if (t.id === "explore") go({ tab: "explore", explore: lastExplore, quest: null });
                else if (t.id === "quests") questTree(route.quest);
                else go({ tab: "overview", explore: null, quest: null });
              }}
            >
              {t.label}
            </button>
          ))}
        </div>
        <PageSearch onPick={(title) => (route.tab === "quests" ? questTree(title) : explore(title))} placeholder={route.tab === "quests" ? "Find a quest…" : "Find a page, e.g. Dragon Slayer II"} />
      </div>

      {showIntro && (
        <div className="map-intro" role="note">
          <ul>
            {tabs.map((t) => <li key={t.id} className={route.tab === t.id ? "current" : ""}>{INTRO[t.id]}</li>)}
          </ul>
          <button className="chip" onClick={dismissIntro}>Got it</button>
        </div>
      )}

      {route.tab === "overview" && <Overview onExplore={explore} />}
      {route.tab === "explore" && (route.explore ? (
        <Explore state={route.explore} onChange={(s) => go({ ...route, explore: s }, s.focus !== route.explore!.focus)} onOpenQuestTree={questTree} />
      ) : (
        <div className="map-empty">
          <h2>Pick a page to explore</h2>
          <p>Search above for a quest, monster, NPC, item or place to see what it connects to.</p>
          <div className="presets">
            {["Dragon Slayer II", "Abyssal demon", "Varrock", "Zulrah"].map((t) => <button key={t} className="chip" onClick={() => explore(t)}>{t}</button>)}
          </div>
        </div>
      ))}
      {route.tab === "quests" && <QuestTree focus={route.quest} player={player} onFocus={questTree} onExplore={explore} />}
    </div>
  );
}
