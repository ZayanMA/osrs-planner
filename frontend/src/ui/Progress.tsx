import type { ReactNode } from "react";
import { cx } from "./cx";
import type { Tone } from "./Tag";

interface ProgressBarProps {
  value: number;
  max?: number;
  /** Accessible name, e.g. "Agility progress". */
  label: string;
  /** Spoken value, e.g. "52 of 60". Defaults to a percentage. */
  valueText?: string;
  tone?: Exclude<Tone, "neutral"> | "skill";
  /** With tone "skill", the CSS colour to fill with, e.g. "var(--skill-agility)". */
  color?: string;
  size?: "xs" | "sm" | "md";
  className?: string;
}

const clamp = (n: number) => Math.max(0, Math.min(1, n));

/** A horizontal progress bar with role="progressbar". */
export function ProgressBar({ value, max = 1, label, valueText, tone = "accent", color, size = "sm", className }: ProgressBarProps) {
  const fraction = max > 0 ? clamp(value / max) : 0;
  return (
    <div
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={max}
      aria-valuenow={value}
      aria-valuetext={valueText}
      className={cx("progress", `progress-${size}`, `progress-${tone}`, className)}
    >
      <div className="progress-fill" style={{ width: `${fraction * 100}%`, ...(color ? { background: color } : {}) }} />
    </div>
  );
}

interface ProgressRingProps {
  value: number;
  max?: number;
  label: string;
  valueText?: string;
  /** Diameter in px. */
  size?: number;
  /** Stroke width in px. */
  thickness?: number;
  tone?: Exclude<Tone, "neutral">;
  /** Shown in the middle, e.g. "7/24". */
  children?: ReactNode;
  /** Spins with no value, for work of unknown length. */
  indeterminate?: boolean;
  className?: string;
}

/** A circular progress indicator, optionally with content in the middle. */
export function ProgressRing({ value, max = 1, label, valueText, size = 48, thickness = 5, tone = "accent", children, indeterminate, className }: ProgressRingProps) {
  const r = (size - thickness) / 2;
  const c = 2 * Math.PI * r;
  const fraction = indeterminate ? 0.25 : max > 0 ? clamp(value / max) : 0;
  return (
    <div
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={indeterminate ? undefined : max}
      aria-valuenow={indeterminate ? undefined : value}
      aria-valuetext={valueText}
      className={cx("ring", `ring-${tone}`, indeterminate && "ring-spin", className)}
      style={{ width: size, height: size }}
    >
      <svg width={size} height={size} viewBox={`0 0 ${size} ${size}`} aria-hidden>
        <circle className="ring-track" cx={size / 2} cy={size / 2} r={r} strokeWidth={thickness} />
        <circle
          className="ring-arc"
          cx={size / 2}
          cy={size / 2}
          r={r}
          strokeWidth={thickness}
          strokeDasharray={c}
          strokeDashoffset={c * (1 - fraction)}
          transform={`rotate(-90 ${size / 2} ${size / 2})`}
        />
      </svg>
      {children !== undefined && <div className="ring-label">{children}</div>}
    </div>
  );
}
