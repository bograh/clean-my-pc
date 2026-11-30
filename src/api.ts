import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Risk = "safe" | "review" | "dangerous";
export type Category = "devCaches" | "docker" | "staleProjects" | "windows" | "wsl";
export type Availability =
  | { state: "available" }
  | { state: "notInstalled" }
  | { state: "unavailable"; reason: string };

export interface Item {
  id: string;
  cleanerId: string;
  label: string;
  path: string | null;
  sizeBytes: number;
  lastModifiedMs: number | null;
  risk: Risk;
  requiresAdmin: boolean;
  meta: Record<string, string>;
}

export interface CleanerInfo {
  id: string;
  name: string;
  category: Category;
  warning: string | null;
}

export interface CleanerScan {
  info: CleanerInfo;
  availability: Availability;
  items: Item[];
  error: string | null;
}

export type ScanEvent =
  | { type: "started"; cleanerId: string }
  | { type: "finished"; scan: CleanerScan };

export interface CleanReport {
  cleanerId: string;
  bytesFreed: number;
  itemsCleaned: number;
  skipped: number;
  errors: string[];
}

export type CleanEvent =
  | { type: "started"; cleanerId: string }
  | { type: "elevating"; count: number }
  | { type: "finished"; report: CleanReport };

/** `clean` may append a report with this cleanerId carrying app-level notes in `errors`. */
export const APP_REPORT_ID = "app";

export interface CleanSummary {
  reports: CleanReport[];
  totalFreed: number;
  dryRun: boolean;
  logPath: string | null;
  finishedAtMs: number;
}

export interface Settings {
  scanRoots: string[];
  staleDays: number;
  tempMinAgeHours: number;
  excludedPaths: string[];
  disabledCleaners: string[];
  showAdvanced: boolean;
  dryRun: boolean;
}

/** `warning` is set once when settings.json was unreadable and reset to defaults. */
export interface SettingsResponse {
  /** As stored; `scanRoots` is empty when the defaults are in use. */
  settings: Settings;
  defaultScanRoots: string[];
  warning: string | null;
}

export interface Drive {
  deviceId: string;
  size: number;
  freeSpace: number;
}

export const getSettings = () => invoke<SettingsResponse>("get_settings");
export const saveSettings = (settings: Settings) => invoke<string[]>("save_settings", { settings });
export const listCleaners = () => invoke<CleanerInfo[]>("list_cleaners");
export const scan = () => invoke<CleanerScan[]>("scan");
export const cancelScan = () => invoke<void>("cancel_scan");
export const clean = (itemIds: string[]) => invoke<CleanSummary>("clean", { itemIds });
export const diskInfo = () => invoke<Drive[]>("disk_info");
export const lastSummary = () => invoke<CleanSummary | null>("last_summary");
export const revealLog = (path: string) => invoke<void>("reveal_log", { path });

export const onScanEvent = (cb: (e: ScanEvent) => void): Promise<UnlistenFn> =>
  listen<ScanEvent>("scan-event", (e) => cb(e.payload));
export const onCleanEvent = (cb: (e: CleanEvent) => void): Promise<UnlistenFn> =>
  listen<CleanEvent>("clean-event", (e) => cb(e.payload));
