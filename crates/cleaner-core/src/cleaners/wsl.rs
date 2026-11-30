use crate::cleaner::{Cleaner, Ctx};
use crate::command::{CommandRunner, DEFAULT_TIMEOUT};
use crate::elevated::ElevatedAction;
use crate::env::Env;
use crate::model::{Availability, Category, CleanReport, Item, Risk, DOCKER_DISK, VIRTUAL_DISK};
use serde::Deserialize;
use std::path::PathBuf;
use std::time::Duration;

const LIST_DISTROS_PS: &str = r"ConvertTo-Json -Compress -InputObject @(Get-ChildItem 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Lxss' -ErrorAction SilentlyContinue | ForEach-Object { Get-ItemProperty $_.PSPath } | Select-Object DistributionName,BasePath,VhdFileName)";

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Distro {
    #[serde(rename = "DistributionName")]
    pub name: String,
    #[serde(rename = "BasePath")]
    pub base_path: String,
    #[serde(rename = "VhdFileName", default)]
    pub vhd_file_name: Option<String>,
}

impl Distro {
    pub fn vhd_path(&self) -> PathBuf {
        let base = self.base_path.strip_prefix(r"\\?\").unwrap_or(&self.base_path);
        PathBuf::from(base).join(self.vhd_file_name.as_deref().unwrap_or("ext4.vhdx"))
    }
    pub fn is_docker(&self) -> bool {
        self.name.starts_with("docker-desktop")
    }
}

pub fn list_distros(ctx: &Ctx) -> Result<Vec<Distro>, String> {
    let out = ctx.powershell_cached(LIST_DISTROS_PS).map_err(|e| e.to_string())?;
    let text = out.stdout.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(text).map_err(|e| format!("could not read WSL distro list: {e}"))
}

pub fn docker_data_vhd(env: &Env) -> PathBuf {
    env.local_app_data.join("Docker").join("wsl").join("disk").join("docker_data.vhdx")
}

pub fn default_home(runner: &dyn CommandRunner) -> Option<PathBuf> {
    let out = runner.run("wsl", &["-e", "sh", "-c", "echo $WSL_DISTRO_NAME:$HOME"], Duration::from_secs(60)).ok()?;
    if !out.success() {
        return None;
    }
    let (distro, home) = out.stdout.trim().split_once(':')?;
    if distro.is_empty() || !home.starts_with('/') {
        return None;
    }
    Some(PathBuf::from(format!(r"\\wsl.localhost\{distro}{}", home.replace('/', r"\"))))
}

const TMP_PRUNE: &str = r"\( -name '.*-unix' -o -name 'systemd-private-*' -o -name 'tmux-*' -o -name 'ssh-*' -o -name 'snap-private-tmp' -o -name 'wsl*' \) -prune";

fn tmp_minutes(ctx: &Ctx) -> u64 {
    ctx.settings.temp_min_age_hours.max(1) * 60
}

/// Sizes (one per line) of the files the sweep would delete.
fn tmp_scan_script(ctx: &Ctx) -> String {
    format!("find /tmp -mindepth 1 {TMP_PRUNE} -o -type f -mmin +{} -printf '%s\\n' 2>/dev/null", tmp_minutes(ctx))
}

/// Per-file sweep that skips live entries; `-delete` is avoided because it disables `-prune`.
fn tmp_clean_script(ctx: &Ctx) -> String {
    let n = tmp_minutes(ctx);
    format!("find /tmp -mindepth 1 {TMP_PRUNE} -o -type f -mmin +{n} -exec rm -f {{}} + ; find /tmp -mindepth 1 {TMP_PRUNE} -o -type d -empty -mmin +{n} -exec rmdir {{}} + 2>/dev/null; true")
}

struct Target {
    key: &'static str,
    label: String,
    risk: Risk,
    /// Runs as root (the size command always runs as the default user).
    as_root: bool,
    /// Shell that prints byte counts, one number at the start of each line (`du -sb`, `find -printf '%s\n'`).
    size: String,
    clean: String,
}

/// Sum of the files in `dir` that have no other hard link: what deleting `dir` actually frees.
/// pnpm and bun hardlink their stores into node_modules, so `du` would overstate the gain.
fn unlinked(dir: &str) -> String {
    format!("find {dir} -type f -links 1 -printf '%s\\n'")
}

fn du(paths: &str) -> String {
    format!("du -sb {paths}")
}

/// Old VS Code / Cursor server builds: every build directory but the most recently used one.
const OLD_EDITOR_SERVERS: &str = "for d in ./.vscode-server/bin ./.vscode-server/cli/servers ./.cursor-server/bin ./.cursor-server/cli/servers; do [ -d $d ] && ls -1dt $d/*/ 2>/dev/null | tail -n +2; done";
const EDITOR_CACHES: &str = "./.vscode-server/data/CachedExtensionVSIXs ./.vscode-server/data/logs ./.cursor-server/data/CachedExtensionVSIXs ./.cursor-server/data/logs";
const ROTATED_LOGS: &str = r"find /var/log -type f \( -name '*.gz' -o -name '*.[0-9]' -o -name '*.old' \)";

fn targets(ctx: &Ctx) -> Vec<Target> {
    let t = |key, label: &str, risk, as_root, size: String, clean: &str| Target { key, label: label.to_string(), risk, as_root, size, clean: clean.to_string() };
    vec![
        t("npm", "npm cache", Risk::Safe, false, du("./.npm/_cacache"), "cd ~ && rm -rf ./.npm/_cacache"),
        t("cargo-cache", "Cargo registry cache", Risk::Safe, false, du("./.cargo/registry/cache"), "cd ~ && rm -rf ./.cargo/registry/cache"),
        t("cargo-src", "Cargo registry sources", Risk::Safe, false, du("./.cargo/registry/src"), "cd ~ && rm -rf ./.cargo/registry/src"),
        // Module cache files are read-only; they must be made writable before they can be removed.
        t("go-mod", "Go module cache", Risk::Review, false, du("./go/pkg/mod"), "cd ~ && chmod -R u+w ./go/pkg/mod && rm -rf ./go/pkg/mod"),
        t("pnpm-store", "pnpm store (files not used by any node_modules)", Risk::Safe, false, unlinked("./.local/share/pnpm/store"), "cd ~ && rm -rf ./.local/share/pnpm/store"),
        t("bun", "bun install cache (files not used by any node_modules)", Risk::Safe, false, unlinked("./.bun/install/cache"), "cd ~ && rm -rf ./.bun/install/cache"),
        t("yarn-berry", "Yarn cache", Risk::Safe, false, du("./.yarn/berry/cache"), "cd ~ && rm -rf ./.yarn/berry/cache"),
        t("maven", "Maven local repository", Risk::Review, false, du("./.m2/repository"), "cd ~ && rm -rf ./.m2/repository"),
        t("gradle", "Gradle caches", Risk::Review, false, du("./.gradle/caches"), "cd ~ && rm -rf ./.gradle/caches"),
        t("editor-caches", "VS Code / Cursor server logs and extension downloads", Risk::Safe, false, du(EDITOR_CACHES), &format!("cd ~ && rm -rf {EDITOR_CACHES}")),
        t(
            "editor-old",
            "Old VS Code / Cursor server builds (newest kept)",
            Risk::Review,
            false,
            format!("{OLD_EDITOR_SERVERS} | while read -r p; do du -sb $p; done"),
            &format!("cd ~ && {OLD_EDITOR_SERVERS} | while read -r p; do rm -rf $p; done"),
        ),
        t("cache", "~/.cache (application caches)", Risk::Review, false, du("./.cache"), "cd ~ && rm -rf ./.cache"),
        t("apt", "apt package downloads", Risk::Review, true, du("/var/cache/apt/archives"), "apt-get clean"),
        t(
            "logs",
            "System logs: journal older than 7 days and rotated log files",
            Risk::Safe,
            true,
            format!("find /var/log/journal -type f -name '*@*.journal*' -mtime +7 -printf '%s\\n'; {ROTATED_LOGS} -printf '%s\\n'"),
            &format!("(command -v journalctl >/dev/null && journalctl --vacuum-time=7d >/dev/null 2>&1); {ROTATED_LOGS} -delete; true"),
        ),
        Target {
            key: "tmp",
            label: format!("/tmp entries older than {}h", ctx.settings.temp_min_age_hours),
            risk: Risk::Safe,
            as_root: true,
            size: tmp_scan_script(ctx),
            clean: tmp_clean_script(ctx),
        },
    ]
}

/// One output line per target: `<key> <bytes>`.
fn size_line(t: &Target) -> String {
    format!("echo {} $( {{ {}; }} 2>/dev/null | awk '{{s+=$1}} END {{print s+0}}' )", t.key, t.size)
}

/// `marker` (a no-op `:` command) tells scan and re-measure calls apart in logs and tests.
fn size_script<'a>(marker: &str, targets: impl IntoIterator<Item = &'a Target>) -> String {
    let lines: Vec<String> = targets.into_iter().map(size_line).collect();
    format!(": {marker}; cd ~; {}", lines.join("; "))
}

fn parse_sizes(stdout: &str) -> Vec<(String, u64)> {
    stdout
        .lines()
        .filter_map(|l| l.trim().split_once(' '))
        .filter_map(|(k, v)| Some((k.to_string(), v.trim().parse().ok()?)))
        .collect()
}

/// Bytes `target` still holds in `distro`, or None if that could not be measured.
fn remeasure(ctx: &Ctx, distro: &str, target: &Target) -> Option<u64> {
    let script = size_script(&format!("recheck {}", target.key), [target]);
    let out = ctx.runner.run("wsl", &wsl_args(distro, false, &script), DEFAULT_TIMEOUT).ok()?;
    parse_sizes(&out.stdout).into_iter().find(|(k, _)| k == target.key).map(|(_, v)| v)
}

/// First lines of a command's error output; `rm -rf` can print one line per file it could not remove.
fn short_error(text: &str) -> String {
    const MAX: usize = 3;
    let lines: Vec<&str> = text.trim().lines().collect();
    if lines.len() <= MAX {
        return lines.join("\n");
    }
    format!("{}\n…and {} more lines", lines[..MAX].join("\n"), lines.len() - MAX)
}

fn wsl_args<'a>(distro: &'a str, as_root: bool, script: &'a str) -> Vec<&'a str> {
    let mut args = vec!["-d", distro];
    if as_root {
        args.extend(["-u", "root"]);
    }
    args.extend(["-e", "sh", "-c", script]);
    args
}

fn user_distros(ctx: &Ctx) -> Result<Vec<Distro>, String> {
    Ok(list_distros(ctx)?.into_iter().filter(|d| !d.is_docker()).collect())
}

pub struct WslCachesCleaner;
pub struct WslCompactCleaner;

impl Cleaner for WslCachesCleaner {
    fn id(&self) -> &'static str {
        "wsl-caches"
    }
    fn name(&self) -> &'static str {
        "Caches inside WSL distros"
    }
    fn category(&self) -> Category {
        Category::Wsl
    }
    fn warning(&self) -> Option<&'static str> {
        Some("Space freed inside WSL returns to Windows only after its virtual disk is shrunk.")
    }
    fn detect(&self, ctx: &Ctx) -> Availability {
        if !ctx.runner.exists("wsl") {
            return Availability::NotInstalled;
        }
        match user_distros(ctx) {
            Ok(d) if !d.is_empty() => Availability::Available,
            Ok(_) => Availability::NotInstalled,
            Err(e) => Availability::Unavailable(e),
        }
    }
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        let targets = targets(ctx);
        let script = size_script("scan", &targets);
        let mut items = Vec::new();
        for distro in user_distros(ctx)? {
            let name = distro.name.as_str();
            // Some size commands exit non-zero when a path is missing; stdout is still valid.
            let out = ctx.run_cached("wsl", &wsl_args(name, false, &script)).map_err(|e| e.to_string())?;
            let sizes = parse_sizes(&out.stdout);
            for t in &targets {
                let Some((_, size)) = sizes.iter().find(|(k, _)| k == t.key) else { continue };
                if *size == 0 {
                    continue;
                }
                items.push(
                    Item::new(self.id(), &format!("{name}:{}", t.key), format!("{name} — {}", t.label), *size, t.risk)
                        .with_meta("distro", name)
                        .with_meta("target", t.key)
                        .in_virtual_disk(name),
                );
            }
        }
        Ok(items)
    }

