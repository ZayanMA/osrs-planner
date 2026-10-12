import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { IconButton } from "./Button";
import { Icon, type IconName } from "./Icon";
import { cx } from "./cx";

export interface MenuItem {
  label: string;
  onSelect: () => void;
  icon?: IconName;
  /** Red text, for delete. */
  danger?: boolean;
  disabled?: boolean;
}

interface MenuProps {
  items: MenuItem[];
  /** The trigger's accessible name, e.g. "More actions". */
  label: string;
  /** Trigger icon; defaults to the three-dot "more" icon. */
  icon?: IconName;
  /** Which edge of the trigger the menu lines up with. */
  align?: "start" | "end";
  size?: "sm" | "md";
  triggerVariant?: "ghost" | "secondary";
  className?: string;
}

/**
 * An overflow menu: a button that opens a list of actions. Arrow keys, Home/End move, Enter or Space
 * picks, Esc or a click outside closes and focus returns to the button.
 */
export function Menu({ items, label, icon = "more", align = "end", size = "md", triggerVariant = "secondary", className }: MenuProps) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const itemRefs = useRef<(HTMLButtonElement | null)[]>([]);

  useEffect(() => {
    if (!open) return;
    itemRefs.current.find((el) => el && !el.disabled)?.focus();
    const onDown = (e: PointerEvent) => {
      if (!root.current?.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("pointerdown", onDown);
    return () => document.removeEventListener("pointerdown", onDown);
  }, [open]);

  function close(refocus = true) {
    setOpen(false);
    if (refocus) trigger.current?.focus();
  }

  function onKeyDown(e: KeyboardEvent) {
    const enabled = itemRefs.current.filter((el): el is HTMLButtonElement => !!el && !el.disabled);
    const at = enabled.indexOf(document.activeElement as HTMLButtonElement);
    const move = (to: number) => {
      e.preventDefault();
      enabled[(to + enabled.length) % enabled.length]?.focus();
    };
    if (e.key === "ArrowDown") move(at + 1);
    else if (e.key === "ArrowUp") move(at - 1);
    else if (e.key === "Home") move(0);
    else if (e.key === "End") move(enabled.length - 1);
    else if (e.key === "Escape") {
      e.preventDefault();
      close();
    } else if (e.key === "Tab") close(false);
  }

  return (
    <div className={cx("menu-ui", className)} ref={root}>
      <IconButton
        ref={trigger}
        icon={icon}
        label={label}
        size={size}
        variant={triggerVariant}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? `${id}-menu` : undefined}
        onClick={() => setOpen((o) => !o)}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown" && !open) {
            e.preventDefault();
            setOpen(true);
          }
        }}
      />
      {open && (
        <div role="menu" id={`${id}-menu`} aria-label={label} className={cx("menu-list", `menu-${align}`)} onKeyDown={onKeyDown}>
          {items.map((item, i) => (
            <button
              key={item.label}
              ref={(el) => { itemRefs.current[i] = el; }}
              type="button"
              role="menuitem"
              tabIndex={-1}
              disabled={item.disabled}
              className={cx("menu-item", item.danger && "menu-item-danger")}
              onClick={() => {
                close();
                item.onSelect();
              }}
            >
              {item.icon && <Icon name={item.icon} size={15} />}
              {item.label}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
