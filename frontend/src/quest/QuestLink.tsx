import type { ReactNode } from "react";
import { Menu, type MenuItem } from "../ui";
import { wikiLink } from "./model";
import { useOptionalTracking } from "./tracking";

/**
 * A quest's name that opens a small menu (click, right-click or the keyboard): Open guide, Track or
 * Stop tracking, and Open wiki page. Outside the app's tracking (no provider) it's a plain wiki link.
 */
export function QuestLink({ quest, children, href, className }: { quest: string; children?: ReactNode; href?: string; className?: string }) {
  const t = useOptionalTracking();
  const wiki = href ?? wikiLink(quest);
  if (!t) return <a href={wiki} target="_blank" rel="noopener noreferrer" className={className}>{children ?? quest}</a>;
  return <Menu className={className} trigger={children ?? quest} label={`${quest}: quest actions`} align="start" items={questMenuItems(t, quest, wiki)} />;
}

/** The quest menu's items, also used where a quest already has an actions menu of its own. */
export function questMenuItems(t: NonNullable<ReturnType<typeof useOptionalTracking>>, quest: string, wiki = wikiLink(quest)): MenuItem[] {
  const items: MenuItem[] = [];
  if (t.hasGuide(quest)) {
    items.push({ label: "Open guide", icon: "book", onSelect: () => t.openGuide(quest) });
    if (t.isTracked(quest)) items.push({ label: "Stop tracking", icon: "x", onSelect: () => t.actions.untrack(quest) });
    else items.push({ label: t.username ? "Track" : "Track (load your name first)", icon: "listChecks", onSelect: () => t.actions.track(quest) });
  }
  items.push({ label: "Open wiki page", icon: "external", onSelect: () => window.open(wiki, "_blank", "noopener,noreferrer") });
  return items;
}
