import { createContext, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { api, type PlanCheck, type Player, type TrackingOverview } from "../api";
import { useToast } from "../ui";
import { loose } from "./model";

/** What can be done to the player's tracked quests from anywhere in the app; each resolves once the server has it. */
export interface TrackingActions {
  track: (quest: string, opts?: { group?: string | null; before?: string }) => Promise<void>;
  untrack: (quest: string) => Promise<void>;
  moveQuest: (quest: string, by: -1 | 1) => Promise<void>;
  createGroup: (group: { name: string; parent?: string; quests?: string[] }) => Promise<void>;
  updateGroup: (id: string, change: { name?: string; conditions?: PlanCheck[] | null }) => Promise<void>;
  removeGroup: (id: string, untrack?: boolean) => Promise<void>;
  moveGroup: (id: string, by: -1 | 1) => Promise<void>;
}

interface Tracking {
  username: string | undefined;
  overview: TrackingOverview | null;
  loading: boolean;
  /** Shows an overview the server answered a change with. */
  setOverview: (overview: TrackingOverview) => void;
  /** Loads the overview again, e.g. after a plan ticked a quest. */
  reload: () => void;
  actions: TrackingActions;
  /** Whether the wiki copy has a quick guide for a quest (unknown until the list loads: then yes). */
  hasGuide: (quest: string) => boolean;
  /** Whether a quest is known to have a quick guide (no until the list loads): for links in chat answers. */
  knownGuide: (quest: string) => boolean;
  isTracked: (quest: string) => boolean;
  openGuide: (quest: string | null) => void;
  /** Asks for the player's name when tracking needs it. */
  openAccount: () => void;
}

const Context = createContext<Tracking | null>(null);

const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err));

/**
 * The loaded player's tracked quests, shared by the quest guide and every place a quest is named
 * (the account panel, plans, the quest tree, chat answers), so tracking from any of them shows everywhere.
 */
export function QuestTrackingProvider({ player, onOpenQuest, onOpenAccount, onChanged, children }: {
  player: Player | null;
  onOpenQuest: (quest: string | null) => void;
  onOpenAccount: () => void;
  /** Tracking changed: a finished quest can tick a plan step. */
  onChanged?: () => void;
  children: ReactNode;
}) {
  const toast = useToast();
  const username = player?.username;
  const [overview, setOverview] = useState<TrackingOverview | null>(null);
  const [loading, setLoading] = useState(false);
  const [guides, setGuides] = useState<Set<string> | null>(null);
  const [version, setVersion] = useState(0);

  useEffect(() => {
    api.questGuides().then((list) => setGuides(new Set(list.map(loose))), () => setGuides(null));
  }, []);

  // Again whenever the account changes (a quest finished in game can open a group).
  useEffect(() => {
    if (!username) return setOverview(null);
    let stale = false;
    setLoading(true);
    api.questTracking(username)
      .then((o) => !stale && setOverview(o))
      .catch((err) => !stale && toast({ tone: "danger", message: `Couldn't load your tracked quests: ${errorText(err)}` }))
      .finally(() => !stale && setLoading(false));
    return () => {
      stale = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [username, player, version]);

  // Changes made elsewhere (the AI in chat, a plan step) arrive as they're saved.
  useEffect(() => {
    if (!username) return;
    return api.liveTracking(username, (o) => {
      setOverview(o);
      onChanged?.();
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [username]);

  const value = useMemo<Tracking>(() => {
    async function change(run: (name: string) => Promise<TrackingOverview>, done?: string): Promise<void> {
      if (!username) {
        toast({ message: "Load your name first: tracked quests are kept per account." });
        return onOpenAccount();
      }
      try {
        setOverview(await run(username));
        onChanged?.();
        if (done) toast({ tone: "ok", message: done });
      } catch (err) {
        toast({ tone: "danger", message: `Couldn't save that: ${errorText(err)}` });
      }
    }
    return {
      username,
      overview,
      loading,
      setOverview: (o) => {
        setOverview(o);
        onChanged?.();
      },
      reload: () => setVersion((v) => v + 1),
      actions: {
        track: (q, opts) => change((u) => api.trackQuest(u, q, opts), opts ? undefined : `Tracking ${q}`),
        untrack: (q) => change((u) => api.untrackQuest(u, q), `Stopped tracking ${q}`),
        moveQuest: (q, by) => change((u) => api.moveTrackedQuest(u, q, by)),
        createGroup: (g) => change((u) => api.createQuestGroup(u, g)),
        updateGroup: (id, c) => change((u) => api.updateQuestGroup(u, id, c)),
        removeGroup: (id, untrack) => change((u) => api.removeQuestGroup(u, id, untrack)),
        moveGroup: (id, by) => change((u) => api.moveQuestGroup(u, id, by)),
      },
      hasGuide: (q) => !guides || guides.has(loose(q)),
      knownGuide: (q) => !!guides?.has(loose(q)),
      isTracked: (q) => !!overview?.quests.some((x) => loose(x.quest) === loose(q)),
      openGuide: onOpenQuest,
      openAccount: onOpenAccount,
    };
  }, [username, overview, loading, guides, toast, onOpenQuest, onOpenAccount, onChanged]);

  return <Context.Provider value={value}>{children}</Context.Provider>;
}

export function useTracking(): Tracking {
  const t = useContext(Context);
  if (!t) throw new Error("useTracking needs a QuestTrackingProvider");
  return t;
}

/** The same, or null outside a provider (Markdown is also used where there's none). */
export const useOptionalTracking = () => useContext(Context);
