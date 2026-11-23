import { useEffect, useState } from "react";
import { api, type DesktopAction } from "./api";

/** Asked once: whether the planner is running inside the desktop app doesn't change while it's open. */
let actions: Promise<DesktopAction[] | null> | undefined;

/** The desktop app's actions, or null outside it (and while the first answer is on its way). */
export function useDesktopActions(): DesktopAction[] | null {
  const [list, setList] = useState<DesktopAction[] | null>(null);
  useEffect(() => {
    actions ??= api.desktop();
    let live = true;
    actions.then((a) => live && setList(a));
    return () => {
      live = false;
    };
  }, []);
  return list;
}

const mac = /Mac|iPhone|iPad/.test(navigator.platform);

/**
 * The keyboard shortcuts the desktop app's menu bar used to give on Windows and Linux, which no
 * longer have one (#100): Ctrl+, for App settings, and Ctrl+R or F5 to reload. macOS keeps its
 * menu, which handles them itself.
 */
export function useDesktopShortcuts(desktop: DesktopAction[] | null) {
  useEffect(() => {
    if (!desktop || mac) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.ctrlKey && !e.altKey && !e.shiftKey && e.key === ",") {
        e.preventDefault();
        void api.desktopAction("app-settings");
      } else if (e.key === "F5" || (e.ctrlKey && !e.altKey && e.key.toLowerCase() === "r")) {
        e.preventDefault();
        location.reload();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [desktop]);
}
