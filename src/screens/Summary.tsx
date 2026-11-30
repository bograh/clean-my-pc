import { APP_REPORT_ID, revealLog, type CleanSummary } from "../api";
import { formatBytes } from "../format";
import { Icon } from "../icons";

const MAX_ERRORS = 20;

export default function Summary({ summary, names, onDone }: { summary: CleanSummary; names: Record<string, string>; onDone: () => void }) {
  const failed = summary.reports.filter((r) => r.errors.length > 0);
  const name = (id: string) => (id === APP_REPORT_ID ? "App" : (names[id] ?? id));
  return (
    <div className="canvas">
      <div className="hero narrow">
        <span className="done-mark">
          <Icon name={summary.dryRun ? "flask" : "sparkles"} size={20} />
        </span>
        <p className="eyebrow">{summary.dryRun ? "Dry run complete" : "All done"}</p>
        <h1 className="display freed">{formatBytes(summary.totalFreed)}</h1>
        <p className="hero-sub">{summary.dryRun ? "would be freed. Nothing was deleted." : "freed on this PC."}</p>

        <div className="card table-card">
          <table className="report">
            <thead>
              <tr>
                <th>Cleaner</th>
                <th className="num">Freed</th>
                <th className="num">Cleaned</th>
                <th className="num">Skipped</th>
              </tr>
            </thead>
            <tbody>
              {summary.reports.map((r) => (
                <tr key={r.cleanerId}>
                  <td>
                    {r.errors.length > 0 && <Icon name="alert" size={13} className="warn-text inline" />}
                    {name(r.cleanerId)}
                  </td>
                  <td className="num strong">{formatBytes(r.bytesFreed)}</td>
                  <td className="num">{r.itemsCleaned}</td>
                  <td className="num">{r.skipped}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>

        {failed.length > 0 && (
          <details className="card errors">
            <summary>
              <Icon name="chevronRight" size={14} className="chev" />
              {failed.length} cleaner{failed.length === 1 ? "" : "s"} reported problems
              <span className="faint">Locked files are normal</span>
            </summary>
            {failed.map((r) => (
              <div key={r.cleanerId} className="error-group">
                <strong>{name(r.cleanerId)}</strong>
                <ul>
                  {r.errors.slice(0, MAX_ERRORS).map((e, i) => (
                    <li key={i}>
                      <code>{e}</code>
                    </li>
                  ))}
                </ul>
                {r.errors.length > MAX_ERRORS && <p className="muted small">…and {r.errors.length - MAX_ERRORS} more in the log</p>}
              </div>
            ))}
          </details>
        )}

        <div className="hero-actions">
          {summary.logPath && (
            <button className="btn" onClick={() => revealLog(summary.logPath as string)}>
              <Icon name="file" size={15} />
              Open log
            </button>
          )}
          <button className="btn primary" onClick={onDone}>
            Done
          </button>
        </div>
      </div>
    </div>
  );
}
