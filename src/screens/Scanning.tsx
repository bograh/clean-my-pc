import type { CleanerScan } from "../api";
import { formatBytes } from "../format";

const scanSize = (s: CleanerScan) => s.items.reduce((sum, i) => sum + i.sizeBytes, 0);

export default function Scanning({ progress, onCancel }: { progress: Record<string, CleanerScan | null>; onCancel: () => void }) {
  const entries = Object.entries(progress);
  const done = entries.filter(([, s]) => s !== null).length;
  const found = entries.reduce((sum, [, s]) => sum + (s ? scanSize(s) : 0), 0);
  return (
    <div className="screen">
      <h2>Scanning…</h2>
      <p className="muted">
        {done} of {entries.length} checks finished · {formatBytes(found)} found so far
      </p>
      <ul className="progress-list">
        {entries.map(([id, s]) => (
          <li key={id} className={s ? "done" : "running"}>
            <span className="status">{s ? "✓" : <span className="spinner" />}</span>
            <span className="name">{s ? s.info.name : id}</span>
            <span className="size">{s && s.availability.state === "available" ? formatBytes(scanSize(s)) : s ? "—" : ""}</span>
          </li>
        ))}
      </ul>
      <button className="ghost" onClick={onCancel}>
        Cancel
      </button>
    </div>
  );
}
