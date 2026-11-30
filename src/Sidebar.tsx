import type { CleanSummary, Drive } from "./api";
import { formatAge, formatBytes } from "./format";
import { Icon, type IconName } from "./icons";
import { Meter } from "./ui";
import { hostFreed } from "./summary";

export type NavTarget = "dashboard" | "review" | "settings";

interface Props {
  active: string;
  busy: boolean;
  canReview: boolean;
  canSettings: boolean;
  drives: Drive[];
  last: CleanSummary | null;
  dryRun: boolean;
  onNavigate: (target: NavTarget) => void;
}

export default function Sidebar({ active, busy, canReview, canSettings, drives, last, dryRun, onNavigate }: Props) {
  const items: { id: NavTarget; label: string; icon: IconName; enabled: boolean }[] = [
    { id: "dashboard", label: "Overview", icon: "home", enabled: true },
    { id: "review", label: "Review", icon: "review", enabled: canReview },
    { id: "settings", label: "Settings", icon: "sliders", enabled: canSettings },
  ];
  return (
    <aside className="sidebar">
      <div className="brand">
        <span className="brand-mark" aria-hidden="true">
          <svg viewBox="0 0 1024 1024" width="14" height="14">
            <path
              d="M300 640 L460 420 L560 520 L724 300"
              stroke="currentColor"
              strokeWidth="96"
              fill="none"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
            <rect x="260" y="720" width="504" height="80" rx="40" fill="currentColor" />
          </svg>
        </span>
        <span>Clean My PC</span>
      </div>

      <nav className="nav" aria-label="Main">
        {items.map((it) => (
          <button
            key={it.id}
            className={`nav-item ${active === it.id ? "active" : ""}`}
            disabled={busy || !it.enabled}
            aria-current={active === it.id ? "page" : undefined}
            onClick={() => onNavigate(it.id)}
          >
            <Icon name={it.icon} />
            {it.label}
          </button>
        ))}
      </nav>

      {drives.length > 0 && (
        <section className="side-section">
          <h2 className="eyebrow">Drives</h2>
          {drives.map((d) => {
            const pct = d.size > 0 ? ((d.size - d.freeSpace) / d.size) * 100 : 0;
            return (
              <div className="side-drive" key={d.deviceId}>
                <div className="side-drive-row">
                  <span className="side-drive-name">
                    <Icon name="drive" size={14} />
                    {d.deviceId}
                  </span>
                  <span className="faint num">{formatBytes(d.freeSpace)} free</span>
                </div>
                <Meter value={pct} tone={pct > 90 ? "danger" : undefined} />
              </div>
            );
          })}
        </section>
      )}

      <div className="side-foot">
        {dryRun && (
          <div className="side-note warn">
            <Icon name="flask" size={14} />
            <span>Dry run is on. Nothing will be deleted.</span>
          </div>
        )}
        <div className="side-note">
          <Icon name="clock" size={14} />
          {last ? (
            <span>
              Last clean {formatAge(last.finishedAtMs)}
              <br />
              <span className="faint">
                {formatBytes(hostFreed(last))} {last.dryRun ? "found (dry run)" : "freed"}
              </span>
            </span>
          ) : (
            <span>No cleans yet</span>
          )}
        </div>
      </div>
    </aside>
  );
}
