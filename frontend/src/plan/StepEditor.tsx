import { useId, useState, type FormEvent } from "react";
import { Button, Field, Input, Textarea } from "../ui";

export interface StepDraft {
  text: string;
  method: string;
  group: string;
  notes: string;
}

interface StepEditorProps {
  heading: string;
  initial: StepDraft;
  /** Skill steps get a training method field. */
  showMethod: boolean;
  /** Steps without a check can be filed under a heading. */
  showGroup: boolean;
  groupOptions: string[];
  saveLabel: string;
  onSave: (draft: StepDraft) => Promise<void> | void;
  onCancel: () => void;
}

/** Inline form for adding a step or changing one's text, method, group and notes. Esc cancels. */
export function StepEditor({ heading, initial, showMethod, showGroup, groupOptions, saveLabel, onSave, onCancel }: StepEditorProps) {
  const [draft, setDraft] = useState(initial);
  const [saving, setSaving] = useState(false);
  const id = useId();
  const set = (key: keyof StepDraft) => (e: { target: { value: string } }) => setDraft((d) => ({ ...d, [key]: e.target.value }));

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!draft.text.trim()) return;
    setSaving(true);
    try {
      await onSave({ text: draft.text.trim(), method: draft.method.trim(), group: draft.group.trim(), notes: draft.notes.trim() });
    } finally {
      setSaving(false);
    }
  }

  return (
    <form
      className="step-editor"
      aria-labelledby={`${id}-heading`}
      onSubmit={submit}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          onCancel();
        }
      }}
    >
      <h4 id={`${id}-heading`} className="step-editor-heading">{heading}</h4>
      <Field label="Step">
        <Input autoFocus required maxLength={200} value={draft.text} onChange={set("text")} placeholder="e.g. Buy a dragon hunter crossbow" />
      </Field>
      <div className="step-editor-row">
        {showMethod && (
          <Field label="Training method" hint="Shown next to the level bar">
            <Input maxLength={120} value={draft.method} onChange={set("method")} placeholder="e.g. Canifis rooftops" />
          </Field>
        )}
        {showGroup && (
          <Field label="Group" hint="Steps with the same group are listed together">
            <Input maxLength={40} value={draft.group} onChange={set("group")} list={`${id}-groups`} placeholder="Other steps" />
          </Field>
        )}
        <datalist id={`${id}-groups`}>
          {groupOptions.map((g) => <option key={g} value={g} />)}
        </datalist>
      </div>
      <Field label="Notes">
        <Textarea rows={3} maxLength={2000} value={draft.notes} onChange={set("notes")} placeholder="How to do it, catches, costs" />
      </Field>
      <div className="step-editor-actions">
        <Button variant="secondary" onClick={onCancel}>Cancel</Button>
        <Button type="submit" variant="primary" loading={saving} disabled={!draft.text.trim()}>{saveLabel}</Button>
      </div>
    </form>
  );
}
