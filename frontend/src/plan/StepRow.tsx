import { useState, type KeyboardEvent, type MouseEvent, type ReactNode } from "react";
import type { PlanStep } from "../api";
import { Icon, Menu, ProgressBar, Tag, cx, skillColor, type MenuItem } from "../ui";
import { QuestLink } from "../quest/QuestLink";
import { isBlocked, isDone, questUrl, stepFraction } from "./model";

interface StepRowProps {
  step: PlanStep;
  byId: Map<string, PlanStep>;
  /** The tracked account loaded, so a check that couldn't run is worth explaining. */
  canCheck: boolean;
  onTick: (step: PlanStep, done: boolean) => void;
  onJump: (id: string) => void;
  /** "row": a step in a group. "next": a step in the Up next box (no menu, shows how to do it). */
  variant?: "row" | "next";
  /** Just ticked itself: glows for a moment. */
  fresh?: boolean;
  /** Just jumped to from a "waiting on" link. */
  flash?: boolean;
  /** Details shown under the row (a row only). */
  expanded?: boolean;
  onExpandedChange?: (expanded: boolean) => void;
  actions?: MenuItem[];
  onKeyDown?: (e: KeyboardEvent<HTMLLIElement>) => void;
}

const BLOCKERS_SHOWN = 4;

/** "52 → 60", "112 → 200 QP"; once met, "65, needs 50". */
function valueText(s: PlanStep): string | null {
  if (s.current === undefined || s.target === undefined) return null;
  const unit = s.check?.type === "quest_points" ? " QP" : "";
  return s.current >= s.target ? `${s.current}${unit}, needs ${s.target}` : `${s.current} → ${s.target}${unit}`;
}

function valueLabel(s: PlanStep): string {
  const c = s.check;
  if (c?.type === "skill") return `${c.skill} level ${s.current} of ${s.target}`;
  if (c?.type === "combat") return `Combat level ${s.current} of ${s.target}`;
  return `${s.current} of ${s.target} quest points`;
}

/** The full set of status labels, shown with the details. */
function StatusTags({ step, canCheck }: { step: PlanStep; canCheck: boolean }) {
  const c = step.check;
  const tags = [];
  if (step.autoDone) tags.push(<Tag key="auto" tone="ok" icon="check">Done on your account</Tag>);
  else if (step.done) tags.push(<Tag key="hand" tone="ok" variant="outline" icon="check">Ticked by hand</Tag>);
  else if (c?.type === "quest" && step.questStatus === "in_progress") tags.push(<Tag key="q" tone="warn">In progress</Tag>);
  else if (c?.type === "quest" && step.questStatus === "not_started" && !isBlocked(step)) tags.push(<Tag key="q">Not started</Tag>);
  else if (c?.type === "diary" && step.checkStatus === "unmet") tags.push(<Tag key="d">Not done yet</Tag>);
  if (c && step.checkStatus === "unknown" && canCheck && !step.done) {
    tags.push(<Tag key="unknown" tone="warn" icon="info">{step.checkNote ?? "Can't check: tick by hand"}</Tag>);
  }
  return <>{tags}</>;
}

/** The one short status a collapsed row shows: what matters most about the step right now. */
function hint(step: PlanStep, canCheck: boolean): ReactNode {
  if (isDone(step)) return null;
  if (isBlocked(step)) {
    const n = step.blockedBy.length;
    return <Tag className="step-hint-blocked" tone="danger" icon="lock" title={`Waiting on ${n} step${n === 1 ? "" : "s"}`}>Blocked{n > 1 ? ` · ${n}` : ""}</Tag>;
  }
  if (step.check && step.checkStatus === "unknown" && canCheck) {
    return <Tag tone="warn" icon="info" title={step.checkNote ?? "Can't check: tick by hand"}>Tick by hand</Tag>;
  }
  if (step.check?.type === "quest" && step.questStatus === "in_progress") return <Tag tone="warn">In progress</Tag>;
  return null;
}

/** Something to show when the row opens. */
function hasDetails(step: PlanStep, canCheck: boolean): boolean {
  return !!(
    step.method ||
    step.notes ||
    step.sources?.length ||
    step.blockedBy.length ||
    step.autoDone ||
    step.done ||
    (step.check && (step.checkStatus === "unknown" ? canCheck : step.check.type === "quest" || step.check.type === "diary"))
  );
}

/**
 * One plan step as a single line: a checkbox, its title, its progress and one short status. Its method,
 * notes, sources and what it's waiting on open underneath on demand.
 */
