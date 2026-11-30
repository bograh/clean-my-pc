import type { Category, CleanerScan, Item } from "./api";

export const CATEGORY_ORDER: Category[] = ["devCaches", "docker", "staleProjects", "windows", "wsl"];
export const CATEGORY_LABELS: Record<Category, string> = {
  devCaches: "Developer caches",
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

export function confirmationNotes(scans: CleanerScan[], sel: Set<string>, showAdvanced: boolean) {
  const items = selectedItems(scans, sel, showAdvanced);
  const cleanerIds = new Set(items.map((i) => i.cleanerId));
  return {
    riskyItems: items.filter((i) => i.risk !== "safe"),
    needsAdmin: items.some((i) => i.requiresAdmin),
    warnings: scans
      .filter((s) => cleanerIds.has(s.info.id) && s.info.warning)
      .map((s) => s.info.warning as string),
  };
}
