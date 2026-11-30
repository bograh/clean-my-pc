import { APP_REPORT_ID, revealLog, type CleanSummary } from "../api";
import { formatBytes } from "../format";
import { Icon } from "../icons";
import { compactRan, hostFreed, measuredGain } from "../summary";
import { Callout } from "../ui";

const MAX_ERRORS = 20;

export default function Summary({ summary, names, onDone }: { summary: CleanSummary; names: Record<string, string>; onDone: () => void }) {
  const failed = summary.reports.filter((r) => r.errors.length > 0);
  const name = (id: string) => (id === APP_REPORT_ID ? "App" : (names[id] ?? id));
  const inDisks = summary.virtualDiskFreed ?? 0;
  const gain = summary.dryRun ? null : measuredGain(summary);
  return (
    <div className="canvas">
      <div className="hero narrow">
        <span className="done-mark">
          <Icon name={summary.dryRun ? "flask" : "sparkles"} size={20} />
        </span>
        <p className="eyebrow">{summary.dryRun ? "Dry run complete" : "All done"}</p>
        <h1 className="display freed">{formatBytes(hostFreed(summary))}</h1>
        <p className="hero-sub">
          {summary.dryRun ? "would be freed on your Windows drive. Nothing was deleted." : "freed on your Windows drive."}
        </p>
        {gain !== null && summary.freeSpace && (
          <p className="measured">
            Free space on {summary.freeSpace.drive} went from {formatBytes(summary.freeSpace.before)} to{" "}
            <strong>{formatBytes(summary.freeSpace.after)}</strong> ({gain >= 0 ? "+" : "−"}
            {formatBytes(Math.abs(gain))}, measured; other apps writing at the same time affect this).
          </p>
        )}
        {inDisks > 0 && (
          <div className="hero-note">
            {compactRan(summary) ? (
              <Callout tone="info" icon="drive">
                {formatBytes(inDisks)} was cleared inside WSL and Docker virtual disks, and shrinking them returned{" "}
                <strong>{formatBytes(summary.compacted ?? 0)}</strong> to Windows (included above).
              </Callout>
            ) : (
              <Callout tone="info" icon="drive">
                <strong>{formatBytes(inDisks)}</strong> more {summary.dryRun ? "would be" : "was"} cleared inside WSL and Docker virtual
                disks. Windows gets that space back only after the disks are shrunk: scan again and select{" "}
                <strong>Shrink WSL &amp; Docker virtual disks</strong>.
              </Callout>
            )}
          </div>
        )}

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
                    {(r.virtualDiskBytes ?? 0) > 0 && (
                      <span className="badge vhd" title="Freed inside a WSL/Docker virtual disk; shrink the disk to return it to Windows">
                        {r.virtualDiskBytes === r.bytesFreed ? "in virtual disk" : `${formatBytes(r.virtualDiskBytes ?? 0)} in virtual disk`}
                      </span>
                    )}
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
