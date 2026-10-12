import type { HTMLAttributes, ReactNode } from "react";
import { cx } from "./cx";

interface CardProps extends HTMLAttributes<HTMLElement> {
  /** Element to render; a section or article when the card has a heading. */
  as?: "div" | "section" | "article" | "li" | "aside";
  padding?: "none" | "sm" | "md" | "lg";
  /** Accent border and tint, e.g. for "Up next". */
  tone?: "default" | "accent" | "sunken";
  children?: ReactNode;
}

/** A bordered surface. */
export function Card({ as: As = "div", padding = "md", tone = "default", className, children, ...rest }: CardProps) {
  return (
    <As className={cx("card", `card-pad-${padding}`, tone !== "default" && `card-${tone}`, className)} {...rest}>
      {children}
    </As>
  );
}
