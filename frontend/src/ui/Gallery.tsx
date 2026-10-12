import { useState } from "react";
import {
  Badge, Button, Card, Collapsible, Field, IconButton, Input, Menu, ProgressBar, ProgressRing, SegmentedControl, Select,
  Switch, Tabs, Tag, Textarea, ThemeSwitch, formatGp, formatXp, skillColor, useConfirm, useToast,
} from ".";

/** Every shared component on one page, at #/ui. A reference while building screens, not linked from the app. */
export default function Gallery() {
  const toast = useToast();
  const confirm = useConfirm();
  const [tab, setTab] = useState<"overview" | "explore" | "quests">("overview");
  const [group, setGroup] = useState<"kind" | "order">("kind");
  const [name, setName] = useState("LizardR3al");
  const [hideDone, setHideDone] = useState(false);

  return (
    <main className="gallery">
      <header className="gallery-head">
        <h1>Components</h1>
        <ThemeSwitch />
      </header>

      <section>
        <h2>Buttons</h2>
        <div className="gallery-row">
          <Button variant="primary" icon="listChecks">Save as plan</Button>
          <Button>Refresh</Button>
          <Button variant="ghost">Cancel</Button>
          <Button variant="danger" icon="trash">Delete plan</Button>
          <Button variant="primary" loading>Sending</Button>
          <Button size="sm" iconEnd="chevronDown">Small</Button>
          <IconButton icon="settings" label="Settings" />
          <IconButton icon="refresh" label="Refresh" variant="secondary" />
          <Menu
            label="More actions"
            items={[
              { label: "Rename", icon: "pencil", onSelect: () => toast({ message: "Rename picked" }) },
              { label: "Refresh from account", icon: "refresh", onSelect: () => toast({ message: "Refreshed", tone: "ok" }) },
              { label: "Delete", icon: "trash", danger: true, onSelect: () => toast({ message: "Delete picked", tone: "danger" }) },
            ]}
          />
        </div>
      </section>

      <section>
        <h2>Inputs</h2>
        <div className="gallery-grid">
          <Field label="RuneScape name" hint="Hiscores and WikiSync are checked.">
            <Input value={name} onChange={(e) => setName(e.target.value)} />
          </Field>
          <Field label="Name with an error" error="Not on the Hiscores or WikiSync.">
            <Input defaultValue="zz9zz9zz9zz9" />
          </Field>
          <Field label="Model">
            <Select defaultValue="sonnet">
              <option value="sonnet">Sonnet 5.5 (balanced)</option>
              <option value="haiku">Haiku 5 (fast)</option>
            </Select>
          </Field>
          <Field label="Notes">
            <Textarea rows={2} placeholder="Ask about LizardR3al…" />
          </Field>
        </div>
      </section>

      <section>
        <h2>Tabs</h2>
        <div className="gallery-row">
          <Tabs label="Wiki map view" value={tab} onChange={setTab} items={[{ id: "overview", label: "Overview" }, { id: "explore", label: "Explore" }, { id: "quests", label: "Quest tree" }]} />
          <Tabs label="Account" variant="underline" value={tab} onChange={setTab} items={[{ id: "overview", label: "Skills" }, { id: "explore", label: "Quests" }, { id: "quests", label: "Diaries" }]} />
          <SegmentedControl label="Group steps" size="sm" value={group} onChange={setGroup} items={[{ id: "kind", label: "By kind" }, { id: "order", label: "In order" }]} />
          <Switch label="Hide done steps" checked={hideDone} onChange={setHideDone} />
        </div>
      </section>

      <section>
        <h2>Tags, progress</h2>
        <div className="gallery-row">
          <Tag tone="ok" icon="check">Done on your account</Tag>
          <Tag tone="warn">In progress</Tag>
          <Tag tone="accent">Ready to start</Tag>
          <Tag tone="danger" icon="lock">Blocked by Agility 60</Tag>
          <Tag>Can't check</Tag>
          <Tag variant="outline">Members</Tag>
          <Badge aria-label="2 new">2</Badge>
        </div>
        <div className="gallery-grid">
          <div>
            <div className="gallery-split"><strong>Agility</strong><span className="num">52 → 60</span></div>
            <ProgressBar label="Agility progress" value={62} max={100} tone="skill" color={skillColor("Agility")} valueText="52 of 60" />
            <small className="muted">{formatXp(94213)} to go · Dragon hunter crossbow {formatGp(95_200_000)}</small>
          </div>
          <div className="gallery-row">
            <ProgressRing label="Plan progress" value={7} max={24} size={64} thickness={6} valueText="7 of 24 steps">
              <span className="num">7/24</span>
            </ProgressRing>
            <ProgressRing label="Syncing the wiki" value={0} indeterminate size={20} thickness={2.5} />
          </div>
        </div>
      </section>

      <section>
        <h2>Cards and groups</h2>
        <div className="gallery-grid">
          <Card>
            <strong>Pyre fox hunting</strong>
            <div className="gallery-split"><span className="muted">Profit</span><span className="num">{formatGp(1_210_000)}/hr</span></div>
          </Card>
          <Card tone="accent">
            <strong>Up next</strong>
            <p className="muted">Reach 60 Agility · Canifis rooftops</p>
          </Card>
        </div>
        <Collapsible title="Skills" meta="1 / 9" aside={<ProgressBar label="Skills done" value={1} max={9} tone="ok" size="xs" />}>
          <p className="gallery-pad">Group body. Steps go here.</p>
        </Collapsible>
        <Collapsible title="Gear and supplies" meta="2 / 4" defaultOpen={false}>
          <p className="gallery-pad">Hidden until opened.</p>
        </Collapsible>
      </section>

      <section>
        <h2>Dialog and toast</h2>
        <div className="gallery-row">
          <Button
            variant="danger"
            onClick={async () => {
              const ok = await confirm({ title: "Delete this plan?", body: "“Get ready for Vorkath” and its 24 steps will be deleted.", confirmLabel: "Delete plan", danger: true });
              toast({ message: ok ? "Plan deleted" : "Kept it", tone: ok ? "ok" : "neutral" });
            }}
          >
            Open confirm
          </Button>
          <Button onClick={() => toast({ message: "2 Vorkath steps ticked themselves", tone: "ok", action: { label: "View", onClick: () => undefined } })}>Success toast</Button>
          <Button onClick={() => toast({ message: "Wiki sync stopped at 42%. The wiki didn't answer.", tone: "danger", action: { label: "Resume", onClick: () => undefined } })}>Error toast</Button>
        </div>
      </section>
    </main>
  );
}
