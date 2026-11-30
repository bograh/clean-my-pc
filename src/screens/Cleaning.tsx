import type { CleanEvent, CleanReport } from "../api";
import { formatBytes } from "../format";

export default function Cleaning({ events, names }: { events: CleanEvent[]; names: Record<string, string> }) {
  const finished = new Map<string, CleanReport>();
  const started: string[] = [];
  let elevating = false;
  for (const e of events) {
    if (e.type === "finished") finished.set(e.report.cleanerId, e.report);
    else if (e.type === "started") started.push(e.cleanerId);
    else elevating = true;
  }
  const running = started.filter((id) => !finished.has(id));
  return (
    <div className="screen">
      <h2>Cleaning…</h2>
      {elevating && (
        <div className="banner">
          Running administrator tasks — approve the Windows permission prompt. Compacting virtual disks can take several minutes.
        </div>
      )}
      <ul className="progress-list">
        {[...finished.values()].map((r) => (
          <li key={r.cleanerId} className="done">
            <span className="status">{r.errors.length > 0 ? "!" : "✓"}</span>
            <span className="name">{names[r.cleanerId] ?? r.cleanerId}</span>
            <span className="size">{formatBytes(r.bytesFreed)}</span>
          </li>
        ))}
        {running.map((id) => (
          <li key={id} className="running">
            <span className="status">
              <span className="spinner" />
            </span>
            <span className="name">{names[id] ?? id}</span>
            <span className="size" />
          </li>
        ))}
      </ul>
    </div>
  );
}
