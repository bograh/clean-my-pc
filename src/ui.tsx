import type { ReactNode } from "react";
import type { Category, Item, Risk } from "./api";
import { Icon, type IconName } from "./icons";

export const RISK_LABEL: Record<Risk, string> = { safe: "Safe", review: "Review", dangerous: "Dangerous" };

export const CATEGORY_ICON: Record<Category, IconName> = {
  devCaches: "package",
  docker: "container",
  staleProjects: "folder",
  windows: "monitor",
  wsl: "terminal",
  apps: "globe",
};

export const CATEGORY_BLURB: Record<Category, string> = {
  devCaches: "Package caches (npm, pnpm, pip, Go, Cargo, Maven, Gradle, NuGet) and editor/IDE caches that rebuild on demand.",
  docker: "Build cache, unused images, stopped containers and volumes.",
  staleProjects: "node_modules, target and other build folders in projects you haven't touched.",
  windows: "Temp files, crash dumps, update leftovers and the Recycle Bin.",
  wsl: "Caches inside your distros, plus compacting virtual disks that never shrink.",
  apps: "Browser, Teams, Slack and Discord caches that apps re-download on demand.",
};

export function RiskBadge({ item }: { item: Item }) {
  return (
    <>
      <span className={`badge ${item.risk}`}>{RISK_LABEL[item.risk]}</span>
      {item.requiresAdmin && (
        <span className="badge admin" title="Needs administrator permission">
          <Icon name="lock" size={11} />
          Admin
        </span>
      )}
    </>
  );
}

export function Callout({
  tone = "warn",
  icon = "warning",
  children,
}: {
  tone?: "warn" | "error" | "info";
  icon?: IconName;
  children: ReactNode;
}) {
  return (
    <div className={`callout ${tone}`} role={tone === "error" ? "alert" : undefined}>
      <Icon name={icon} size={15} />
      <div>{children}</div>
    </div>
  );
}

export function Meter({ value, tone }: { value: number; tone?: "danger" | "muted" }) {
  const pct = Math.max(0, Math.min(100, value));
  return (
    <div className="meter" role="presentation">
      <div className={`meter-fill ${tone ?? ""}`} style={{ width: `${pct}%` }} />
    </div>
  );
}

export function Spinner() {
  return <span className="spinner" aria-label="In progress" />;
}

export function PageHead({ title, sub, actions }: { title: string; sub?: ReactNode; actions?: ReactNode }) {
  return (
    <div className="page-head">
      <div>
        <h1>{title}</h1>
        {sub && <p className="muted">{sub}</p>}
      </div>
      {actions && <div className="page-actions">{actions}</div>}
    </div>
  );
}
