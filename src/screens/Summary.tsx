import { APP_REPORT_ID, revealLog, type CleanSummary } from "../api";
import { formatBytes } from "../format";

const MAX_ERRORS = 20;

export default function Summary({ summary, names, onDone }: { summary: CleanSummary; names: Record<string, string>; onDone: () => void }) {
  const failed = summary.reports.filter((r) => r.errors.length > 0);
  const name = (id: string) => (id === APP_REPORT_ID ? "App" : (names[id] ?? id));
  return (
    <div className="screen summary">
      <h2>{summary.dryRun ? "Dry run complete" : "Done"}</h2>
      <p className="freed">{formatBytes(summary.totalFreed)}</p>
      <p className="muted">{summary.dryRun ? "would be freed — nothing was deleted" : "freed"}</p>
      <table className="items">
        <thead>
          <tr>
            <th>What</th>
            <th className="num">Freed</th>
            <th className="num">Cleaned</th>
            <th className="num">Skipped</th>
          </tr>
        </thead>
        <tbody>
          {summary.reports.map((r) => (
            <tr key={r.cleanerId}>
              <td>{name(r.cleanerId)}</td>
              <td className="num">{formatBytes(r.bytesFreed)}</td>
              <td className="num">{r.itemsCleaned}</td>
              <td className="num">{r.skipped}</td>
            </tr>
          ))}
        </tbody>
      </table>
      {failed.length > 0 && (
        <details className="errors">
          <summary>{failed.length} cleaner(s) reported problems (locked files are normal)</summary>
          {failed.map((r) => (
            <div key={r.cleanerId}>
              <strong>{name(r.cleanerId)}</strong>
              <ul>
                {r.errors.slice(0, MAX_ERRORS).map((e, i) => (
                  <li key={i}>{e}</li>
                ))}
              </ul>
              {r.errors.length > MAX_ERRORS && <p className="muted">…and {r.errors.length - MAX_ERRORS} more in the log</p>}
            </div>
          ))}
        </details>
      )}
      <div className="actions">
        {summary.logPath && (
          <button className="ghost" onClick={() => revealLog(summary.logPath as string)}>
            Open log
          </button>
        )}
        <button className="primary" onClick={onDone}>
          Done
        </button>
      </div>
    </div>
  );
}
