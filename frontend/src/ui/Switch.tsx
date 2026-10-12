import type { InputHTMLAttributes, ReactNode } from "react";
import { cx } from "./cx";

interface SwitchProps extends Omit<InputHTMLAttributes<HTMLInputElement>, "type" | "onChange" | "checked" | "size"> {
  checked: boolean;
  onChange: (checked: boolean) => void;
  /** Visible label, e.g. "Hide done steps". */
  label: ReactNode;
}

/** An on/off toggle: a real checkbox with role="switch", so Space flips it and screen readers say "on" / "off". */
export function Switch({ checked, onChange, label, className, ...rest }: SwitchProps) {
  return (
    <label className={cx("switch", className)}>
      <input type="checkbox" role="switch" className="switch-input" checked={checked} onChange={(e) => onChange(e.target.checked)} {...rest} />
      <span className="switch-track" aria-hidden>
        <span className="switch-thumb" />
      </span>
      <span className="switch-label">{label}</span>
    </label>
  );
}
