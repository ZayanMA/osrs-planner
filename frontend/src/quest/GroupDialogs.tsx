import { useEffect, useRef, useState, type FormEvent } from "react";
import type { PlanCheck, QuestGroup } from "../api";
import { Button, Dialog, Field, IconButton, Input, Select, SKILLS } from "../ui";
import { checkLabel, groupLabel, orderedGroups } from "./model";

const NEW = "__new";

/** Focus for a control in a dialog once it has opened: the dialog focuses its first button as it opens, after the control's own effects. */
function useFocusWhenOpen<T extends HTMLElement>(open: boolean) {
  const ref = useRef<T>(null);
  useEffect(() => {
    if (!open) return;
    const frame = requestAnimationFrame(() => ref.current?.focus());
    return () => cancelAnimationFrame(frame);
  }, [open]);
  return ref;
}

/** Puts a quest in an existing group, or in a new one (optionally inside a top-level group). */
export function AddToGroupDialog({ quest, groups, current, onClose, onPick, onCreate }: {
  quest: string | null;
  groups: QuestGroup[];
  /** The group the quest is in now. */
  current?: string;
  onClose: () => void;
  onPick: (group: string) => void;
  onCreate: (name: string, parent?: string) => void;
}) {
  const choices = orderedGroups(groups).filter((g) => g.id !== current);
  const [pick, setPick] = useState(NEW);
  const [name, setName] = useState("");
  const [parent, setParent] = useState("");
  const first = useFocusWhenOpen<HTMLSelectElement & HTMLInputElement>(!!quest);
  useEffect(() => {
    if (!quest) return;
    setPick(choices[0]?.id ?? NEW);
    setName("");
    setParent("");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [quest]);

  function submit(e: FormEvent) {
    e.preventDefault();
    if (pick !== NEW) onPick(pick);
    else if (name.trim()) onCreate(name.trim(), parent || undefined);
  }

  return (
    <Dialog
      open={!!quest}
      onClose={onClose}
      size="sm"
      title="Add to a group"
      description={`Groups keep quests that go together, like the ones a goal needs, and can wait until you've got a level.`}
    >
      <form className="quest-dialog-form" onSubmit={submit}>
        {choices.length > 0 && (
          <Field label="Group">
            <Select ref={first} value={pick} onChange={(e) => setPick(e.target.value)}>
              {choices.map((g) => <option key={g.id} value={g.id}>{groupLabel(groups, g.id)}</option>)}
              <option value={NEW}>New group…</option>
            </Select>
          </Field>
        )}
        {pick === NEW && (
          <>
            <Field label="New group's name">
              <Input ref={choices.length ? undefined : first} value={name} maxLength={80} placeholder="e.g. Before Vorkath" onChange={(e) => setName(e.target.value)} />
            </Field>
            {groups.some((g) => !g.parent) && (
              <Field label="Inside" hint="Make it a sub-group of another group, e.g. for quests that come after a level.">
                <Select value={parent} onChange={(e) => setParent(e.target.value)}>
                  <option value="">No other group</option>
                  {groups.filter((g) => !g.parent).map((g) => <option key={g.id} value={g.id}>{g.name}</option>)}
                </Select>
              </Field>
            )}
          </>
        )}
        <footer className="dialog-foot">
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" variant="primary" disabled={pick === NEW && !name.trim()}>{pick === NEW ? "Make group" : "Add"}</Button>
        </footer>
      </form>
    </Dialog>
  );
}

type Kind = "skill" | "quest" | "combat" | "quest_points";

/** Edits what a group waits for: levels, quests, combat level or quest points, all of which must be met. */
export function ConditionsDialog({ group, questNames, onClose, onSave }: {
  group: QuestGroup | null;
  /** Quest names to suggest. */
  questNames: string[];
  onClose: () => void;
  onSave: (conditions: PlanCheck[]) => void;
}) {
  const [list, setList] = useState<PlanCheck[]>([]);
  const [kind, setKind] = useState<Kind>("skill");
  const [skill, setSkill] = useState<string>("Attack");
  const [number, setNumber] = useState("");
  const [quest, setQuest] = useState("");
  useEffect(() => {
    if (!group) return;
    setList(group.conditions ?? []);
    setNumber("");
    setQuest("");
  }, [group]);

  const n = Number(number);
  const draft: PlanCheck | null =
    kind === "quest" ? (quest.trim() ? { type: "quest", quest: quest.trim() } : null)
    : !Number.isInteger(n) || n < 1 ? null
    : kind === "skill" ? (n <= 99 ? { type: "skill", skill, level: n } : null)
    : kind === "combat" ? (n >= 3 && n <= 126 ? { type: "combat", level: n } : null)
    : { type: "quest_points", points: n };

  function add(e: FormEvent) {
    e.preventDefault();
    if (!draft) return;
    setList((l) => [...l, draft]);
    setNumber("");
    setQuest("");
  }

  return (
    <Dialog
      open={!!group}
      onClose={onClose}
      size="sm"
      title={`When does ${group?.name ?? "this group"} open?`}
      description="The group waits until your account has all of these, checked like plan steps are."
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" onClick={() => onSave(draft ? [...list, draft] : list)}>Save</Button>
        </>
      }
    >
      {list.length > 0 ? (
        <ul className="quest-conditions">
          {list.map((c, i) => (
            <li key={i}>
              <span>After {checkLabel(c)}</span>
              <IconButton icon="x" size="sm" label={`Remove ${checkLabel(c)}`} onClick={() => setList((l) => l.filter((_, j) => j !== i))} />
            </li>
          ))}
        </ul>
      ) : (
        <p className="dialog-text">It's open now: nothing to wait for.</p>
      )}
      <form className="quest-condition-add" onSubmit={add}>
        <Field label="Wait for">
          <Select value={kind} onChange={(e) => setKind(e.target.value as Kind)}>
            <option value="skill">A skill level</option>
            <option value="quest">A quest</option>
            <option value="combat">A combat level</option>
            <option value="quest_points">Quest points</option>
          </Select>
        </Field>
        {kind === "skill" && (
          <Field label="Skill">
            <Select value={skill} onChange={(e) => setSkill(e.target.value)}>
              {[...SKILLS].sort().map((s) => <option key={s} value={s}>{s}</option>)}
            </Select>
          </Field>
        )}
        {kind === "quest" ? (
          <Field label="Quest">
            <Input list="quest-condition-list" value={quest} onChange={(e) => setQuest(e.target.value)} placeholder="e.g. Waterfall Quest" />
          </Field>
        ) : (
          <Field label={kind === "quest_points" ? "Points" : "Level"}>
            <Input type="number" inputMode="numeric" min={1} max={kind === "quest_points" ? 500 : kind === "combat" ? 126 : 99} value={number} onChange={(e) => setNumber(e.target.value)} />
          </Field>
        )}
        <datalist id="quest-condition-list">{questNames.map((q) => <option key={q} value={q} />)}</datalist>
        <Button type="submit" size="sm" icon="plus" disabled={!draft}>Add</Button>
      </form>
    </Dialog>
  );
}
