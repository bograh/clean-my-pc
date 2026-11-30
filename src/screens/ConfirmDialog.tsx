import type { Item } from "../api";
import { formatBytes } from "../format";
import { RISK_LABEL } from "./Review";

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
  return (
    <div className="modal-backdrop" role="dialog" aria-modal="true" aria-labelledby="confirm-title">
      <div className="modal">
        <h2 id="confirm-title">{dryRun ? "Start a dry run?" : "Clean now?"}</h2>
        <p>
          {count} items, about {formatBytes(total)}, {dryRun ? "would be removed (nothing is deleted in a dry run)." : "will be permanently removed."}
        </p>
        {shown.length > 0 && (
          <>
            <h4>Please double-check these</h4>
            <ul className="risky">
              {shown.map((i) => (
                <li key={i.id} title={i.path ?? i.label}>
                  <span className={`badge ${i.risk}`}>{RISK_LABEL[i.risk]}</span> {i.label}
                </li>
              ))}
            </ul>
            {notes.riskyItems.length > shown.length && <p className="muted">…and {notes.riskyItems.length - shown.length} more</p>}
          </>
        )}
        {notes.warnings.map((w) => (
          <p key={w} className="warning">
            {w}
          </p>
        ))}
        {notes.needsAdmin && <p className="warning">Windows will ask for administrator permission for some items.</p>}
        <div className="actions">
          <button className="ghost" onClick={onCancel}>
            Cancel
          </button>
          <button className="primary danger" onClick={onConfirm}>
            {dryRun ? "Start dry run" : "Clean now"}
          </button>
        </div>
      </div>
    </div>
  );
}
