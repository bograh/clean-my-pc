import { useEffect, useState } from "react";
import { listCleaners, saveSettings, type CleanerInfo, type Settings } from "../api";
import { validateSettingsForm } from "../settingsForm";
import { CATEGORY_LABELS, CATEGORY_ORDER } from "../selection";

interface Props {
  settings: Settings;
  defaultScanRoots: string[];
  onSaved: (s: Settings, leave: boolean) => void;
  onBack: () => void;
}

export default function SettingsScreen({ settings, defaultScanRoots, onSaved, onBack }: Props) {
  const [draft, setDraft] = useState<Settings>(settings);
  const [roots, setRoots] = useState(settings.scanRoots.join("\n"));
  const [excluded, setExcluded] = useState(settings.excludedPaths.join("\n"));
  const [cleaners, setCleaners] = useState<CleanerInfo[]>([]);
  const [staleDays, setStaleDays] = useState(String(settings.staleDays));
  const [tempHours, setTempHours] = useState(String(settings.tempMinAgeHours));
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [warnings, setWarnings] = useState<string[]>([]);

  useEffect(() => {
    listCleaners()
      .then(setCleaners)
      .catch((e) => setError(`Could not load the cleaner list: ${e}`));
  }, []);

  function setEnabled(id: string, enabled: boolean) {
    setDraft((d) => ({
      ...d,
      disabledCleaners: enabled ? d.disabledCleaners.filter((x) => x !== id) : [...d.disabledCleaners, id],
    }));
  }

  async function save() {
    const result = validateSettingsForm({ roots, excluded, staleDays, tempMinAgeHours: tempHours });
    if (!result.ok) {
      setError(result.error);
      return;
    }
    const next: Settings = { ...draft, ...result.value };
    setError(null);
    setSaving(true);
    try {
      const warns = await saveSettings(next);
      if (warns.length === 0) {
        onSaved(next, true);
      } else {
        onSaved(next, false);
        setWarnings(warns);
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="screen settings">
      <div className="review-head">
        <h2>Settings</h2>
        <button className="ghost" onClick={onBack}>
          Back
        </button>
      </div>
      {error && <div className="banner error">{error}</div>}
      {warnings.length > 0 && (
        <div className="banner" role="status">
          <span>Saved, but check these:</span>
          <ul>
            {warnings.map((w) => (
              <li key={w}>{w}</li>
            ))}
          </ul>
        </div>
      )}

      <label htmlFor="roots">Project folders to scan for old build artifacts (one per line)</label>
      <textarea id="roots" rows={3} placeholder={defaultScanRoots.join("\n")} value={roots} onChange={(e) => setRoots(e.target.value)} />
      <p className="muted">
        Leave empty to use the defaults{defaultScanRoots.length > 0 ? `: ${defaultScanRoots.join(", ")}` : " (none were found)"}.
      </p>

      <label htmlFor="stale">A project counts as inactive after this many days without changes</label>
      <input id="stale" type="number" min={1} max={3650} value={staleDays} onChange={(e) => setStaleDays(e.target.value)} />

      <label htmlFor="temp">Only delete temporary files older than this many hours</label>
      <input id="temp" type="number" min={1} max={3650} value={tempHours} onChange={(e) => setTempHours(e.target.value)} />

      <label htmlFor="excluded">Never touch these folders (one per line)</label>
      <textarea id="excluded" rows={3} value={excluded} onChange={(e) => setExcluded(e.target.value)} />

      <label className="check">
        <input type="checkbox" checked={draft.dryRun} onChange={(e) => setDraft({ ...draft, dryRun: e.target.checked })} />
        Dry run — show what would be removed without deleting anything
      </label>
      <label className="check">
        <input type="checkbox" checked={draft.showAdvanced} onChange={(e) => setDraft({ ...draft, showAdvanced: e.target.checked })} />
        Show dangerous items (for example Docker volumes)
      </label>

      <label>Cleaners</label>
      {CATEGORY_ORDER.map((cat) => {
        const inCat = cleaners.filter((c) => c.category === cat);
        if (inCat.length === 0) return null;
        return (
          <div key={cat}>
            <p className="muted">{CATEGORY_LABELS[cat]}</p>
            <div className="cleaner-toggles">
              {inCat.map((c) => (
                <label key={c.id} className="check">
                  <input type="checkbox" checked={!draft.disabledCleaners.includes(c.id)} onChange={(e) => setEnabled(c.id, e.target.checked)} />
                  {c.name}
                </label>
              ))}
            </div>
          </div>
        );
      })}

      <div className="actions">
        <button className="primary" onClick={save} disabled={saving}>
          Save
        </button>
        <button className="ghost" onClick={onBack}>
          Cancel
        </button>
      </div>
    </div>
  );
}
