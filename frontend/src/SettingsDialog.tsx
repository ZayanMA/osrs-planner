import { useEffect, useState } from "react";
import { api, type DesktopAction, type SavedSettings, type Settings } from "./api";
import { useDesktopActions } from "./desktop";
import "./settings.css";
import { Button, Dialog, Field, Icon, Select, Switch, ThemeSwitch, useToast, type IconName } from "./ui";
import { WikiSyncSection, type useWikiStatus } from "./WikiSync";

interface Props {
  wiki: ReturnType<typeof useWikiStatus>;
  onClose: () => void;
  /** Called after a save so the AI picker can refresh its "model ..." notes. */
  onSaved: () => void;
}

export default function SettingsDialog({ wiki, onClose, onSaved }: Props) {
  const [settings, setSettings] = useState<Settings | null>(null);
  const [error, setError] = useState<string | null>(null);
  const toast = useToast();
  const desktop = useDesktopActions();

  useEffect(() => {
    api.settings().then(setSettings).catch((err) => setError(err instanceof Error ? err.message : String(err)));
  }, []);

  async function change(patch: Partial<SavedSettings>, label: string) {
    setError(null);
    try {
      setSettings(await api.updateSettings(patch));
      toast({ message: `${label} saved. New messages use it.`, tone: "ok" });
      onSaved();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  return (
    <Dialog open onClose={onClose} title="Settings" className="settings-dialog">
      <section className="settings-section" aria-labelledby="settings-look">
        <h3 id="settings-look" className="settings-heading">Appearance</h3>
        <div className="settings-row">
          <span className="settings-row-label">Theme</span>
          <ThemeSwitch />
        </div>
      </section>

      <section className="settings-section" aria-labelledby="settings-account">
        <h3 id="settings-account" className="settings-heading">Account</h3>
        {!settings && !error && <p className="settings-muted">Loading…</p>}
        {settings && (
          <>
            <Switch label="Free-to-play mode" checked={settings.freeToPlay} onChange={(freeToPlay) => change({ freeToPlay }, "Free-to-play mode")} aria-describedby="settings-f2p-hint" />
            <p id="settings-f2p-hint" className="settings-muted">
              The AI only suggests quests, skills, items, money makers and training methods a free-to-play account can use, and won't put members content in plans.
            </p>
          </>
        )}
      </section>

      <section className="settings-section" aria-labelledby="settings-ai">
        <h3 id="settings-ai" className="settings-heading">AI models</h3>
        {!settings && !error && <p className="settings-muted">Loading…</p>}
        {settings && (
          <>
            <Field label="With your Claude subscription (Claude Code)" hint="Smaller models use less of your plan's usage limits.">
              <ModelSelect value={settings.claudeCodeModel} options={settings.options.claudeCode} onChange={(id) => change({ claudeCodeModel: id }, "Claude Code model")} />
            </Field>
            <Field label="With an Anthropic API key" hint="Billed per token to your API account.">
              <ModelSelect value={settings.anthropicModel} options={settings.options.anthropic} onChange={(id) => change({ anthropicModel: id }, "API model")} />
            </Field>
          </>
        )}
        {error && (
          <p className="settings-error" role="alert"><Icon name="alert" size={14} />Couldn't load or save the settings: {error}</p>
        )}
      </section>

      <WikiSyncSection {...wiki} />

      {desktop && <DesktopSection actions={desktop} />}
    </Dialog>
  );
}

const DESKTOP_BUTTONS: { action: DesktopAction; label: string; icon: IconName }[] = [
  { action: "app-settings", label: "App settings…", icon: "settings" },
  { action: "open-data-folder", label: "Open data folder", icon: "folder" },
  { action: "open-settings-file", label: "Open settings file", icon: "pencil" },
  { action: "open-log", label: "Open server log", icon: "book" },
  { action: "open-in-browser", label: "Open in browser", icon: "external" },
];

/** The desktop app's own settings and folders (#100), which used to be in its menu bar. */
function DesktopSection({ actions }: { actions: DesktopAction[] }) {
  return (
    <section className="settings-section" aria-labelledby="settings-desktop">
      <h3 id="settings-desktop" className="settings-heading">Desktop app</h3>
      <p className="settings-muted">
        App settings has the AI provider, API key, Ollama, port and RuneLite folder. Saving there restarts the planner.
      </p>
      <div className="settings-actions">
        {DESKTOP_BUTTONS.filter((b) => actions.includes(b.action)).map((b) => (
          <Button key={b.action} size="sm" icon={b.icon} onClick={() => void api.desktopAction(b.action)}>
            {b.label}
          </Button>
        ))}
      </div>
    </section>
  );
}

function ModelSelect({ value, options, onChange, ...rest }: { value: string; options: Settings["options"]["claudeCode"]; onChange: (id: string) => void; id?: string; "aria-describedby"?: string; invalid?: boolean }) {
  // A model set through .env may not be one of the listed options; keep it selectable.
  const list = options.some((o) => o.id === value) ? options : [{ id: value, label: `${value} (from .env)` }, ...options];
  return (
    <Select value={value} onChange={(e) => onChange(e.target.value)} {...rest}>
      {list.map((o) => (
        <option key={o.id} value={o.id}>{o.label}</option>
      ))}
    </Select>
  );
}
