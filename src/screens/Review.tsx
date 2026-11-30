import { useEffect, useRef, useState } from "react";
import type { Availability, CleanerScan, Item } from "../api";
import { formatAge, formatBytes } from "../format";
import { Icon } from "../icons";
import { cleanerState, groupByCategory, setCleaner, toggleItem, visibleItems } from "../selection";
import { CATEGORY_ICON, Callout, Meter, PageHead, RiskBadge } from "../ui";

function TriCheckbox({
  state,
  label,
  disabled,
  onChange,
}: {
  state: "all" | "some" | "none";
  label: string;
  disabled?: boolean;
  onChange: (on: boolean) => void;
}) {
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (ref.current) ref.current.indeterminate = state === "some";
  }, [state]);
  return (
    <input
      ref={ref}
      type="checkbox"
      aria-label={label}
      disabled={disabled}
      checked={state === "all"}
      onChange={(e) => onChange(e.target.checked)}
    />
  );
}

function availabilityText(a: Availability): string | null {
  switch (a.state) {
    case "available":
      return null;
    case "notInstalled":
      return "Not installed";
    case "unavailable":
      return a.reason;
  }
}

function sizeText(item: Item): string {
  if (item.sizeBytes > 0) return formatBytes(item.sizeBytes);
  if (item.meta.sizeUnknown) return "size unknown";
  if (item.meta.fileSize) return `disk ${formatBytes(Number(item.meta.fileSize))}`;
  return "—";
}

function ItemRow({ item, checked, onToggle }: { item: Item; checked: boolean; onToggle: () => void }) {
  return (
    <tr className={checked ? "checked" : ""}>
      <td className="cb">
        <input type="checkbox" checked={checked} onChange={onToggle} aria-label={item.label} />
      </td>
      <td className="label" title={item.path ?? item.label}>
        <span className="item-label">{item.label}</span>
        <span className="item-meta">
          {item.lastModifiedMs !== null && <span>{formatAge(item.lastModifiedMs)}</span>}
          {item.path && item.path !== item.label && <code>{item.path}</code>}
        </span>
      </td>
      <td className="badges">
        <RiskBadge item={item} />
      </td>
      <td className="num size">{sizeText(item)}</td>
    </tr>
  );
}

interface RowProps {
  scan: CleanerScan;
  selection: Set<string>;
  showAdvanced: boolean;
  onSelection: (s: Set<string>) => void;
}

function CleanerRow({ scan, selection, showAdvanced, onSelection }: RowProps) {
  const [open, setOpen] = useState(false);
  const items = visibleItems(scan, showAdvanced);
  const hidden = scan.items.length - items.length;
  const total = items.reduce((s, i) => s + i.sizeBytes, 0);
  const empty = items.length === 0;
  const picked = items.filter((i) => selection.has(i.id)).length;
  const problem = availabilityText(scan.availability) ?? scan.error;
  const note =
    problem ??
    (empty
      ? hidden > 0
        ? `${hidden} dangerous item${hidden === 1 ? "" : "s"} hidden`
        : "Nothing to clean"
      : `${picked} of ${items.length} selected`);
  return (
    <div className={`group ${empty ? "empty" : ""} ${open ? "open" : ""}`}>
      <div className="group-head">
        <TriCheckbox
          state={cleanerState(scan, selection, showAdvanced)}
          label={scan.info.name}
          disabled={empty}
          onChange={(on) => onSelection(setCleaner(selection, scan, on, showAdvanced))}
        />
        <button className="group-toggle" disabled={empty} onClick={() => setOpen(!open)} aria-expanded={open}>
          <Icon name="chevronRight" size={14} className="chev" />
          <span className="group-name">{scan.info.name}</span>
          <span className={`group-note ${problem ? "problem" : ""}`} title={note}>
            {note}
          </span>
        </button>
        <span className="num group-size">{total > 0 ? formatBytes(total) : ""}</span>
      </div>
      {scan.info.warning && !empty && (
        <p className="group-warning">
          <Icon name="warning" size={13} />
          {scan.info.warning}
        </p>
      )}
      {open && !empty && (
        <table className="items">
          <tbody>
            {items.map((i) => (
              <ItemRow key={i.id} item={i} checked={selection.has(i.id)} onToggle={() => onSelection(toggleItem(selection, i.id))} />
            ))}
          </tbody>
        </table>
      )}
    </div>
  );
}

interface Props {
  scans: CleanerScan[];
  selection: Set<string>;
  showAdvanced: boolean;
  dryRun: boolean;
  error: string | null;
  onSelection: (s: Set<string>) => void;
  onClean: () => void;
  onBack: () => void;
}

export default function Review({ scans, selection, showAdvanced, dryRun, error, onSelection, onClean, onBack }: Props) {
  const visible = scans.flatMap((s) => visibleItems(s, showAdvanced));
  const chosen = visible.filter((i) => selection.has(i.id));
  const found = visible.reduce((sum, i) => sum + i.sizeBytes, 0);
  const total = chosen.reduce((sum, i) => sum + i.sizeBytes, 0);
  const count = chosen.length;
  const needReview = chosen.filter((i) => i.risk !== "safe").length;
  const needAdmin = chosen.filter((i) => i.requiresAdmin).length;

  return (
    <div className="split">
      <div className="pane">
        <PageHead
          title="Review what to clean"
          sub="Safe items are preselected. Expand a group to pick individual items."
          actions={
            <button className="btn ghost" onClick={onBack}>
              <Icon name="arrowLeft" size={15} />
              Back
            </button>
          }
        />
        {error && (
          <Callout tone="error" icon="alert">
            {error}
          </Callout>
        )}
        {groupByCategory(scans).map((g) => {
          const size = g.scans.reduce((sum, s) => sum + visibleItems(s, showAdvanced).reduce((t, i) => t + i.sizeBytes, 0), 0);
          return (
            <section key={g.category} className="category">
              <h2 className="category-head">
                <Icon name={CATEGORY_ICON[g.category]} size={14} />
                <span>{g.label}</span>
                <span className="faint num">{size > 0 ? formatBytes(size) : ""}</span>
              </h2>
              <div className="groups">
                {g.scans.map((s) => (
                  <CleanerRow key={s.info.id} scan={s} selection={selection} showAdvanced={showAdvanced} onSelection={onSelection} />
                ))}
              </div>
            </section>
          );
        })}
      </div>
      <aside className="panel">
        <div className="panel-block">
          <span className="eyebrow">Selected</span>
          <div className="stat">
            {formatBytes(total)}
            <span className="stat-of">of {formatBytes(found)}</span>
          </div>
          <Meter value={found > 0 ? (total / found) * 100 : 0} />
          <div className="kv">
            <span>Items</span>
            <span className="num">{count}</span>
          </div>
          <div className="kv detail">
            <span>Need a second look</span>
            <span className={`num ${needReview ? "warn-text" : ""}`}>{needReview}</span>
          </div>
          <div className="kv detail">
            <span>Need admin</span>
            <span className="num">{needAdmin}</span>
          </div>
        </div>
        {dryRun && (
          <div className="panel-block detail">
            <Callout tone="warn" icon="flask">
              Dry run is on. You'll see what would be removed, but nothing is deleted.
            </Callout>
          </div>
        )}
        <div className="panel-actions">
          <button className={`btn primary block ${dryRun ? "" : "danger"}`} disabled={count === 0} onClick={onClean}>
            <Icon name={dryRun ? "flask" : "trash"} size={15} />
            {dryRun ? "Start dry run" : `Clean ${formatBytes(total)}`}
          </button>
        </div>
      </aside>
    </div>
  );
}
