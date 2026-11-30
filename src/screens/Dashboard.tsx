import type { CleanSummary, Drive } from "../api";
import { formatAge, formatBytes } from "../format";

interface Props {
  drives: Drive[];
  last: CleanSummary | null;
  error: string | null;
  onScan: () => void;
  onSettings?: () => void;
}

export default function Dashboard({ drives, last, error, onScan, onSettings }: Props) {
  return (
    <div className="screen dashboard">
      <header className="hero">
        <h1>Clean My PC</h1>
        <p className="muted">Find and remove developer caches, Docker leftovers, stale build folders and Windows junk.</p>
      </header>
      {error && <div className="banner error">{error}</div>}
      <section className="drives">
        {drives.map((d) => {
          const pct = d.size > 0 ? ((d.size - d.freeSpace) / d.size) * 100 : 0;
          return (
            <div className="drive" key={d.deviceId}>
              <div className="drive-head">
                <strong>{d.deviceId}</strong>
                <span>
                  {formatBytes(d.freeSpace)} free of {formatBytes(d.size)}
                </span>
              </div>
              <div className="bar">
                <div className={`bar-fill ${pct > 90 ? "danger" : ""}`} style={{ width: `${pct}%` }} />
              </div>
            </div>
          );
        })}
      </section>
      <div className="actions">
        <button className="primary big" onClick={onScan}>
          Scan
        </button>
        {onSettings && (
          <button className="ghost" onClick={onSettings}>
            Settings
          </button>
        )}
      </div>
      {last && (
        <p className="muted">
          Last clean {formatAge(last.finishedAtMs)}: {formatBytes(last.totalFreed)} freed{last.dryRun ? " (dry run)" : ""}.
        </p>
      )}
    </div>
  );
}
