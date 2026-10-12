import { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { IconButton } from "./Button";
import { Icon } from "./Icon";
import { cx } from "./cx";

export interface ToastOptions {
  message: ReactNode;
  tone?: "neutral" | "ok" | "danger";
  /** An optional action button, e.g. { label: "View", onClick }. */
  action?: { label: string; onClick: () => void };
  /** Milliseconds before it goes; 0 keeps it until dismissed. Defaults to 5000 (errors: 0). */
  duration?: number;
}

interface ToastItem extends ToastOptions {
  id: number;
}

type ShowToast = (options: ToastOptions) => () => void;

const ToastContext = createContext<ShowToast | null>(null);

/** Provides `useToast()` and renders the toast stack. Mount once near the root. */
export function ToastProvider({ children }: { children: ReactNode }) {
  const [items, setItems] = useState<ToastItem[]>([]);
  const next = useRef(1);

  const dismiss = useCallback((id: number) => setItems((list) => list.filter((t) => t.id !== id)), []);

  const show = useCallback<ShowToast>((options) => {
    const id = next.current++;
    setItems((list) => [...list.slice(-3), { ...options, id }]);
    return () => dismiss(id);
  }, [dismiss]);

  return (
    <ToastContext.Provider value={show}>
      {children}
      {/* Polite: toasts confirm things the user did; errors use role="alert" on the toast itself. */}
      <div className="toasts" aria-live="polite" aria-relevant="additions">
        {items.map((t) => <Toast key={t.id} item={t} onDismiss={() => dismiss(t.id)} />)}
      </div>
    </ToastContext.Provider>
  );
}

function Toast({ item, onDismiss }: { item: ToastItem; onDismiss: () => void }) {
  const tone = item.tone ?? "neutral";
  const duration = item.duration ?? (tone === "danger" ? 0 : 5000);
  const [paused, setPaused] = useState(false);
  // The provider re-renders often; keep the timer from restarting each time it hands us a new callback.
  const dismissRef = useRef(onDismiss);
  dismissRef.current = onDismiss;

  useEffect(() => {
    if (!duration || paused) return;
    const timer = window.setTimeout(() => dismissRef.current(), duration);
    return () => window.clearTimeout(timer);
  }, [duration, paused]);

  return (
    <div
      className={cx("toast", `toast-${tone}`)}
      role={tone === "danger" ? "alert" : "status"}
      onMouseEnter={() => setPaused(true)}
      onMouseLeave={() => setPaused(false)}
      onFocus={() => setPaused(true)}
      onBlur={() => setPaused(false)}
    >
      {tone !== "neutral" && (
        <span className="toast-icon"><Icon name={tone === "ok" ? "check" : "alert"} size={14} strokeWidth={2.5} /></span>
      )}
      <div className="toast-message">{item.message}</div>
      {item.action && (
        <button
          type="button"
          className="toast-action"
          onClick={() => {
            item.action!.onClick();
            onDismiss();
          }}
        >
          {item.action.label}
        </button>
      )}
      <IconButton icon="x" label="Dismiss" size="sm" className="toast-close" onClick={onDismiss} />
    </div>
  );
}

/** `const toast = useToast(); toast({ message: "Plan saved", tone: "ok" })`. Returns a function that dismisses it. */
export function useToast(): ShowToast {
  const show = useContext(ToastContext);
  if (!show) throw new Error("useToast needs a <ToastProvider> above it");
  return show;
}
