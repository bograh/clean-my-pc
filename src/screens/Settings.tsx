import { useEffect, useState } from "react";
import { listCleaners, saveSettings, type CleanerInfo, type Settings } from "../api";
import { CATEGORY_LABELS, CATEGORY_ORDER } from "../selection";

const toLines = (text: string) =>
  text
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean);

interface Props {
  settings: Settings;
  onSaved: (s: Settings) => void;
  onBack: () => void;
}

export default function SettingsScreen({ settings, onSaved, onBack }: Props) {
  const [draft, setDraft] = useState<Settings>(settings);
  const [roots, setRoots] = useState(settings.scanRoots.join("\n"));
  const [excluded, setExcluded] = useState(settings.excludedPaths.join("\n"));
  const [cleaners, setCleaners] = useState<CleanerInfo[]>([]);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    listCleaners().then(setCleaners).catch(() => setCleaners([]));
  }, []);

  function setEnabled(id: string, enabled: boolean) {
    setDraft((d) => ({
      ...d,
      disabledCleaners: enabled ? d.disabledCleaners.filter((x) => x !== id) : [...d.disabledCleaners, id],
    }));
  }

  async function save() {
    const next: Settings = {
      ...draft,
      scanRoots: toLines(roots),
      excludedPaths: toLines(excluded),
      staleDays: Math.max(1, Math.round(draft.staleDays || 30)),
      tempMinAgeHours: Math.max(1, Math.round(draft.tempMinAgeHours || 24)),
    };
    try {
      await saveSettings(next);
      onSaved(next);
    } catch (e) {
      setError(String(e));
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

      <label htmlFor="roots">Project folders to scan for old build artifacts (one per line)</label>
      <textarea id="roots" rows={3} value={roots} onChange={(e) => setRoots(e.target.value)} />
      <p className="muted">Leave empty to use the defaults (%USERPROFILE%\Code and your WSL home).</p>

      <label htmlFor="stale">A project counts as inactive after this many days without changes</label>
      <input id="stale" type="number" min={1} value={draft.staleDays} onChange={(e) => setDraft({ ...draft, staleDays: Number(e.target.value) })} />

      <label htmlFor="temp">Only delete temporary files older than this many hours</label>
      <input id="temp" type="number" min={1} value={draft.tempMinAgeHours} onChange={(e) => setDraft({ ...draft, tempMinAgeHours: Number(e.target.value) })} />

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
        <button className="primary" onClick={save}>
          Save
        </button>
        <button className="ghost" onClick={onBack}>
          Cancel
        </button>
      </div>
    </div>
  );
}
