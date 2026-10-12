import { useId, useRef, type KeyboardEvent, type ReactNode } from "react";
import { cx } from "./cx";

export interface TabItem<T extends string> {
  id: T;
  label: ReactNode;
  /** Accessible name when the label is only an icon. */
  ariaLabel?: string;
}

interface TabsProps<T extends string> {
  items: TabItem<T>[];
  value: T;
  onChange: (id: T) => void;
  /** "segmented": pill switcher (views, filters). "underline": section tabs. */
  variant?: "segmented" | "underline";
  size?: "sm" | "md";
  /** Names the tab list for screen readers. */
  label: string;
  /** Prefix for tab and panel ids; pair a panel with `tabPanelProps(idPrefix, id)`. */
  idPrefix?: string;
  className?: string;
}

/**
 * Tabs with roving focus: Left/Right (and Home/End) move between tabs and select them.
 * Render the selected panel yourself and spread `tabPanelProps(prefix, value)` on it.
 */
export function Tabs<T extends string>({ items, value, onChange, variant = "segmented", size = "md", label, idPrefix, className }: TabsProps<T>) {
  const auto = useId();
  const prefix = idPrefix ?? auto;
  const refs = useRef<(HTMLButtonElement | null)[]>([]);

  function onKeyDown(e: KeyboardEvent, index: number) {
    const last = items.length - 1;
    const next = e.key === "ArrowRight" ? (index === last ? 0 : index + 1)
      : e.key === "ArrowLeft" ? (index === 0 ? last : index - 1)
      : e.key === "Home" ? 0
      : e.key === "End" ? last
      : null;
    if (next === null) return;
    e.preventDefault();
    refs.current[next]?.focus();
    onChange(items[next].id);
  }

  return (
    <div role="tablist" aria-label={label} className={cx("tabs", `tabs-${variant}`, `tabs-${size}`, className)}>
      {items.map((item, i) => {
        const selected = item.id === value;
        return (
          <button
            key={item.id}
            ref={(el) => { refs.current[i] = el; }}
            type="button"
            role="tab"
            id={`${prefix}-tab-${item.id}`}
            aria-controls={`${prefix}-panel-${item.id}`}
            aria-selected={selected}
            aria-label={item.ariaLabel}
            tabIndex={selected ? 0 : -1}
            className="tab"
            onClick={() => onChange(item.id)}
            onKeyDown={(e) => onKeyDown(e, i)}
          >
            {item.label}
          </button>
        );
      })}
    </div>
  );
}

interface SegmentedProps<T extends string> {
  items: TabItem<T>[];
  value: T;
  onChange: (id: T) => void;
  /** Names the group for screen readers. */
  label: string;
  size?: "sm" | "md";
  className?: string;
}

/**
 * Looks like segmented Tabs but is a radio group: use it for a setting or a view option that doesn't
 * swap a panel (theme, "By kind / In order"). Arrow keys move and select.
 */
export function SegmentedControl<T extends string>({ items, value, onChange, label, size = "md", className }: SegmentedProps<T>) {
  const refs = useRef<(HTMLButtonElement | null)[]>([]);
  function onKeyDown(e: KeyboardEvent, index: number) {
    const last = items.length - 1;
    const next = e.key === "ArrowRight" || e.key === "ArrowDown" ? (index === last ? 0 : index + 1)
      : e.key === "ArrowLeft" || e.key === "ArrowUp" ? (index === 0 ? last : index - 1)
      : null;
    if (next === null) return;
    e.preventDefault();
    refs.current[next]?.focus();
    onChange(items[next].id);
  }
  return (
    <div role="radiogroup" aria-label={label} className={cx("tabs", "tabs-segmented", `tabs-${size}`, className)}>
      {items.map((item, i) => {
        const checked = item.id === value;
        return (
          <button
            key={item.id}
            ref={(el) => { refs.current[i] = el; }}
            type="button"
            role="radio"
            aria-checked={checked}
            aria-label={item.ariaLabel}
            tabIndex={checked ? 0 : -1}
            className="tab"
            onClick={() => onChange(item.id)}
            onKeyDown={(e) => onKeyDown(e, i)}
          >
            {item.label}
          </button>
        );
      })}
    </div>
  );
}

/** Props for the panel that belongs to tab `id` of a Tabs with the same `idPrefix`. */
export function tabPanelProps(idPrefix: string, id: string) {
  return { role: "tabpanel" as const, id: `${idPrefix}-panel-${id}`, "aria-labelledby": `${idPrefix}-tab-${id}`, tabIndex: 0 };
}
