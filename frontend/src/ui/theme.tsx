import { useSyncExternalStore } from "react";
import { SegmentedControl } from "./Tabs";
import { Icon } from "./Icon";

export type ThemeChoice = "system" | "light" | "dark";

const KEY = "osrs-planner:theme";

export function readTheme(): ThemeChoice {
  try {
    const v = localStorage.getItem(KEY);
    return v === "light" || v === "dark" ? v : "system";
  } catch {
    return "system";
  }
}

/** Puts the choice on <html data-theme>, which tokens.css reads. "system" removes it so the OS decides. */
export function applyTheme(choice: ThemeChoice) {
  const root = document.documentElement;
  if (choice === "system") delete root.dataset.theme;
  else root.dataset.theme = choice;
}

// One shared value, so every theme control on screen shows the same choice.
let current: ThemeChoice = readTheme();
const listeners = new Set<() => void>();

function setTheme(choice: ThemeChoice) {
  current = choice;
  applyTheme(choice);
  try {
    if (choice === "system") localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, choice);
  } catch {
    // Private mode etc.: the choice lasts until reload.
  }
  listeners.forEach((l) => l());
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** The saved theme choice and a setter that applies and remembers it. */
export function useTheme(): [ThemeChoice, (choice: ThemeChoice) => void] {
  const choice = useSyncExternalStore(subscribe, () => current);
  return [choice, setTheme];
}

/** System / Light / Dark switch. */
export function ThemeSwitch({ size = "sm" }: { size?: "sm" | "md" }) {
  const [choice, set] = useTheme();
  return (
    <SegmentedControl<ThemeChoice>
      label="Theme"
      size={size}
      value={choice}
      onChange={set}
      items={[
        { id: "system", label: <><Icon name="monitor" size={14} />System</> },
        { id: "light", label: <><Icon name="sun" size={14} />Light</> },
        { id: "dark", label: <><Icon name="moon" size={14} />Dark</> },
      ]}
    />
  );
}
