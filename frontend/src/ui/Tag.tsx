import type { HTMLAttributes, ReactNode } from "react";
import { Icon, type IconName } from "./Icon";
import { cx } from "./cx";

export type Tone = "neutral" | "accent" | "ok" | "warn" | "danger";

interface TagProps extends HTMLAttributes<HTMLSpanElement> {
  tone?: Tone;
  /** "soft": tinted fill (default). "outline": border only, for low-emphasis labels like "Members". */
  variant?: "soft" | "outline";
  icon?: IconName;
  children: ReactNode;
}

/** A small status label: "Done on your account", "Blocked by …", "Beta". */
export function Tag({ tone = "neutral", variant = "soft", icon, className, children, ...rest }: TagProps) {
  return (
    <span className={cx("tag-ui", `tag-${tone}`, `tag-${variant}`, className)} {...rest}>
      {icon && <Icon name={icon} size={12} strokeWidth={2.5} />}
      {children}
    </span>
  );
}

/** A count bubble, e.g. new auto-ticked steps. Give it an aria-label that says what it counts. */
export function Badge({ tone = "accent", className, children, ...rest }: HTMLAttributes<HTMLSpanElement> & { tone?: Tone }) {
  return (
    <span className={cx("badge-ui", `badge-${tone}`, className)} {...rest}>
      {children}
    </span>
  );
}