    fn clean(&self, ctx: &Ctx, items: &[Item]) -> CleanReport {
        let mut report = CleanReport::new(self.id());
        if items.is_empty() {
            return report;
        }
        let targets = targets(ctx);
        for item in items {
            let (Some(distro), Some(key)) = (item.meta("distro"), item.meta("target")) else {
                report.skipped += 1;
                report.errors.push(format!("{}: missing distro or target", item.label));
                continue;
            };
            let Some(target) = targets.iter().find(|t| t.key == key) else {
                report.skipped += 1;
                report.errors.push(format!("{}: unknown target {key}", item.label));
                continue;
            };
            let outcome = ctx.run_destructive("wsl", &wsl_args(distro, target.as_root, &target.clean), DEFAULT_TIMEOUT);
            if ctx.dry_run {
                report.bytes_freed += item.size_bytes;
                report.items_cleaned += 1;
                continue;
            }
            let ok = matches!(&outcome, Ok(out) if out.success());
            // Measure what is left: a command can fail half way (one locked file in ~/.cache) after
            // freeing most of the space, or succeed while freeing less than scanned.
            let freed = match remeasure(ctx, distro, target) {
                Some(after) => item.size_bytes.saturating_sub(after),
                None if ok => item.size_bytes,
                None => 0,
            };
            report.bytes_freed += freed;
            match outcome {
                Ok(_) if ok => report.items_cleaned += 1,
                Ok(out) => {
                    if freed > 0 { report.items_cleaned += 1 } else { report.skipped += 1 }
                    report.errors.push(format!("{}: {}", item.label, short_error(&out.stderr)));
                }
                Err(e) => {
                    if freed > 0 { report.items_cleaned += 1 } else { report.skipped += 1 }
                    report.errors.push(format!("{}: {e}", item.label));
                }
            }
        }
        report
    }
}

