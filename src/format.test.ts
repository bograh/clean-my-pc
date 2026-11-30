import { describe, expect, it } from "vitest";
import { formatAge, formatBytes } from "./format";

describe("formatBytes", () => {
  it("uses binary units with one decimal above KB", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(1536)).toBe("1.5 KB");
    expect(formatBytes(5 * 1024 ** 3)).toBe("5.0 GB");
    expect(formatBytes(2.25 * 1024 ** 4)).toBe("2.3 TB");
  });
});

describe("formatAge", () => {
  const now = Date.UTC(2026, 10, 29);
  it("describes elapsed time", () => {
    expect(formatAge(null, now)).toBe("—");
    expect(formatAge(now - 30 * 60_000, now)).toBe("today");
    expect(formatAge(now - 86_400_000, now)).toBe("1 day ago");
    expect(formatAge(now - 45 * 86_400_000, now)).toBe("45 days ago");
    expect(formatAge(now - 400 * 86_400_000, now)).toBe("1 year ago");
  });
});
