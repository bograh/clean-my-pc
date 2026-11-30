import { describe, expect, it } from "vitest";
import type { CleanSummary } from "./api";
import { compactRan, hostFreed, measuredGain } from "./summary";

const base: CleanSummary = { reports: [], totalFreed: 1000, dryRun: false, logPath: null, finishedAtMs: 0 };

describe("summary helpers", () => {
  it("host freed excludes space inside virtual disks", () => {
    expect(hostFreed({ ...base, virtualDiskFreed: 700 })).toBe(300);
  });

  it("older saved summaries without the split count everything", () => {
    expect(hostFreed(base)).toBe(1000);
  });

  it("detects a compaction and reports the measured gain", () => {
    const s: CleanSummary = {
      ...base,
      reports: [{ cleanerId: "wsl-compact", bytesFreed: 5, itemsCleaned: 1, skipped: 0, errors: [] }],
      freeSpace: { drive: "C:", before: 100, after: 40 },
    };
    expect(compactRan(s)).toBe(true);
    expect(compactRan(base)).toBe(false);
    expect(measuredGain(s)).toBe(-60);
    expect(measuredGain(base)).toBeNull();
  });
});
