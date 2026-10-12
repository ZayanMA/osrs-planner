import { useLayoutEffect, useRef } from "react";
import { IconButton } from "../ui";

interface Props {
  value: string;
  onChange: (value: string) => void;
  onSend: () => void;
  placeholder: string;
  /** Why sending is off right now, if it is (no AI set up, a reply is running). */
  disabledReason?: string;
}

const MAX_HEIGHT = 200;

/** The message box: grows with its text, Enter sends, Shift+Enter adds a line. */
export function Composer({ value, onChange, onSend, placeholder, disabledReason }: Props) {
  const ref = useRef<HTMLTextAreaElement>(null);

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, MAX_HEIGHT)}px`;
  }, [value]);

  const canSend = !!value.trim() && !disabledReason;

  return (
    <form
      className="composer"
      onSubmit={(e) => {
        e.preventDefault();
        if (canSend) onSend();
      }}
    >
      <div className="composer-box">
        <label className="sr-only" htmlFor="composer-input">Message</label>
        <textarea
          id="composer-input"
          ref={ref}
          rows={1}
          value={value}
          placeholder={placeholder}
          onChange={(e) => onChange(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
              e.preventDefault();
              if (canSend) onSend();
            }
          }}
        />
        <IconButton type="submit" icon="arrowUp" label="Send" variant="primary" disabled={!canSend} />
      </div>
      <p className="composer-hint">{disabledReason ?? "Enter to send · Shift + Enter for a new line"}</p>
    </form>
  );
}
