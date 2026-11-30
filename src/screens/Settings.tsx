import { useEffect, useState } from "react";
import { listCleaners, saveSettings, type CleanerInfo, type Settings } from "../api";
import { validateSettingsForm } from "../settingsForm";
import { CATEGORY_LABELS, CATEGORY_ORDER } from "../selection";
import { Icon } from "../icons";
import { CATEGORY_ICON, Callout, PageHead } from "../ui";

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
    <div className="stack">
      <div className="pane">
        <div className="solo settings">
          <PageHead
            title="Settings"
            sub="Choose where to look and what is safe to touch."
            actions={
              <button className="btn ghost" onClick={onBack}>
                <Icon name="arrowLeft" size={15} />
                Back
              </button>
            }
          />
          {error && (
            <Callout tone="error" icon="alert">
              {error}
            </Callout>
          )}
          {warnings.length > 0 && (
            <Callout>
              <span>Saved, but check these:</span>
              <ul>
                {warnings.map((w) => (
                  <li key={w}>{w}</li>
                ))}
              </ul>
            </Callout>
          )}

          <section className="card form-card">
            <header>
              <h2>Scanning</h2>
              <p className="muted">Where to look for old build folders, and how old things must be.</p>
            </header>
            <div className="field">
              <label htmlFor="roots">Project folders to scan for old build artifacts</label>
              <textarea
                id="roots"
                rows={3}
                placeholder={defaultScanRoots.join("\n")}
                value={roots}
                onChange={(e) => setRoots(e.target.value)}
              />
              <p className="hint-text">
                One per line. Leave empty to use the defaults
                {defaultScanRoots.length > 0 ? `: ${defaultScanRoots.join(", ")}` : " (none were found)"}.
              </p>
            </div>
            <div className="field-row">
              <div className="field">
                <label htmlFor="stale">Inactive after (days)</label>
                <input id="stale" type="number" min={1} max={3650} value={staleDays} onChange={(e) => setStaleDays(e.target.value)} />
                <p className="hint-text">A project with no changes for this long counts as inactive.</p>
              </div>
              <div className="field">
                <label htmlFor="temp">Temp file minimum age (hours)</label>
                <input id="temp" type="number" min={1} max={3650} value={tempHours} onChange={(e) => setTempHours(e.target.value)} />
                <p className="hint-text">Newer temporary files are left alone.</p>
              </div>
            </div>
          </section>

          <section className="card form-card">
            <header>
              <h2>Safety</h2>
              <p className="muted">Guard rails for what a clean is allowed to do.</p>
            </header>
            <div className="field">
              <label htmlFor="excluded">Never touch these folders</label>
              <textarea id="excluded" rows={3} value={excluded} onChange={(e) => setExcluded(e.target.value)} />
              <p className="hint-text">One per line.</p>
            </div>
            <label className="switch-row">
              <span>
                <strong>Dry run</strong>
                <span className="muted">Show what would be removed without deleting anything.</span>
              </span>
              <input
                type="checkbox"
                className="switch"
                checked={draft.dryRun}
                onChange={(e) => setDraft({ ...draft, dryRun: e.target.checked })}
              />
            </label>
            <label className="switch-row">
              <span>
                <strong>Show dangerous items</strong>
                <span className="muted">For example Docker volumes, which may hold data you need.</span>
              </span>
              <input
                type="checkbox"
                className="switch"
                checked={draft.showAdvanced}
                onChange={(e) => setDraft({ ...draft, showAdvanced: e.target.checked })}
              />
            </label>
          </section>

          <section className="card form-card">
            <header>
              <h2>Cleaners</h2>
              <p className="muted">Turn off anything you never want scanned.</p>
            </header>
            {CATEGORY_ORDER.map((cat) => {
              const inCat = cleaners.filter((c) => c.category === cat);
              if (inCat.length === 0) return null;
              return (
                <div key={cat} className="toggle-group">
                  <h3 className="eyebrow">
                    <Icon name={CATEGORY_ICON[cat]} size={13} />
                    {CATEGORY_LABELS[cat]}
                  </h3>
                  <div className="cleaner-toggles">
                    {inCat.map((c) => (
                      <label key={c.id} className="check">
                        <input
                          type="checkbox"
                          checked={!draft.disabledCleaners.includes(c.id)}
                          onChange={(e) => setEnabled(c.id, e.target.checked)}
                        />
                        {c.name}
                      </label>
                    ))}
                  </div>
                </div>
              );
            })}
          </section>
        </div>
      </div>
      <div className="savebar">
        <div className="solo savebar-inner">
          <button className="btn ghost" onClick={onBack}>
            Cancel
          </button>
          <button className="btn primary" onClick={save} disabled={saving}>
            {saving ? "Saving…" : "Save changes"}
          </button>
        </div>
      </div>
    </div>
  );
}
