import { useState, type KeyboardEvent } from "react";
import type { PlanStep } from "../api";
import { Icon, Menu, ProgressBar, Tag, cx, skillColor, type MenuItem } from "../ui";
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
  if (isBlocked(step)) {
    const n = step.blockedBy.length;
    tags.push(<Tag key="blocked" tone="danger" icon="lock">Blocked by {n} step{n === 1 ? "" : "s"}</Tag>);
  }
  return <>{tags}</>;
}

/** One plan step: a checkbox, its title, the account's value against the target, and what it's waiting on. */
export function StepRow({ step, byId, canCheck, onTick, onJump, variant = "row", fresh, flash, actions, onKeyDown }: StepRowProps) {
  const [allBlockers, setAllBlockers] = useState(false);
  const done = isDone(step);
  const blocked = isBlocked(step);
  const c = step.check;
  const fraction = done ? null : stepFraction(step);
  const value = valueText(step);
  const statusId = `${variant}-status-${step.id}`;
  const how = variant === "next" ? step.method ?? step.notes : step.method;
  const blockers = allBlockers ? step.blockedBy : step.blockedBy.slice(0, BLOCKERS_SHOWN);

  return (
    <li
      className={cx(
        "step",
        `step-${variant}`,
        done && "is-done",
        blocked && "is-blocked",
        fraction !== null && "has-bar",
        fresh && "is-fresh",
        flash && "is-flash",
      )}
      id={variant === "row" ? `step-${step.id}` : undefined}
      tabIndex={variant === "row" ? -1 : undefined}
      onKeyDown={onKeyDown}
    >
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

      <div className="step-body">
        {c?.type === "quest" ? (
          <a className="step-title" href={questUrl(c.quest)} target="_blank" rel="noopener noreferrer" title={`${c.quest} on the wiki`}>
            {step.text}
            <Icon name="external" size={12} className="step-title-icon" />
          </a>
        ) : (
          <span className="step-title">{step.text}</span>
        )}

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

        <span className="step-aside" id={statusId}>
          {value && <span className="step-value num" aria-label={valueLabel(step)}>{value}</span>}
          {variant === "row" && <StatusTags step={step} canCheck={canCheck} />}
        </span>

        {how && !done && <span className="step-how">{how}</span>}

        {variant === "row" && !done && (step.notes || !!step.sources?.length || blocked) && (
          <div className="step-extra">
            {step.notes && <p className="step-notes">{step.notes}</p>}
            {!!step.sources?.length && (
              <ul className="step-sources" aria-label="Sources">
                {step.sources.map((src) => (
                  <li key={src.url}><a href={src.url} target="_blank" rel="noopener noreferrer">{src.title}</a></li>
                ))}
              </ul>
            )}
            {blocked && (
              <div className="step-blockers">
                <span className="step-blockers-label">Waiting on</span>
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
      </div>

      {actions && actions.length > 0 && (
        <Menu className="step-menu" items={actions} label={`Actions for "${step.text}"`} size="sm" triggerVariant="ghost" />
      )}
    </li>
  );
}
