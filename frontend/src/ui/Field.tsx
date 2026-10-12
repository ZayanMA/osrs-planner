import { cloneElement, forwardRef, isValidElement, useId, type InputHTMLAttributes, type ReactElement, type ReactNode, type SelectHTMLAttributes, type TextareaHTMLAttributes } from "react";
import { cx } from "./cx";

interface ControlExtras {
  /** Draws the control in the error colour and sets aria-invalid. */
  invalid?: boolean;
  size?: "sm" | "md";
}

export type InputProps = Omit<InputHTMLAttributes<HTMLInputElement>, "size"> & ControlExtras;

export const Input = forwardRef<HTMLInputElement, InputProps>(function Input({ invalid, size = "md", className, ...rest }, ref) {
  return <input ref={ref} className={cx("control", `control-${size}`, className)} aria-invalid={invalid || undefined} {...rest} />;
});

export type SelectProps = Omit<SelectHTMLAttributes<HTMLSelectElement>, "size"> & ControlExtras;

export const Select = forwardRef<HTMLSelectElement, SelectProps>(function Select({ invalid, size = "md", className, children, ...rest }, ref) {
  return (
    <select ref={ref} className={cx("control", "control-select", `control-${size}`, className)} aria-invalid={invalid || undefined} {...rest}>
      {children}
    </select>
  );
});

export type TextareaProps = TextareaHTMLAttributes<HTMLTextAreaElement> & { invalid?: boolean };

export const Textarea = forwardRef<HTMLTextAreaElement, TextareaProps>(function Textarea({ invalid, className, ...rest }, ref) {
  return <textarea ref={ref} className={cx("control", "control-textarea", className)} aria-invalid={invalid || undefined} {...rest} />;
});

interface FieldProps {
  label: ReactNode;
  /** Help text under the control. */
  hint?: ReactNode;
  /** Error text under the control; also marks the control invalid. */
  error?: ReactNode;
  /** One control (Input, Select, Textarea). Field gives it an id and links the label, hint and error to it. */
  children: ReactElement<{ id?: string; "aria-describedby"?: string; invalid?: boolean }>;
  className?: string;
}

/** A labelled form control with optional hint and error text. */
export function Field({ label, hint, error, children, className }: FieldProps) {
  const id = useId();
  const hintId = hint ? `${id}-hint` : undefined;
  const errorId = error ? `${id}-error` : undefined;
  const describedBy = [hintId, errorId].filter(Boolean).join(" ") || undefined;
  const control = isValidElement(children)
    ? cloneElement(children, { id, "aria-describedby": describedBy, ...(error ? { invalid: true } : {}) })
    : children;
  return (
    <div className={cx("ui-field", className)}>
      <label className="ui-field-label" htmlFor={id}>{label}</label>
      {control}
      {hint && <small id={hintId} className="ui-field-hint">{hint}</small>}
      {error && <small id={errorId} className="ui-field-error" role="alert">{error}</small>}
    </div>
  );
}
