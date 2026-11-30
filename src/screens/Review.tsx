import { useEffect, useRef, useState } from "react";
import type { Availability, CleanerScan, Item, Risk } from "../api";
import { formatAge, formatBytes } from "../format";
import { cleanerState, groupByCategory, selectedIds, selectedTotal, setCleaner, toggleItem, visibleItems } from "../selection";

export const RISK_LABEL: Record<Risk, string> = { safe: "Safe", review: "Review", dangerous: "Dangerous" };

function TriCheckbox({ state, label, onChange }: { state: "all" | "some" | "none"; label: string; onChange: (on: boolean) => void }) {
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (ref.current) ref.current.indeterminate = state === "some";
  }, [state]);
  return <input ref={ref} type="checkbox" aria-label={label} checked={state === "all"} onChange={(e) => onChange(e.target.checked)} />;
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
    <tr>
      <td>
        <input type="checkbox" checked={checked} onChange={onToggle} aria-label={item.label} />
      </td>
      <td className="label" title={item.path ?? item.label}>
        {item.label}
      </td>
      <td className="num">{sizeText(item)}</td>
      <td>{formatAge(item.lastModifiedMs)}</td>
      <td>
        <span className={`badge ${item.risk}`}>{RISK_LABEL[item.risk]}</span>
        {item.requiresAdmin && (
          <span className="badge admin" title="Needs administrator permission">
            Admin
          </span>
        )}
      </td>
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
  const note =
    availabilityText(scan.availability) ??
    scan.error ??
    (empty ? (hidden > 0 ? `${hidden} advanced item(s) hidden` : "Nothing to clean") : `${items.length} item${items.length === 1 ? "" : "s"}`);
  return (
    <div className={`cleaner ${empty ? "disabled" : ""}`}>
      <div className="cleaner-head">
        <TriCheckbox
          state={cleanerState(scan, selection, showAdvanced)}
          label={scan.info.name}
          onChange={(on) => onSelection(setCleaner(selection, scan, on, showAdvanced))}
        />
        <button className="link" disabled={empty} onClick={() => setOpen(!open)} aria-expanded={open}>
          {open ? "▾" : "▸"} {scan.info.name}
        </button>
        <span className="muted note" title={note}>
          {note}
        </span>
        <span className="num">{total > 0 ? formatBytes(total) : ""}</span>
      </div>
      {scan.info.warning && !empty && <p className="warning">{scan.info.warning}</p>}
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
  onSelection: (s: Set<string>) => void;
  onClean: () => void;
  onBack: () => void;
}

export default function Review({ scans, selection, showAdvanced, dryRun, onSelection, onClean, onBack }: Props) {
  const total = selectedTotal(scans, selection, showAdvanced);
  const count = selectedIds(scans, selection, showAdvanced).length;
  return (
    <div className="screen review">
      <div className="review-head">
        <h2>Review what to clean</h2>
        <button className="ghost" onClick={onBack}>
          Back
        </button>
      </div>
      {groupByCategory(scans).map((g) => (
        <section key={g.category} className="category">
          <h3>{g.label}</h3>
          {g.scans.map((s) => (
            <CleanerRow key={s.info.id} scan={s} selection={selection} showAdvanced={showAdvanced} onSelection={onSelection} />
          ))}
        </section>
      ))}
      <footer className="footer">
        {dryRun && <span className="badge review">Dry run</span>}
        <span>
          Selected: <strong>{formatBytes(total)}</strong> ({count} items)
        </span>
        <button className="primary" disabled={count === 0} onClick={onClean}>
          Clean
        </button>
      </footer>
    </div>
  );
}
