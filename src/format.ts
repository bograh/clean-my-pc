const UNITS = ["B", "KB", "MB", "GB", "TB"];

export function formatBytes(n: number): string {
  if (n < 1024) return `${Math.max(0, Math.round(n))} B`;
  let value = n;
  let unit = 0;
  while (value >= 1024 && unit < UNITS.length - 1) {
    value /= 1024;
    unit++;
  }
  return `${value.toFixed(1)} ${UNITS[unit]}`;
}

export function formatAge(ms: number | null, now: number = Date.now()): string {
  if (ms === null) return "—";
  const days = Math.floor((now - ms) / 86_400_000);
  if (days < 1) return "today";
  if (days < 365) return days === 1 ? "1 day ago" : `${days} days ago`;
  const years = Math.floor(days / 365);
  return years === 1 ? "1 year ago" : `${years} years ago`;
}
