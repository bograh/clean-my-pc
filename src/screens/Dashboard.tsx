import type { CleanSummary, Drive } from "../api";
import { formatAge, formatBytes } from "../format";
import { Icon } from "../icons";
import { CATEGORY_LABELS, CATEGORY_ORDER } from "../selection";
import { CATEGORY_BLURB, CATEGORY_ICON, Callout, Meter } from "../ui";
import { hostFreed } from "../summary";

interface Props {
  drives: Drive[];
  last: CleanSummary | null;
  dryRun: boolean;
  error: string | null;
  onScan: () => void;
}

function greeting(hour: number): string {
  if (hour < 5) return "Working late";
  if (hour < 12) return "Good morning";
  if (hour < 18) return "Good afternoon";
  return "Good evening";
}

export default function Dashboard({ drives, last, dryRun, error, onScan }: Props) {
  return (
    <div className="canvas">
      <div className="hero">
        <div className="pill">
          {last ? (
            <>
              Last clean {formatAge(last.finishedAtMs)}
              <span className="dot" />
              <span className="accent-text">
                {formatBytes(hostFreed(last))} {last.dryRun ? "found" : "freed"}
              </span>
            </>
          ) : (
            <>
              Ready to scan
              <span className="dot" />
              <span className="accent-text">Nothing is removed until you confirm</span>
            </>
          )}
        </div>
        <h1 className="display">{greeting(new Date().getHours())}</h1>
        <p className="hero-sub">Find developer caches, Docker leftovers, stale build folders and Windows junk.</p>

        {error && (
          <Callout tone="error" icon="alert">
            {error}
          </Callout>
        )}

        <div className="composer">
          <div className="composer-drives">
            {drives.length === 0 && <p className="muted">Drive information isn't available right now.</p>}
            {drives.map((d) => {
              const used = d.size - d.freeSpace;
              const pct = d.size > 0 ? (used / d.size) * 100 : 0;
              return (
                <div className="drive" key={d.deviceId}>
                  <div className="drive-row">
                    <span className="drive-name">
                      <Icon name="drive" size={15} />
                      {d.deviceId}
                    </span>
                    <span className="num muted">
                      <strong className="strong">{formatBytes(d.freeSpace)}</strong> free of {formatBytes(d.size)}
                    </span>
                  </div>
                  <Meter value={pct} tone={pct > 90 ? "danger" : undefined} />
                </div>
              );
            })}
          </div>
          <div className="composer-foot">
            <div className="composer-hints">
              <span className="hint">
                <Icon name="shield" size={14} />
                Safe items preselected
              </span>
              <span className="hint">
                <Icon name="lock" size={14} />
                Admin tasks ask first
              </span>
              {dryRun && (
                <span className="hint warn">
                  <Icon name="flask" size={14} />
                  Dry run
                </span>
              )}
            </div>
            <button className="btn primary" onClick={onScan}>
              <Icon name="search" size={15} />
              Scan this PC
            </button>
          </div>
        </div>

        <h2 className="eyebrow">What gets checked</h2>
        <div className="tiles">
          {CATEGORY_ORDER.map((c) => (
            <div className="tile" key={c}>
              <span className="tile-icon">
                <Icon name={CATEGORY_ICON[c]} size={15} />
              </span>
              <div>
                <h3>{CATEGORY_LABELS[c]}</h3>
                <p>{CATEGORY_BLURB[c]}</p>
              </div>
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
