import { describe, expect, it } from "vitest";
import type { CleanerScan, Item, Risk } from "./api";
import {
  cleanerState,
  confirmationNotes,
  defaultSelection,
  groupByCategory,
  selectedIds,
  selectedTotal,
  setCleaner,
  shrinkSuggestion,
  toggleItem,
} from "./selection";

const item = (cleanerId: string, key: string, risk: Risk, size = 10, admin = false): Item => ({
  id: `${cleanerId}:${key}`,
  cleanerId,
  label: key,
  path: null,
  sizeBytes: size,
  lastModifiedMs: null,
  risk,
  requiresAdmin: admin,
  meta: {},
});

const scans: CleanerScan[] = [
  {
    info: { id: "npm", name: "npm cache", category: "devCaches", warning: null },
    availability: { state: "available" },
    items: [item("npm", "cache", "safe", 100)],
    error: null,
  },
  {
    info: { id: "docker-volumes", name: "Unused volumes", category: "docker", warning: "careful" },
    availability: { state: "available" },
    items: [item("docker-volumes", "v1", "dangerous", 1000)],
    error: null,
  },
  {
    info: { id: "stale-projects", name: "Stale", category: "staleProjects", warning: null },
    availability: { state: "available" },
    items: [item("stale-projects", "a", "review", 20), item("stale-projects", "b", "review", 30)],
    error: null,
  },
  {
    info: { id: "wsl-compact", name: "Shrink", category: "wsl", warning: "shuts down WSL" },
    availability: { state: "available" },
    items: [item("wsl-compact", "ubuntu", "review", 0, true)],
    error: null,
  },
];

describe("selection", () => {
  it("pre-selects only safe items", () => {
    expect([...defaultSelection(scans)]).toEqual(["npm:cache"]);
  });

  it("does not pre-select safe items whose size is unknown", () => {
    const unknown = { ...item("windows-junk", "wintemp", "safe", 0, true), meta: { sizeUnknown: "true" } };
    const withUnknown: CleanerScan[] = [{ ...scans[0], items: [...scans[0].items, unknown] }];
    expect([...defaultSelection(withUnknown)]).toEqual(["npm:cache"]);
  });

  it("hides dangerous items unless advanced", () => {
    const all = new Set(["npm:cache", "docker-volumes:v1"]);
    expect(selectedTotal(scans, all, false)).toBe(100);
    expect(selectedTotal(scans, all, true)).toBe(1100);
    expect(selectedIds(scans, all, false)).toEqual(["npm:cache"]);
  });

  it("toggles items and whole cleaners", () => {
    let sel = toggleItem(new Set(), "stale-projects:a");
    expect(cleanerState(scans[2], sel, false)).toBe("some");
    sel = setCleaner(sel, scans[2], true, false);
    expect(cleanerState(scans[2], sel, false)).toBe("all");
    sel = setCleaner(sel, scans[2], false, false);
    expect(cleanerState(scans[2], sel, false)).toBe("none");
    sel = toggleItem(toggleItem(sel, "npm:cache"), "npm:cache");
    expect(sel.has("npm:cache")).toBe(false);
  });

  it("groups by category in fixed order", () => {
    expect(groupByCategory(scans).map((g) => g.category)).toEqual(["devCaches", "docker", "staleProjects", "wsl"]);
  });

  it("collects confirmation notes", () => {
    const sel = new Set(["npm:cache", "stale-projects:a", "wsl-compact:ubuntu"]);
    const notes = confirmationNotes(scans, sel, false);
    expect(notes.riskyItems.map((i) => i.id)).toEqual(["stale-projects:a", "wsl-compact:ubuntu"]);
    expect(notes.needsAdmin).toBe(true);
    expect(notes.warnings).toEqual(["shuts down WSL"]);
  });
});

describe("shrinkSuggestion", () => {
  const inDisk = (i: Item, disk: string): Item => ({ ...i, meta: { ...i.meta, virtualDisk: disk } });
  const vscans: CleanerScan[] = [
    {
      info: { id: "wsl-caches", name: "WSL caches", category: "wsl", warning: null },
      availability: { state: "available" },
      items: [inDisk(item("wsl-caches", "Ubuntu:npm", "safe", 500), "Ubuntu")],
      error: null,
    },
    {
      info: { id: "docker-build-cache", name: "Build cache", category: "docker", warning: null },
      availability: { state: "available" },
      items: [inDisk(item("docker-build-cache", "all", "safe", 300), "docker")],
      error: null,
    },
    {
      info: { id: "npm", name: "npm", category: "devCaches", warning: null },
      availability: { state: "available" },
      items: [item("npm", "cache", "safe", 50)],
      error: null,
    },
    {
      info: { id: "wsl-compact", name: "Shrink", category: "wsl", warning: null },
      availability: { state: "available" },
      items: [
        inDisk(item("wsl-compact", "ubuntu", "review", 0, true), "Ubuntu"),
        inDisk(item("wsl-compact", "docker", "review", 0, true), "docker"),
        inDisk(item("wsl-compact", "debian", "review", 0, true), "Debian"),
      ],
      error: null,
    },
  ];

  it("offers to shrink exactly the disks holding selected space", () => {
    const sel = new Set(["wsl-caches:Ubuntu:npm", "docker-build-cache:all", "npm:cache"]);
    const s = shrinkSuggestion(vscans, sel, false);
    expect(s.bytes).toBe(800);
    expect(s.compactItems.map((i) => i.id)).toEqual(["wsl-compact:ubuntu", "wsl-compact:docker"]);
  });

  it("does not count disks that are already being shrunk", () => {
    const sel = new Set(["wsl-caches:Ubuntu:npm", "docker-build-cache:all", "wsl-compact:ubuntu"]);
    const s = shrinkSuggestion(vscans, sel, false);
    expect(s.bytes).toBe(300);
    expect(s.compactItems.map((i) => i.id)).toEqual(["wsl-compact:docker"]);
  });

  it("is empty when nothing selected lives in a virtual disk", () => {
    const s = shrinkSuggestion(vscans, new Set(["npm:cache"]), false);
    expect(s).toEqual({ bytes: 0, compactItems: [] });
  });
});