impl Cleaner for WslCompactCleaner {
    fn id(&self) -> &'static str {
        "wsl-compact"
    }
    fn name(&self) -> &'static str {
        "Shrink WSL & Docker virtual disks"
    }
    fn category(&self) -> Category {
        Category::Wsl
    }
    fn warning(&self) -> Option<&'static str> {
        Some("Shuts down all WSL distros and Docker Desktop's engine, then compacts their virtual disks. This can take several minutes and Docker Desktop may need restarting.")
    }
    fn run_last(&self) -> bool {
        true
    }
    fn detect(&self, ctx: &Ctx) -> Availability {
        if ctx.runner.exists("wsl") {
            Availability::Available
        } else {
            Availability::NotInstalled
        }
    }
    fn scan(&self, ctx: &Ctx) -> Result<Vec<Item>, String> {
        // (label, path, virtual disk key matching the items stored in it)
        let mut disks: Vec<(String, PathBuf, String)> = list_distros(ctx)?
            .into_iter()
            .map(|d| {
                let key = if d.name.starts_with("docker-desktop-data") { DOCKER_DISK.to_string() } else { d.name.clone() };
                (d.name.clone(), d.vhd_path(), key)
            })
            .collect();
        disks.push(("Docker Desktop data".to_string(), docker_data_vhd(&ctx.env), DOCKER_DISK.to_string()));
        // Several distros can share one BasePath/disk; list each file once. Compare resolved paths
        // (falling back to the spelling), case-insensitively as Windows paths are.
        let mut seen = std::collections::HashSet::new();
        disks.retain(|(_, path, _)| {
            let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
            seen.insert(key.to_string_lossy().to_lowercase())
        });
        Ok(disks
            .into_iter()
            .filter_map(|(name, path, key)| {
                let size = std::fs::metadata(&path).ok()?.len();
                let label = format!("{name} virtual disk ({:.1} GB on disk)", size as f64 / 1e9);
                Some(
                    Item::new(self.id(), &path.to_string_lossy(), label, 0, Risk::Review)
                        .with_path(&path)
                        .with_meta("fileSize", size.to_string())
                        .with_meta(VIRTUAL_DISK, key)
                        .admin(),
                )
            })
            .collect())
    }
    fn clean(&self, _ctx: &Ctx, items: &[Item]) -> CleanReport {
        let mut r = CleanReport::new(self.id());
        if items.is_empty() {
            return r;
        }
        r.skipped = items.len();
        r.errors.push("requires administrator permission".into());
        r
    }
    fn elevated_actions(&self, _ctx: &Ctx, items: &[Item]) -> Vec<ElevatedAction> {
        items.iter().filter_map(|i| i.path.clone()).map(|path| ElevatedAction::CompactVhd { path }).collect()
    }
}

