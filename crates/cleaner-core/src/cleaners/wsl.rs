use crate::cleaner::{Cleaner, Ctx};
use crate::command::{CommandRunner, DEFAULT_TIMEOUT};
use crate::elevated::ElevatedAction;
use crate::env::Env;
use crate::model::{Availability, Category, CleanReport, Item, Risk};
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

struct Target {
    key: &'static str,
    label: &'static str,
    path: &'static str,
    risk: Risk,
    as_root: bool,
    clean: &'static str,
}

const TARGETS: &[Target] = &[
    Target { key: "npm", label: "npm cache", path: ".npm/_cacache", risk: Risk::Safe, as_root: false, clean: "cd ~ && rm -rf ./.npm/_cacache" },
    Target { key: "cargo-cache", label: "Cargo registry cache", path: ".cargo/registry/cache", risk: Risk::Safe, as_root: false, clean: "cd ~ && rm -rf ./.cargo/registry/cache" },
    Target { key: "cargo-src", label: "Cargo registry sources", path: ".cargo/registry/src", risk: Risk::Safe, as_root: false, clean: "cd ~ && rm -rf ./.cargo/registry/src" },
    Target { key: "cache", label: "~/.cache (application caches)", path: ".cache", risk: Risk::Review, as_root: false, clean: "cd ~ && rm -rf ./.cache" },
    Target { key: "apt", label: "apt package downloads", path: "/var/cache/apt/archives", risk: Risk::Review, as_root: true, clean: "apt-get clean" },
];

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
        let du_script = format!("cd ~ && du -sb {} 2>/dev/null", TARGETS.iter().map(|t| if t.path.starts_with('/') { t.path.to_string() } else { format!("./{}", t.path) }).collect::<Vec<_>>().join(" "));
        let tmp_script = tmp_scan_script(ctx);
        let mut items = Vec::new();
        for distro in user_distros(ctx)? {
            let name = distro.name.as_str();
            // du exits non-zero when some paths are missing; its stdout is still valid.
            let du = ctx.run_cached("wsl", &wsl_args(name, false, &du_script)).map_err(|e| e.to_string())?;
            let lines: Vec<(u64, &str)> = du
                .stdout
                .lines()
                .filter_map(|l| l.split_once('\t'))
                .filter_map(|(size, path)| Some((size.trim().parse().ok()?, path.trim())))
                .collect();
            for t in TARGETS {
                let suffix = format!("/{}", t.path.trim_start_matches('/'));
                let Some((size, _)) = lines.iter().find(|(_, p)| p.ends_with(&suffix)) else { continue };
                if *size == 0 {
                    continue;
                }
                items.push(
                    Item::new(self.id(), &format!("{name}:{}", t.key), format!("{name} — {}", t.label), *size, t.risk)
                        .with_meta("distro", name)
                        .with_meta("target", t.key),
                );
            }
            let tmp = ctx.run_cached("wsl", &wsl_args(name, false, &tmp_script)).map_err(|e| e.to_string())?;
            let tmp_size: u64 = tmp.stdout.lines().filter_map(|l| l.trim().parse::<u64>().ok()).sum();
            if tmp_size > 0 {
                let label = format!("{name} — /tmp entries older than {}h", ctx.settings.temp_min_age_hours);
                items.push(
                    Item::new(self.id(), &format!("{name}:tmp"), label, tmp_size, Risk::Safe)
                        .with_meta("distro", name)
                        .with_meta("target", "tmp"),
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
        let tmp_clean = tmp_clean_script(ctx);
        for item in items {
            let (Some(distro), Some(target)) = (item.meta("distro"), item.meta("target")) else {
                report.skipped += 1;
                report.errors.push(format!("{}: missing distro or target", item.label));
                continue;
            };
            let (script, as_root) = match TARGETS.iter().find(|t| t.key == target) {
                Some(t) => (t.clean, t.as_root),
                None if target == "tmp" => (tmp_clean.as_str(), true),
                None => {
                    report.skipped += 1;
                    report.errors.push(format!("{}: unknown target {target}", item.label));
                    continue;
                }
            };
            match ctx.run_destructive("wsl", &wsl_args(distro, as_root, script), DEFAULT_TIMEOUT) {
                Ok(out) if out.success() => {
                    report.bytes_freed += item.size_bytes;
                    report.items_cleaned += 1;
                }
                Ok(out) => {
                    report.skipped += 1;
                    report.errors.push(format!("{}: {}", item.label, out.stderr.trim()));
                }
                Err(e) => {
                    report.skipped += 1;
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
        let mut disks: Vec<(String, PathBuf)> = list_distros(ctx)?.into_iter().map(|d| (d.name.clone(), d.vhd_path())).collect();
        disks.push(("Docker Desktop data".to_string(), docker_data_vhd(&ctx.env)));
        // Several distros can share one BasePath/disk; list each file once. Compare resolved paths
        // (falling back to the spelling), case-insensitively as Windows paths are.
        let mut seen = std::collections::HashSet::new();
        disks.retain(|(_, path)| {
            let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
            seen.insert(key.to_string_lossy().to_lowercase())
        });
        Ok(disks
            .into_iter()
            .filter_map(|(name, path)| {
                let size = std::fs::metadata(&path).ok()?.len();
                let label = format!("{name} virtual disk ({:.1} GB on disk)", size as f64 / 1e9);
                Some(
                    Item::new(self.id(), &path.to_string_lossy(), label, 0, Risk::Review)
                        .with_path(&path)
                        .with_meta("fileSize", size.to_string())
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
        let r = base_runner()
            .on("-d Ubuntu -e sh -c cd ~ && du -sb", 1, "1000\t/home/me/.npm/_cacache\n500\t/home/me/.cache\n300\t/var/cache/apt/archives\n")
            .on("-d Ubuntu -e sh -c find /tmp", 0, "10\n20\n");
        let items = WslCachesCleaner.scan(&ctx(env(), r)).unwrap();
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["wsl-caches:Ubuntu:npm", "wsl-caches:Ubuntu:cache", "wsl-caches:Ubuntu:apt", "wsl-caches:Ubuntu:tmp"]);
        assert_eq!(items[0].size_bytes, 1000);
        assert_eq!(items[3].size_bytes, 30);
        assert_eq!(items[2].risk, Risk::Review);
        assert_eq!(items[0].meta("distro"), Some("Ubuntu"));
    }

    #[test]
    fn clean_runs_target_commands_with_root_where_needed() {
        let r = Arc::new(
            base_runner()
                .on("du -sb", 0, "1000\t/home/me/.npm/_cacache\n300\t/var/cache/apt/archives\n")
                .on("find /tmp", 0, "5\n"),
        );
        let c = ctx(env(), r.clone());
        let items = WslCachesCleaner.scan(&c).unwrap();
        let report = WslCachesCleaner.clean(&c, &items);
        assert_eq!(report.bytes_freed, 1305);
        let calls = r.calls();
        assert!(calls.contains(&"wsl -d Ubuntu -e sh -c cd ~ && rm -rf ./.npm/_cacache".to_string()));
        assert!(calls.contains(&"wsl -d Ubuntu -u root -e sh -c apt-get clean".to_string()));
        let prune = r"\( -name '.*-unix' -o -name 'systemd-private-*' -o -name 'tmux-*' -o -name 'ssh-*' -o -name 'snap-private-tmp' -o -name 'wsl*' \) -prune";
        let expected_tmp = format!("wsl -d Ubuntu -u root -e sh -c find /tmp -mindepth 1 {prune} -o -type f -mmin +1440 -exec rm -f {{}} + ; find /tmp -mindepth 1 {prune} -o -type d -empty -mmin +1440 -exec rmdir {{}} + 2>/dev/null; true");
        assert!(calls.contains(&expected_tmp));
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
        let r = Arc::new(base_runner().on("du -sb", 0, "1000\t/home/me/.npm/_cacache\n"));
        let items = WslCachesCleaner.scan(&ctx(env(), r.clone())).unwrap();
        assert!(items.iter().all(|i| i.meta("distro") == Some("Ubuntu")));
        assert!(r.calls().iter().all(|c| !c.contains("docker-desktop")));
    }

    #[test]
    fn failed_command_counts_as_skipped_with_error() {
        let r = Arc::new(base_runner().on("du -sb", 0, "1000\t/home/me/.npm/_cacache\n").on("rm -rf", 1, ""));
        let c = ctx(env(), r);
        let items = WslCachesCleaner.scan(&c).unwrap();
        let report = WslCachesCleaner.clean(&c, &items);
        assert_eq!((report.skipped, report.items_cleaned, report.bytes_freed), (1, 0, 0));
        assert_eq!(report.errors.len(), 1);
    }
}
