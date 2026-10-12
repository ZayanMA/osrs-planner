import { useId, useState, type ReactNode } from "react";
import { Icon } from "./Icon";
import { cx } from "./cx";

interface CollapsibleProps {
  /** The header's main text. Rendered inside a heading of level `headingLevel`. */
  title: ReactNode;
  headingLevel?: 2 | 3 | 4;
  /** Shown after the title, e.g. "3 / 9". */
  meta?: ReactNode;
  /** Shown at the right end of the header, e.g. a small ProgressBar. */
  aside?: ReactNode;
  /** Uncontrolled start state. */
  defaultOpen?: boolean;
  /** Controlled state; pass with onOpenChange. */
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  /** "card": a bordered group (plan step groups). "plain": just the header row (tool traces, sidebar sections). */
  variant?: "card" | "plain";
  children: ReactNode;
  className?: string;
  id?: string;
}

/** A section whose body can be shown and hidden. The header is a real button with aria-expanded. */
export function Collapsible({ title, headingLevel = 3, meta, aside, defaultOpen = true, open: controlled, onOpenChange, variant = "card", children, className, id }: CollapsibleProps) {
  const [own, setOwn] = useState(defaultOpen);
  const open = controlled ?? own;
  const auto = useId();
  const bodyId = `${id ?? auto}-body`;
  const H = `h${headingLevel}` as "h2" | "h3" | "h4";

  function toggle() {
    if (controlled === undefined) setOwn(!open);
    onOpenChange?.(!open);
  }

  return (
    <section className={cx("collapsible", `collapsible-${variant}`, open && "is-open", className)} id={id}>
      <H className="collapsible-heading">
        <button type="button" className="collapsible-trigger" aria-expanded={open} aria-controls={bodyId} onClick={toggle}>
          <Icon name="chevronRight" size={16} className="icon collapsible-chevron" />
          <span className="collapsible-title">{title}</span>
          {meta !== undefined && <span className="collapsible-meta">{meta}</span>}
        </button>
        {aside && <span className="collapsible-aside">{aside}</span>}
      </H>
      <div id={bodyId} className="collapsible-body" hidden={!open}>
        {children}
      </div>
    </section>
  );
}
