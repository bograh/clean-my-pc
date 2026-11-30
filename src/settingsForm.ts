export const MAX_DAYS = 3650;

/** Split on newlines, trim, drop blanks and duplicates (order kept). */
export function parseLines(text: string): string[] {
  return [...new Set(text.split(/\r?\n/).map((l) => l.trim()).filter(Boolean))];
}

export const isAbsolutePath = (p: string) => /^[A-Za-z]:[\\/]/.test(p) || p.startsWith("\\\\");

/** An integer from 1 to 3650, or null. */
export function parseWholeNumber(text: string): number | null {
  const t = text.trim();
  if (!/^\d+$/.test(t)) return null;
  const n = Number(t);
  return n >= 1 && n <= MAX_DAYS ? n : null;
}

export interface FormInput {
  roots: string;
  excluded: string;
  staleDays: string;
  tempMinAgeHours: string;
}

export interface FormValues {
  scanRoots: string[];
  excludedPaths: string[];
  staleDays: number;
  tempMinAgeHours: number;
}

export type FormResult = { ok: true; value: FormValues } | { ok: false; error: string };

export function validateSettingsForm(input: FormInput): FormResult {
  const scanRoots = parseLines(input.roots);
  const excludedPaths = parseLines(input.excluded);
  const bad = [...scanRoots, ...excludedPaths].find((p) => !isAbsolutePath(p));
  if (bad) return { ok: false, error: `"${bad}" is not a full path. Use a path like C:\\Code or \\\\wsl.localhost\\Ubuntu\\home\\you.` };
  const staleDays = parseWholeNumber(input.staleDays);
  if (staleDays === null) return { ok: false, error: `Days of inactivity must be a whole number from 1 to ${MAX_DAYS}.` };
  const tempMinAgeHours = parseWholeNumber(input.tempMinAgeHours);
  if (tempMinAgeHours === null) return { ok: false, error: `Temporary file age must be a whole number of hours from 1 to ${MAX_DAYS}.` };
  return { ok: true, value: { scanRoots, excludedPaths, staleDays, tempMinAgeHours } };
}
