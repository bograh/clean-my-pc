import { useEffect, useMemo, useState } from "react";
import * as api from "./api";
import type { CleanEvent, CleanSummary, CleanerScan, Drive, Settings } from "./api";
import { confirmationNotes, defaultSelection, selectedIds, selectedTotal } from "./selection";
import Cleaning from "./screens/Cleaning";
import ConfirmDialog from "./screens/ConfirmDialog";
import Dashboard from "./screens/Dashboard";
import Review from "./screens/Review";
import SettingsScreen from "./screens/Settings";
import Scanning from "./screens/Scanning";
import Summary from "./screens/Summary";

type Screen = "dashboard" | "scanning" | "review" | "cleaning" | "summary" | "settings";

export default function App() {
  const [screen, setScreen] = useState<Screen>("dashboard");
  const [settings, setSettings] = useState<Settings | null>(null);
  const [defaultRoots, setDefaultRoots] = useState<string[]>([]);
  const [drives, setDrives] = useState<Drive[]>([]);
  const [last, setLast] = useState<CleanSummary | null>(null);
  const [scans, setScans] = useState<CleanerScan[]>([]);
  const [progress, setProgress] = useState<Record<string, CleanerScan | null>>({});
  const [selection, setSelection] = useState<Set<string>>(new Set());
  const [confirming, setConfirming] = useState(false);
  const [cleanEvents, setCleanEvents] = useState<CleanEvent[]>([]);
  const [summary, setSummary] = useState<CleanSummary | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [warning, setWarning] = useState<string | null>(null);

  const showAdvanced = settings?.showAdvanced ?? false;
  const dryRun = settings?.dryRun ?? false;
  const names = useMemo(() => Object.fromEntries(scans.map((s) => [s.info.id, s.info.name])), [scans]);

  function refreshHome() {
    api.diskInfo().then(setDrives).catch(() => setDrives([]));
    api.lastSummary().then(setLast).catch(() => setLast(null));
  }

  useEffect(() => {
    api
      .getSettings()
      .then((r) => {
        setSettings(r.settings);
        setDefaultRoots(r.defaultScanRoots);
        setWarning(r.warning);
      })
      .catch((e) => setError(String(e)));
    refreshHome();
    const unlisteners = [
      api.onScanEvent((e) =>
        setProgress((p) => (e.type === "started" ? { ...p, [e.cleanerId]: null } : { ...p, [e.scan.info.id]: e.scan })),
      ),
      api.onCleanEvent((e) => setCleanEvents((list) => [...list, e])),
    ];
    return () => unlisteners.forEach((u) => u.then((off) => off()));
  }, []);

  async function startScan() {
    setError(null);
    setProgress({});
    setScreen("scanning");
    try {
      const result = await api.scan();
      setScans(result);
      setSelection(defaultSelection(result));
      setScreen("review");
    } catch (e) {
      setError(String(e));
      setScreen("dashboard");
    }
  }

  async function startClean() {
    setConfirming(false);
    setError(null);
    setCleanEvents([]);
    setScreen("cleaning");
    try {
      const result = await api.clean(selectedIds(scans, selection, showAdvanced));
      setSummary(result);
      setScreen("summary");
    } catch (e) {
      setError(String(e));
      setScreen("review");
    }
  }

  function finish() {
    setScans([]);
    setSelection(new Set());
    setSummary(null);
    refreshHome();
    setError(null);
    setScreen("dashboard");
  }

  return (
    <main className="app">
      {warning && (
        <div className="banner" role="alert">
          <span>{warning}</span>
          <button className="ghost" onClick={() => setWarning(null)} aria-label="Dismiss warning">
            Dismiss
          </button>
        </div>
      )}
      {screen === "dashboard" && <Dashboard drives={drives} last={last} error={error} onScan={startScan} onSettings={() => setScreen("settings")} />}
      {screen === "scanning" && <Scanning progress={progress} onCancel={() => api.cancelScan()} />}
      {screen === "review" && (
        <>
          {error && <div className="banner error">{error}</div>}
          <Review
            scans={scans}
            selection={selection}
            showAdvanced={showAdvanced}
            dryRun={dryRun}
            onSelection={setSelection}
            onClean={() => setConfirming(true)}
            onBack={() => {
              setError(null);
              setScreen("dashboard");
            }}
          />
        </>
      )}
      {screen === "cleaning" && <Cleaning events={cleanEvents} names={names} />}
      {screen === "summary" && summary && <Summary summary={summary} names={names} onDone={finish} />}
      {screen === "settings" && settings && (
        <SettingsScreen
          settings={settings}
          defaultScanRoots={defaultRoots}
          onSaved={(s, leave) => {
            setSettings(s);
            setWarning(null);
            if (leave) setScreen("dashboard");
          }}
          onBack={() => setScreen("dashboard")}
        />
      )}
      {confirming && (
        <ConfirmDialog
          notes={confirmationNotes(scans, selection, showAdvanced)}
          total={selectedTotal(scans, selection, showAdvanced)}
          count={selectedIds(scans, selection, showAdvanced).length}
          dryRun={dryRun}
          onCancel={() => setConfirming(false)}
          onConfirm={startClean}
        />
      )}
    </main>
  );
}
