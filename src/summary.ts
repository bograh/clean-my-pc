import { COMPACT_CLEANER_ID, type CleanSummary } from "./api";

/** Space that actually left the Windows drive (older saved summaries count everything). */
export function hostFreed(s: CleanSummary): number {
  return Math.max(0, s.totalFreed - (s.virtualDiskFreed ?? 0));
}

/** True when this clean ran the virtual disk shrink. */
export function compactRan(s: CleanSummary): boolean {
  return s.reports.some((r) => r.cleanerId === COMPACT_CLEANER_ID);
}

/** Measured change in free space on the Windows drive, or null when not measured. */
export function measuredGain(s: CleanSummary): number | null {
  return s.freeSpace ? s.freeSpace.after - s.freeSpace.before : null;
}
