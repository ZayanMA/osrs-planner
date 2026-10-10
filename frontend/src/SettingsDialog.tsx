import { useEffect, useState } from "react";
import { api, type ModelSettings, type Settings } from "./api";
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
  const [saved, setSaved] = useState(false);

  useEffect(() => {
    api.settings().then(setSettings).catch((err) => setError(err instanceof Error ? err.message : String(err)));
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  async function change(patch: Partial<ModelSettings>) {
    setError(null);
    setSaved(false);
    try {
      setSettings(await api.updateSettings(patch));
      setSaved(true);
      onSaved();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  return (
    <div className="modal-scrim" onClick={onClose}>
      <div className="modal" role="dialog" aria-modal="true" aria-labelledby="settings-title" onClick={(e) => e.stopPropagation()}>
        <header>
          <h2 id="settings-title">Settings</h2>
          <button className="icon-button" aria-label="Close settings" onClick={onClose}>✕</button>
        </header>
        {!settings && !error && <p className="muted">Loading…</p>}
        {settings && (
          <>
            <label className="field">
              <span>Model for Claude Code (your subscription)</span>
              <ModelSelect value={settings.claudeCodeModel} options={settings.options.claudeCode} onChange={(id) => change({ claudeCodeModel: id })} />
              <small>Smaller models use less of your plan's usage limits.</small>
            </label>
            <label className="field">
              <span>Model for the Anthropic API key</span>
              <ModelSelect value={settings.anthropicModel} options={settings.options.anthropic} onChange={(id) => change({ anthropicModel: id })} />
              <small>Billed per token to your API account.</small>
            </label>
          </>
        )}
        {error && <p className="error">{error}</p>}
        {saved && <p className="saved">Saved. New messages use this model.</p>}
        <WikiSyncSection {...wiki} />
      </div>
    </div>
  );
}

function ModelSelect({ value, options, onChange }: { value: string; options: Settings["options"]["claudeCode"]; onChange: (id: string) => void }) {
  // A model set through .env may not be one of the listed options; keep it selectable.
  const list = options.some((o) => o.id === value) ? options : [{ id: value, label: `${value} (from .env)` }, ...options];
  return (
    <select value={value} onChange={(e) => onChange(e.target.value)}>
      {list.map((o) => (
        <option key={o.id} value={o.id}>{o.label}</option>
      ))}
    </select>
  );
}
