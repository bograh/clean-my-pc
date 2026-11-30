import { useEffect, useMemo, useState } from "react";
import * as api from "./api";
import type { CleanEvent, CleanSummary, CleanerScan, Drive, Settings } from "./api";
import { confirmationNotes, defaultSelection, selectedIds, selectedTotal } from "./selection";
import { Icon } from "./icons";
import Sidebar, { type NavTarget } from "./Sidebar";
import Cleaning from "./screens/Cleaning";
import ConfirmDialog from "./screens/ConfirmDialog";
import Dashboard from "./screens/Dashboard";
import Review from "./screens/Review";
import SettingsScreen from "./screens/Settings";
import Scanning from "./screens/Scanning";
import Summary from "./screens/Summary";

type Screen = "dashboard" | "scanning" | "review" | "cleaning" | "summary" | "settings";

const TITLES: Record<Screen, string> = {
  dashboard: "Overview",
  scanning: "Scanning",
  review: "Review",
  cleaning: "Cleaning",
  summary: "Summary",
  settings: "Settings",
};

export default function App() {
  const [screen, setScreen] = useState<Screen>("dashboard");
  const [settingsReturn, setSettingsReturn] = useState<Screen>("dashboard");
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
  const busy = screen === "scanning" || screen === "cleaning";

  function refreshHome() {
    api
      .diskInfo()
      .then(setDrives)
      .catch(() => setDrives([]));
    api
      .lastSummary()
      .then(setLast)
      .catch(() => setLast(null));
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

  function navigate(target: NavTarget) {
    if (busy || target === screen) return;
    // Leaving the summary means the scan results are stale.
    if (screen === "summary") finish();
    setError(null);
    if (target === "settings") setSettingsReturn(screen === "review" ? "review" : "dashboard");
    setScreen(target);
  }

  const canReview = scans.length > 0 && screen !== "summary";

  return (
    <div className="shell">
      <Sidebar
        active={screen}
        busy={busy}
        canReview={canReview}
        canSettings={settings !== null}
        drives={drives}
        last={last}
        dryRun={dryRun}
        onNavigate={navigate}
      />
      <main className="main">
        <header className="topbar">
          <nav className="crumbs" aria-label="Location">
            <span>Clean My PC</span>
            <Icon name="chevronRight" size={13} />
            <strong>{TITLES[screen]}</strong>
          </nav>
          {dryRun && (
            <span className="chip warn" title="Nothing is deleted while dry run is on">
              <Icon name="flask" size={13} />
              Dry run
            </span>
          )}
        </header>
        {warning && (
          <div className="topbanner" role="alert">
            <Icon name="warning" size={15} />
            <span>{warning}</span>
            <button className="btn ghost sm" onClick={() => setWarning(null)} aria-label="Dismiss warning">
              Dismiss
            </button>
          </div>
        )}
        <div className="content">
          {screen === "dashboard" && <Dashboard drives={drives} last={last} dryRun={dryRun} error={error} onScan={startScan} />}
          {screen === "scanning" && <Scanning progress={progress} onCancel={() => api.cancelScan()} />}
          {screen === "review" && (
            <Review
              scans={scans}
              selection={selection}
              showAdvanced={showAdvanced}
              dryRun={dryRun}
              error={error}
              onSelection={setSelection}
              onClean={() => setConfirming(true)}
              onBack={() => {
                setError(null);
                setScreen("dashboard");
              }}
            />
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
                if (leave) setScreen(settingsReturn);
              }}
              onBack={() => setScreen(settingsReturn)}
            />
          )}
        </div>
      </main>
      {confirming && (
        <ConfirmDialog
          notes={confirmationNotes(scans, selection, showAdvanced)}
          total={selectedTotal(scans, selection, showAdvanced)}
          count={selectedIds(scans, selection, showAdvanced).length}
          dryRun={dryRun}
          onCancel={() => setConfirming(false)}
          onConfirm={startClean}
          onAdd={(ids) => setSelection((sel) => new Set([...sel, ...ids]))}
        />
      )}
    </div>
  );
}
