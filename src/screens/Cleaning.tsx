import type { CleanEvent, CleanReport } from "../api";
import { formatBytes } from "../format";
import { Icon } from "../icons";
import { Callout, PageHead, Spinner } from "../ui";

export default function Cleaning({ events, names }: { events: CleanEvent[]; names: Record<string, string> }) {
  const finished = new Map<string, CleanReport>();
  const started: string[] = [];
  let elevating = false;
  for (const e of events) {
    if (e.type === "finished") finished.set(e.report.cleanerId, e.report);
    else if (e.type === "started") {
      if (!started.includes(e.cleanerId)) started.push(e.cleanerId);
    }
    else elevating = true;
  }
  const running = started.filter((id) => !finished.has(id));
  const freed = [...finished.values()].reduce((sum, r) => sum + r.bytesFreed, 0);
  return (
    <div className="split">
      <div className="pane">
        <PageHead title="Cleaning" sub="Keep the app open until this finishes." />
        {elevating && (
          <Callout tone="info" icon="lock">
            Running administrator tasks. Approve the Windows permission prompt. Compacting virtual disks can take several minutes.
          </Callout>
        )}
        <ul className="list">
          {[...finished.values()].map((r) => {
            const failed = r.errors.length > 0;
            return (
              <li key={r.cleanerId} className="row">
                <span className="row-status">
                  <Icon name={failed ? "alert" : "check"} className={failed ? "warn-text" : "ok"} />
                </span>
                <span className="row-name">{names[r.cleanerId] ?? r.cleanerId}</span>
                {failed && (
                  <span className="row-tag">
                    {r.errors.length} issue{r.errors.length === 1 ? "" : "s"}
                  </span>
                )}
                <span className="row-meta num">{formatBytes(r.bytesFreed)}</span>
              </li>
            );
          })}
          {running.map((id) => (
            <li key={id} className="row pending">
              <span className="row-status">
                <Spinner />
              </span>
              <span className="row-name">{names[id] ?? id}</span>
              <span className="row-meta">working</span>
            </li>
          ))}
          {events.length === 0 && (
            <li className="row pending">
              <Spinner />
              <span className="muted">Starting…</span>
            </li>
          )}
        </ul>
      </div>
      <aside className="panel">
        <div className="panel-block">
          <span className="eyebrow">Freed so far</span>
          <div className="stat">{formatBytes(freed)}</div>
          <div className="kv">
            <span>Finished</span>
            <span className="num">
              {finished.size} of {started.length || "…"}
            </span>
          </div>
        </div>
      </aside>
    </div>
  );
}