export function StepRow({
  step, byId, canCheck, onTick, onJump, variant = "row", fresh, flash, expanded = false, onExpandedChange, actions, onKeyDown,
}: StepRowProps) {
  const [allBlockers, setAllBlockers] = useState(false);
  const done = isDone(step);
  const blocked = isBlocked(step);
  const c = step.check;
  const fraction = done ? null : stepFraction(step);
  const value = done ? null : valueText(step);
  const statusId = `${variant}-status-${step.id}`;
  const detailsId = `step-details-${step.id}`;
  const blockers = allBlockers ? step.blockedBy : step.blockedBy.slice(0, BLOCKERS_SHOWN);
  const expandable = variant === "row" && hasDetails(step, canCheck);
  const open = expandable && expanded;
  // Up next shows how to do the step on a second line; a row keeps it for the details.
  const how = variant === "next" && !done ? step.method ?? step.notes : undefined;

  /** A click on the row's empty space opens it, like the chevron; links, buttons and the checkbox keep theirs. */
  function onRowClick(e: MouseEvent<HTMLDivElement>) {
    if (!expandable || (e.target as HTMLElement).closest("a, button, input, [role=menu]")) return;
    if (window.getSelection()?.toString()) return;
    onExpandedChange?.(!expanded);
  }

  return (
    <li
      className={cx(
        "step",
        `step-${variant}`,
        done && "is-done",
        blocked && "is-blocked",
        open && "is-open",
        expandable && "is-expandable",
        fresh && "is-fresh",
        flash && "is-flash",
      )}
      id={variant === "row" ? `step-${step.id}` : undefined}
      tabIndex={variant === "row" ? -1 : undefined}
      onKeyDown={onKeyDown}
    >
      <div className="step-line" onClick={onRowClick}>
        <span className="step-check-wrap">
          <input
            type="checkbox"
            className="step-check"
            checked={done}
            disabled={step.autoDone}
            aria-label={step.text}
            aria-describedby={statusId}
            title={step.autoDone ? "Your account shows this is done" : undefined}
            onChange={(e) => onTick(step, e.target.checked)}
          />
          {done && <Icon name="check" size={12} strokeWidth={3} className="step-check-tick" />}
          {blocked && <Icon name="lock" size={11} strokeWidth={2.5} className="step-check-lock" />}
        </span>

        <span className="step-main">
          {c?.type === "quest" ? (
            <QuestLink className="step-title" quest={c.quest} href={questUrl(c.quest)}>{step.text}</QuestLink>
          ) : (
            <span className="step-title" title={step.text}>{step.text}</span>
          )}
          {how && <span className="step-how" title={how}>{how}</span>}
        </span>

        <span className="step-aside" id={statusId}>
          {fraction !== null && (
            <ProgressBar
              className="step-bar"
              value={Math.round(fraction * 100)}
              max={100}
              size="sm"
              tone={c?.type === "skill" ? "skill" : "accent"}
              color={c?.type === "skill" ? skillColor(c.skill) : undefined}
              label={c?.type === "skill" ? `${c.skill} progress` : "Progress"}
              valueText={c?.type === "skill" ? `${valueLabel(step)}, ${Math.round(fraction * 100)}% of the XP` : valueLabel(step)}
            />
          )}
          {value && <span className="step-value num" aria-label={valueLabel(step)}>{value}</span>}
          {hint(step, canCheck)}
        </span>

        {variant === "row" && (
          <span className="step-tools">
            {expandable ? (
              <button
                type="button"
                className="step-toggle"
                aria-expanded={open}
                aria-controls={detailsId}
                aria-label={`${open ? "Hide" : "Show"} details for "${step.text}"`}
                title={open ? "Hide details" : "Show details"}
                onClick={() => onExpandedChange?.(!expanded)}
              >
                <Icon name="chevronDown" size={16} />
              </button>
            ) : (
              <span className="step-toggle-space" aria-hidden />
            )}
            {actions && actions.length > 0 && (
              <Menu className="step-menu" items={actions} label={`Actions for "${step.text}"`} size="sm" triggerVariant="ghost" />
            )}
          </span>
        )}
      </div>

      {open && (
        <div className="step-details" id={detailsId}>
          {step.method && <p className="step-method"><span className="step-detail-label">How</span>{step.method}</p>}
          {step.notes && <p className="step-notes">{step.notes}</p>}
          <div className="step-tags"><StatusTags step={step} canCheck={canCheck} /></div>
          {!!step.sources?.length && (
            <ul className="step-sources" aria-label="Sources">
              {step.sources.map((src) => (
                <li key={src.url}><a href={src.url} target="_blank" rel="noopener noreferrer">{src.title}</a></li>
              ))}
            </ul>
          )}
          {blocked && (
            <div className="step-blockers">
              <span className="step-detail-label">Waiting on</span>
              {blockers.map((id) => (
                <button key={id} type="button" className="step-blocker" onClick={() => onJump(id)} title="Go to this step">
                  {byId.get(id)?.text ?? id}
                </button>
              ))}
              {step.blockedBy.length > BLOCKERS_SHOWN && (
                <button type="button" className="step-blocker-more" aria-expanded={allBlockers} onClick={() => setAllBlockers(!allBlockers)}>
                  {allBlockers ? "Show fewer" : `+${step.blockedBy.length - BLOCKERS_SHOWN} more`}
                </button>
              )}
            </div>
          )}
        </div>
      )}
    </li>
  );
}
