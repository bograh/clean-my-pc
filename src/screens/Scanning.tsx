import type { CleanerScan } from "../api";
import { formatBytes } from "../format";
import { Icon } from "../icons";
import { CATEGORY_ICON, Meter, PageHead, Spinner } from "../ui";

const scanSize = (s: CleanerScan) => s.items.reduce((sum, i) => sum + i.sizeBytes, 0);

export default function Scanning({ progress, onCancel }: { progress: Record<string, CleanerScan | null>; onCancel: () => void }) {
  const entries = Object.entries(progress);
  const done = entries.filter(([, s]) => s !== null).length;
  const found = entries.reduce((sum, [, s]) => sum + (s ? scanSize(s) : 0), 0);
  return (
    <div className="split">
      <div className="pane">
        <PageHead title="Scanning" sub="Checking caches, containers, projects and system folders. This only reads; nothing is deleted." />
        <ul className="list">
          {entries.length === 0 && (
            <li className="row">
              <Spinner />
              <span className="muted">Starting…</span>
            </li>
          )}
          {entries.map(([id, s]) => {
            const available = s?.availability.state === "available";
            return (
              <li key={id} className={`row ${s ? "" : "pending"}`}>
                <span className="row-status">{s ? <Icon name="check" className="ok" /> : <Spinner />}</span>
                {s && <Icon name={CATEGORY_ICON[s.info.category]} className="faint" />}
                <span className="row-name">{s ? s.info.name : <code>{id}</code>}</span>
                <span className="row-meta num">
                  {s
                    ? available
                      ? formatBytes(scanSize(s))
                      : s.availability.state === "notInstalled"
                        ? "not installed"
                        : "—"
                    : "checking"}
                </span>
              </li>
            );
          })}
        </ul>
      </div>
      <aside className="panel">
        <div className="panel-block">
          <span className="eyebrow">Found so far</span>
          <div className="stat">{formatBytes(found)}</div>
          <Meter value={entries.length ? (done / entries.length) * 100 : 0} />
          <div className="kv">
            <span>Checks finished</span>
            <span className="num">
              {done} of {entries.length}
            </span>
          </div>
        </div>
        <div className="panel-actions">
          <button className="btn" onClick={onCancel}>
            <Icon name="x" size={15} />
            Cancel scan
          </button>
        </div>
      </aside>
    </div>
  );
}
