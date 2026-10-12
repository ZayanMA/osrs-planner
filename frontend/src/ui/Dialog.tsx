import { createContext, useCallback, useContext, useEffect, useId, useRef, useState, type ReactNode } from "react";
import { Button } from "./Button";
import { IconButton } from "./Button";
import { cx } from "./cx";

interface DialogProps {
  open: boolean;
  onClose: () => void;
  title: ReactNode;
  /** Short text under the title. */
  description?: ReactNode;
  children?: ReactNode;
  /** Buttons along the bottom, right-aligned. */
  footer?: ReactNode;
  size?: "sm" | "md";
  className?: string;
}

/**
 * A modal dialog on the native <dialog> element: focus moves into it and stays there, Esc closes it,
 * the page behind is inert, and focus returns to where it was on close. Clicking the backdrop closes it.
 */
export function Dialog({ open, onClose, title, description, children, footer, size = "md", className }: DialogProps) {
  const ref = useRef<HTMLDialogElement>(null);
  const id = useId();

  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    if (open && !el.open) el.showModal();
    if (!open && el.open) el.close();
  }, [open]);

  return (
    <dialog
      ref={ref}
      className={cx("dialog", `dialog-${size}`, className)}
      aria-labelledby={`${id}-title`}
      aria-describedby={description ? `${id}-desc` : undefined}
      onCancel={(e) => {
        e.preventDefault(); // Let the parent decide; it closes by setting open={false}.
        onClose();
      }}
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose(); // A click on the backdrop lands on the dialog itself.
      }}
    >
      {open && (
        <div className="dialog-body">
          <header className="dialog-head">
            <h2 id={`${id}-title`} className="dialog-title">{title}</h2>
            <IconButton icon="x" label="Close" size="sm" onClick={onClose} />
          </header>
          {description && <p id={`${id}-desc`} className="dialog-desc">{description}</p>}
          {children}
          {footer && <footer className="dialog-foot">{footer}</footer>}
        </div>
      )}
    </dialog>
  );
}

export interface ConfirmOptions {
  title: string;
  body?: ReactNode;
  confirmLabel?: string;
  cancelLabel?: string;
  /** Red confirm button, for deleting things. */
  danger?: boolean;
}

type Confirm = (options: ConfirmOptions) => Promise<boolean>;

const ConfirmContext = createContext<Confirm | null>(null);

/** Provides `useConfirm()`. Mount once near the root. */
export function ConfirmProvider({ children }: { children: ReactNode }) {
  const [pending, setPending] = useState<(ConfirmOptions & { resolve: (ok: boolean) => void }) | null>(null);

  const confirm = useCallback<Confirm>((options) => new Promise((resolve) => setPending({ ...options, resolve })), []);

  function finish(ok: boolean) {
    pending?.resolve(ok);
    setPending(null);
  }

  return (
    <ConfirmContext.Provider value={confirm}>
      {children}
      <Dialog
        open={!!pending}
        onClose={() => finish(false)}
        title={pending?.title}
        size="sm"
        footer={
          <>
            <Button variant="secondary" onClick={() => finish(false)}>{pending?.cancelLabel ?? "Cancel"}</Button>
            <Button variant={pending?.danger ? "danger" : "primary"} onClick={() => finish(true)} autoFocus>
              {pending?.confirmLabel ?? "OK"}
            </Button>
          </>
        }
      >
        {pending?.body && <div className="dialog-text">{pending.body}</div>}
      </Dialog>
    </ConfirmContext.Provider>
  );
}

/**
 * An in-app replacement for window.confirm:
 * `if (await confirm({ title: "Delete this chat?", confirmLabel: "Delete", danger: true })) …`
 */
export function useConfirm(): Confirm {
  const confirm = useContext(ConfirmContext);
  if (!confirm) throw new Error("useConfirm needs a <ConfirmProvider> above it");
  return confirm;
}
