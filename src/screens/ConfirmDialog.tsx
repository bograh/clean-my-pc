import { useEffect } from "react";
import type { Item } from "../api";
import { formatBytes } from "../format";
import { Icon } from "../icons";
import { Callout, RiskBadge } from "../ui";

interface Props {
  notes: { riskyItems: Item[]; needsAdmin: boolean; warnings: string[] };
  total: number;
  count: number;
  dryRun: boolean;
  onCancel: () => void;
  onConfirm: () => void;
}

const MAX_LISTED = 15;

export default function ConfirmDialog({ notes, total, count, dryRun, onCancel, onConfirm }: Props) {
  const shown = notes.riskyItems.slice(0, MAX_LISTED);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onCancel();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onCancel]);

  return (
    <div className="modal-backdrop" role="dialog" aria-modal="true" aria-labelledby="confirm-title">
      <div className="modal">
        <div className="modal-head">
          <span className={`modal-icon ${dryRun ? "" : "danger"}`}>
            <Icon name={dryRun ? "flask" : "trash"} size={18} />
          </span>
          <div>
            <h2 id="confirm-title">{dryRun ? "Start a dry run?" : "Clean now?"}</h2>
            <p className="muted">
              {count} item{count === 1 ? "" : "s"}, about <strong className="strong">{formatBytes(total)}</strong>,{" "}
              {dryRun ? "would be removed. Nothing is deleted in a dry run." : "will be permanently removed."}
            </p>
          </div>
        </div>
        {shown.length > 0 && (
          <>
            <h3 className="eyebrow">Please double-check these</h3>
            <ul className="risky">
              {shown.map((i) => (
                <li key={i.id} title={i.path ?? i.label}>
                  <span className="risky-label">{i.label}</span>
                  <span className="badges">
                    <RiskBadge item={i} />
                  </span>
                </li>
              ))}
            </ul>
            {notes.riskyItems.length > shown.length && <p className="muted small">…and {notes.riskyItems.length - shown.length} more</p>}
          </>
        )}
        <div className="modal-notes">
          {notes.warnings.map((w) => (
            <Callout key={w}>{w}</Callout>
          ))}
          {notes.needsAdmin && (
            <Callout tone="info" icon="lock">
              Windows will ask for administrator permission for some items.
            </Callout>
          )}
        </div>
        <div className="modal-actions">
          <button className="btn ghost" onClick={onCancel} autoFocus>
            Cancel
          </button>
          <button className={`btn primary ${dryRun ? "" : "danger"}`} onClick={onConfirm}>
            {dryRun ? "Start dry run" : "Clean now"}
          </button>
        </div>
      </div>
    </div>
  );
}
