import { describe, expect, it } from "vitest";
import { isAbsolutePath, parseLines, parseWholeNumber, validateSettingsForm } from "./settingsForm";

describe("parseLines", () => {
  it("trims, drops blanks and dedupes", () => {
    expect(parseLines(" C:\\a \n\n C:\\b\nC:\\a\r\n")).toEqual(["C:\\a", "C:\\b"]);
  });
});

describe("isAbsolutePath", () => {
  it("accepts drive and UNC paths", () => {
    expect(isAbsolutePath("C:\\x")).toBe(true);
    expect(isAbsolutePath("d:/x")).toBe(true);
    expect(isAbsolutePath("\\\\wsl.localhost\\Ubuntu\\home")).toBe(true);
  });
  it("rejects relative paths", () => {
    expect(isAbsolutePath("foo\\bar")).toBe(false);
    expect(isAbsolutePath("C:")).toBe(false);
    expect(isAbsolutePath("/home/x")).toBe(false);
  });
});

describe("parseWholeNumber", () => {
  it("accepts integers 1..3650", () => {
    expect(parseWholeNumber("1")).toBe(1);
    expect(parseWholeNumber(" 3650 ")).toBe(3650);
  });
  it("rejects everything else", () => {
    for (const v of ["", "0", "3651", "1.5", "-2", "abc", "1e2"]) expect(parseWholeNumber(v)).toBeNull();
  });
});

describe("validateSettingsForm", () => {
  const ok = { roots: "C:\\Code", excluded: "", staleDays: "30", tempMinAgeHours: "24" };
  it("returns parsed values", () => {
    expect(validateSettingsForm(ok)).toEqual({
      ok: true,
      value: { scanRoots: ["C:\\Code"], excludedPaths: [], staleDays: 30, tempMinAgeHours: 24 },
    });
  });
  it("keeps empty roots empty", () => {
    const r = validateSettingsForm({ ...ok, roots: "" });
    expect(r.ok && r.value.scanRoots).toEqual([]);
  });
  it("reports a relative path", () => {
    const r = validateSettingsForm({ ...ok, excluded: "C:\\ok\nrelative" });
    expect(r.ok).toBe(false);
    expect(!r.ok && r.error).toContain("relative");
  });
  it("reports bad numbers", () => {
    const r = validateSettingsForm({ ...ok, staleDays: "0" });
    expect(r.ok).toBe(false);
  });
});
