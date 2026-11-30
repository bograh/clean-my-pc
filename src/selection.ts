import { COMPACT_CLEANER_ID, VIRTUAL_DISK, type Category, type CleanerScan, type Item } from "./api";

export const CATEGORY_ORDER: Category[] = ["devCaches", "docker", "staleProjects", "apps", "windows", "wsl"];
export const CATEGORY_LABELS: Record<Category, string> = {
  devCaches: "Developer caches",
  apps: "Apps & browsers",
  docker: "Docker",
  staleProjects: "Inactive projects",
  windows: "Windows",
  wsl: "WSL",
};

export function visibleItems(scan: CleanerScan, showAdvanced: boolean): Item[] {
  return scan.items.filter((i) => showAdvanced || i.risk !== "dangerous");
}

export function defaultSelection(scans: CleanerScan[]): Set<string> {
  // Unknown-size items (e.g. admin-only Windows temp) stay unchecked so a default clean never triggers UAC.
  return new Set(
    scans.flatMap((s) => s.items.filter((i) => i.risk === "safe" && !i.meta.sizeUnknown).map((i) => i.id)),
  );
}

export function toggleItem(sel: Set<string>, id: string): Set<string> {
  const next = new Set(sel);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  return next;
}

export function setCleaner(sel: Set<string>, scan: CleanerScan, on: boolean, showAdvanced: boolean): Set<string> {
  const next = new Set(sel);
  for (const i of visibleItems(scan, showAdvanced)) {
    if (on) next.add(i.id);
    else next.delete(i.id);
  }
  return next;
}

export function cleanerState(scan: CleanerScan, sel: Set<string>, showAdvanced: boolean): "all" | "some" | "none" {
  const items = visibleItems(scan, showAdvanced);
  const n = items.filter((i) => sel.has(i.id)).length;
  if (n === 0) return "none";
  return n === items.length ? "all" : "some";
}

function selectedItems(scans: CleanerScan[], sel: Set<string>, showAdvanced: boolean): Item[] {
  return scans.flatMap((s) => visibleItems(s, showAdvanced)).filter((i) => sel.has(i.id));
}

export function selectedIds(scans: CleanerScan[], sel: Set<string>, showAdvanced: boolean): string[] {
  return selectedItems(scans, sel, showAdvanced).map((i) => i.id);
}

export function selectedTotal(scans: CleanerScan[], sel: Set<string>, showAdvanced: boolean): number {
  return selectedItems(scans, sel, showAdvanced).reduce((sum, i) => sum + i.sizeBytes, 0);
}

export function groupByCategory(scans: CleanerScan[]) {
  return CATEGORY_ORDER.map((category) => ({
    category,
    label: CATEGORY_LABELS[category],
    scans: scans.filter((s) => s.info.category === category),
  })).filter((g) => g.scans.length > 0);
}

/**
 * Selected space that sits inside WSL/Docker virtual disks whose shrink item is not selected:
 * deleting it frees nothing on the Windows drive until that disk is compacted.
 */
export function shrinkSuggestion(scans: CleanerScan[], sel: Set<string>, showAdvanced: boolean) {
  const items = selectedItems(scans, sel, showAdvanced);
  const compactable = scans.filter((s) => s.info.id === COMPACT_CLEANER_ID).flatMap((s) => visibleItems(s, showAdvanced));
  const shrinking = new Set(compactable.filter((c) => sel.has(c.id)).map((c) => c.meta[VIRTUAL_DISK]));
  const stranded = items.filter((i) => i.cleanerId !== COMPACT_CLEANER_ID && i.meta[VIRTUAL_DISK] && !shrinking.has(i.meta[VIRTUAL_DISK]));
  const disks = new Set(stranded.map((i) => i.meta[VIRTUAL_DISK]));
  return {
    bytes: stranded.reduce((sum, i) => sum + i.sizeBytes, 0),
    /** Shrink items that would return that space; may be empty (e.g. WSL disk not found). */
    compactItems: compactable.filter((c) => disks.has(c.meta[VIRTUAL_DISK]) && !sel.has(c.id)),
  };
}

export function confirmationNotes(scans: CleanerScan[], sel: Set<string>, showAdvanced: boolean) {
  const items = selectedItems(scans, sel, showAdvanced);
  const cleanerIds = new Set(items.map((i) => i.cleanerId));
  return {
    riskyItems: items.filter((i) => i.risk !== "safe"),
    needsAdmin: items.some((i) => i.requiresAdmin),
    shrink: shrinkSuggestion(scans, sel, showAdvanced),
    warnings: scans
      .filter((s) => cleanerIds.has(s.info.id) && s.info.warning)
      .map((s) => s.info.warning as string),
  };
}