pub fn all() -> Vec<Box<dyn Cleaner>> {
    vec![Box::new(WslCachesCleaner), Box::new(WslCompactCleaner)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{ctx, materialize, write_file, FakeRunner};
    use std::path::Path;
    use std::sync::Arc;

    const LXSS: &str = r#"[{"DistributionName":"Ubuntu","BasePath":"C:\\Users\\me\\AppData\\Local\\Packages\\Ubuntu\\LocalState","VhdFileName":"ext4.vhdx"},{"DistributionName":"docker-desktop","BasePath":"\\\\?\\C:\\Users\\me\\AppData\\Local\\Docker\\wsl\\main","VhdFileName":"ext4.vhdx"}]"#;

    fn base_runner() -> FakeRunner {
        FakeRunner::new().installed(&["wsl", "powershell"]).on("Lxss", 0, LXSS)
    }

    fn env() -> Env {
        Env::rooted(Path::new("/x"))
    }

    #[test]
    fn parses_distros_and_strips_verbatim_prefix() {
        let c = ctx(env(), base_runner());
        let d = list_distros(&c).unwrap();
        assert_eq!(d.len(), 2);
        assert!(!d[0].is_docker() && d[1].is_docker());
        assert_eq!(d[1].vhd_path(), PathBuf::from(r"C:\Users\me\AppData\Local\Docker\wsl\main").join("ext4.vhdx"));
    }

    #[test]
    fn empty_output_means_no_distros() {
        let r = FakeRunner::new().installed(&["powershell"]).on("Lxss", 0, "");
        assert!(list_distros(&ctx(env(), r)).unwrap().is_empty());
    }

    #[test]
    fn default_home_builds_unc_path() {
        let r = FakeRunner::new().installed(&["wsl"]).on("WSL_DISTRO_NAME", 0, "Ubuntu:/home/bograh\n");
        assert_eq!(default_home(&r), Some(PathBuf::from(r"\\wsl.localhost\Ubuntu\home\bograh")));
        let bad = FakeRunner::new().installed(&["wsl"]).on("WSL_DISTRO_NAME", 1, "");
        assert_eq!(default_home(&bad), None);
    }

    #[test]
    fn scans_caches_per_user_distro() {
        let r = base_runner().on("-d Ubuntu -e sh -c : scan;", 1, "npm 1000\ncache 500\ngo-mod 0\napt 300\ntmp 30\ngarbage\n");
        let items = WslCachesCleaner.scan(&ctx(env(), r)).unwrap();
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["wsl-caches:Ubuntu:npm", "wsl-caches:Ubuntu:cache", "wsl-caches:Ubuntu:apt", "wsl-caches:Ubuntu:tmp"]);
        assert_eq!(items[0].size_bytes, 1000);
        assert_eq!(items[3].size_bytes, 30);
        assert_eq!(items[2].risk, Risk::Review);
        assert_eq!(items[0].meta("distro"), Some("Ubuntu"));
        assert!(items.iter().all(|i| i.virtual_disk() == Some("Ubuntu")));
    }

    #[test]
    fn hardlinked_stores_are_sized_by_unlinked_files_only() {
        let c = ctx(env(), base_runner());
        let all = targets(&c);
        for key in ["pnpm-store", "bun"] {
            let t = all.iter().find(|t| t.key == key).unwrap();
            assert!(t.size.contains("-links 1"), "{key}: {}", t.size);
        }
    }

    #[test]
    fn clean_runs_target_commands_with_root_where_needed_and_remeasures() {
        let r = Arc::new(base_runner().on(": scan;", 0, "npm 1000\napt 300\ntmp 5\n").on(": recheck", 0, ""));
        let c = ctx(env(), r.clone());
        let items = WslCachesCleaner.scan(&c).unwrap();
        let report = WslCachesCleaner.clean(&c, &items);
        // Re-measure printed nothing usable: successful commands count their scanned size.
        assert_eq!(report.bytes_freed, 1305);
        let calls = r.calls();
        assert!(calls.contains(&"wsl -d Ubuntu -e sh -c cd ~ && rm -rf ./.npm/_cacache".to_string()));
        assert!(calls.contains(&"wsl -d Ubuntu -u root -e sh -c apt-get clean".to_string()));
        let prune = r"\( -name '.*-unix' -o -name 'systemd-private-*' -o -name 'tmux-*' -o -name 'ssh-*' -o -name 'snap-private-tmp' -o -name 'wsl*' \) -prune";
        let expected_tmp = format!("wsl -d Ubuntu -u root -e sh -c find /tmp -mindepth 1 {prune} -o -type f -mmin +1440 -exec rm -f {{}} + ; find /tmp -mindepth 1 {prune} -o -type d -empty -mmin +1440 -exec rmdir {{}} + 2>/dev/null; true");
        assert!(calls.contains(&expected_tmp));
        assert_eq!(calls.iter().filter(|c| c.contains(": recheck")).count(), 3);
    }

    #[test]
    fn freed_bytes_come_from_remeasuring() {
        let r = base_runner().on(": scan;", 0, "npm 1000\n").on(": recheck npm", 0, "npm 400\n");
        let c = ctx(env(), r);
        let items = WslCachesCleaner.scan(&c).unwrap();
        let report = WslCachesCleaner.clean(&c, &items);
        assert_eq!((report.bytes_freed, report.items_cleaned), (600, 1));
    }

    #[test]
    fn partly_failed_command_counts_what_it_freed_and_keeps_a_short_error() {
        let stderr: String = (0..10).map(|i| format!("rm: cannot remove 'f{i}': Permission denied\n")).collect();
        let r = base_runner().on(": scan;", 0, "cache 1000\n").on(": recheck cache", 0, "cache 100\n").on_stderr("rm -rf ./.cache", 1, &stderr);
        let c = ctx(env(), r);
        let items = WslCachesCleaner.scan(&c).unwrap();
        let report = WslCachesCleaner.clean(&c, &items);
        assert_eq!((report.bytes_freed, report.items_cleaned, report.skipped), (900, 1, 0));
        assert_eq!(report.errors.len(), 1);
        assert!(report.errors[0].ends_with("…and 7 more lines"), "{}", report.errors[0]);
    }

    #[test]
    fn dry_run_counts_scanned_size_without_remeasuring() {
        let r = Arc::new(base_runner().on(": scan;", 0, "npm 1000\n"));
        let c = crate::testing::ctx_with(env(), r.clone(), crate::settings::Settings { dry_run: true, ..Default::default() });
        let items = WslCachesCleaner.scan(&c).unwrap();
        let report = WslCachesCleaner.clean(&c, &items);
        assert_eq!(report.bytes_freed, 1000);
        assert!(r.calls().iter().all(|c| !c.contains("recheck")));
    }

    /// Runs the real scan script with `sh` against a fake home (Linux only).
    #[cfg(unix)]
    #[test]
    fn size_script_runs_in_a_real_shell() {
        let home = tempfile::tempdir().unwrap();
        write_file(&home.path().join(".npm/_cacache/a"), 100);
        write_file(&home.path().join(".local/share/pnpm/store/v10/a"), 50);
        write_file(&home.path().join(".local/share/pnpm/store/v10/b"), 70);
        std::fs::hard_link(home.path().join(".local/share/pnpm/store/v10/b"), home.path().join("linked")).unwrap();
        write_file(&home.path().join(".vscode-server/bin/old/node"), 30);
        std::thread::sleep(std::time::Duration::from_millis(20));
        write_file(&home.path().join(".vscode-server/bin/new/node"), 100_000);
        let c = ctx(env(), base_runner());
        let script = size_script("scan", &targets(&c));
        let out = std::process::Command::new("sh").arg("-c").arg(&script).env("HOME", home.path()).output().unwrap();
        let sizes = parse_sizes(&String::from_utf8_lossy(&out.stdout));
        let get = |k: &str| sizes.iter().find(|(key, _)| key == k).map(|(_, v)| *v);
        assert_eq!(get("pnpm-store"), Some(50), "{sizes:?}");
        assert_eq!(get("go-mod"), Some(0));
        assert!(get("npm").unwrap() >= 100);
        // Only the older server build counts (du also counts directory entries, hence the range).
        let old = get("editor-old").unwrap();
        assert!((30..50_000).contains(&old), "{old}");
        assert_eq!(sizes.len(), targets(&c).len());
    }

    #[test]
    fn clean_empty_is_noop_and_missing_meta_is_skipped_with_error() {
        let r = Arc::new(base_runner());
        let c = ctx(env(), r.clone());
        let empty = WslCachesCleaner.clean(&c, &[]);
        assert!(empty.errors.is_empty() && empty.skipped == 0);
        assert!(WslCompactCleaner.clean(&c, &[]).errors.is_empty());
        let bare = Item::new("wsl-caches", "x", "bare", 10, Risk::Safe);
        let report = WslCachesCleaner.clean(&c, &[bare]);
        assert_eq!(report.skipped, 1);
        assert_eq!(report.errors.len(), 1);
        assert!(r.calls().is_empty());
    }

    #[test]
    fn compact_lists_existing_vhds_including_docker_data() {
        let d = tempfile::tempdir().unwrap();
        let env = materialize(&std::fs::canonicalize(d.path()).unwrap());
        let distro_dir = env.local_app_data.join("Packages/Ubuntu/LocalState");
        write_file(&distro_dir.join("ext4.vhdx"), 2048);
        write_file(&docker_data_vhd(&env), 4096);
        let lxss = format!(r#"[{{"DistributionName":"Ubuntu","BasePath":{},"VhdFileName":"ext4.vhdx"}}]"#, serde_json::to_string(&distro_dir.display().to_string()).unwrap());
        let r = FakeRunner::new().installed(&["wsl", "powershell"]).on("Lxss", 0, &lxss);
        let c = ctx(env.clone(), r);
        let items = WslCompactCleaner.scan(&c).unwrap();
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|i| i.requires_admin && i.size_bytes == 0));
        assert_eq!(items[0].meta("fileSize"), Some("2048"));
        let actions = WslCompactCleaner.elevated_actions(&c, &items);
        assert_eq!(actions[1], ElevatedAction::CompactVhd { path: docker_data_vhd(&env) });
    }

    #[test]
    fn compact_dedupes_shared_vhd_paths() {
        let d = tempfile::tempdir().unwrap();
        let env = materialize(&std::fs::canonicalize(d.path()).unwrap());
        let distro_dir = env.local_app_data.join("Packages/Ubuntu/LocalState");
        write_file(&distro_dir.join("ext4.vhdx"), 2048);
        let entry = |name: &str, base: String| format!(r#"{{"DistributionName":"{name}","BasePath":{base},"VhdFileName":"ext4.vhdx"}}"#);
        let base = serde_json::to_string(&distro_dir.display().to_string()).unwrap();
        let lxss = format!("[{},{}]", entry("Ubuntu", base.clone()), entry("Ubuntu-copy", base));
        let r = FakeRunner::new().installed(&["wsl", "powershell"]).on("Lxss", 0, &lxss);
        let items = WslCompactCleaner.scan(&ctx(env, r)).unwrap();
        assert_eq!(items.len(), 1);
    }

    #[test]
    fn compact_dedupes_equivalent_spellings_of_one_disk() {
        let d = tempfile::tempdir().unwrap();
        let env = materialize(&std::fs::canonicalize(d.path()).unwrap());
        let distro_dir = env.local_app_data.join("Packages/Ubuntu/LocalState");
        write_file(&distro_dir.join("ext4.vhdx"), 2048);
        let entry = |name: &str, base: &Path| {
            format!(r#"{{"DistributionName":"{name}","BasePath":{},"VhdFileName":"ext4.vhdx"}}"#, serde_json::to_string(&base.display().to_string()).unwrap())
        };
        let alias = distro_dir.join("..").join("LocalState");
        let lxss = format!("[{},{}]", entry("Ubuntu", &distro_dir), entry("Ubuntu-alias", &alias));
        let r = FakeRunner::new().installed(&["wsl", "powershell"]).on("Lxss", 0, &lxss);
        let items = WslCompactCleaner.scan(&ctx(env, r)).unwrap();
        assert_eq!(items.len(), 1);
    }

    #[test]
    fn docker_desktop_distros_are_not_scanned() {
        let r = Arc::new(base_runner().on(": scan;", 0, "npm 1000\n"));
        let items = WslCachesCleaner.scan(&ctx(env(), r.clone())).unwrap();
        assert!(items.iter().all(|i| i.meta("distro") == Some("Ubuntu")));
        assert!(r.calls().iter().all(|c| !c.contains("docker-desktop")));
    }

    #[test]
    fn failed_command_that_freed_nothing_counts_as_skipped_with_error() {
        let r = Arc::new(base_runner().on(": scan;", 0, "npm 1000\n").on(": recheck", 0, "npm 1000\n").on("rm -rf", 1, ""));
        let c = ctx(env(), r);
        let items = WslCachesCleaner.scan(&c).unwrap();
        let report = WslCachesCleaner.clean(&c, &items);
        assert_eq!((report.skipped, report.items_cleaned, report.bytes_freed), (1, 0, 0));
        assert_eq!(report.errors.len(), 1);
    }
}
