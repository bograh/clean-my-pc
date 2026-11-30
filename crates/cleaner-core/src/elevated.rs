use crate::command::CommandRunner;
use crate::env::Env;
use crate::fsutil::{dir_size, entries_older_than, is_link_or_reparse};
use crate::safety::Safety;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The only things the elevated helper will ever do. No arbitrary paths except validated .vhdx files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ElevatedAction {
    CleanWindowsTemp { min_age_hours: u64 },
    CleanCrashDumps,
    CleanWindowsUpdateCache,
    CompactVhd { path: PathBuf },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionRequest {
    pub cleaner_id: String,
    pub action: ElevatedAction,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionFile {
    pub dry_run: bool,
    pub requests: Vec<ActionRequest>,
    /// The user's excluded paths; the helper only ever uses them to narrow deletion.
    #[serde(default)]
    pub excluded_paths: Vec<PathBuf>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionResult {
    pub cleaner_id: String,
    pub bytes_freed: u64,
    pub skipped: usize,
    pub errors: Vec<String>,
}

pub fn windows_temp(env: &Env) -> PathBuf {
    env.windows_dir.join("Temp")
}

pub fn wer_dirs(env: &Env) -> Vec<PathBuf> {
    let wer = env.program_data.join("Microsoft").join("Windows").join("WER");
    vec![wer.join("ReportArchive"), wer.join("ReportQueue")]
}

pub fn wu_download(env: &Env) -> PathBuf {
    env.windows_dir.join("SoftwareDistribution").join("Download")
}

pub const VHD_ALLOWED_NAMES: &[&str] = &["ext4.vhdx", "docker_data.vhdx"];

fn allowed_vhd_name(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    VHD_ALLOWED_NAMES.contains(&name.as_str())
}

/// The path comes from a user-writable registry value, so it is validated strictly before the helper touches it.
/// True if any normal component ends in '.' or ' '. Win32 path normalization silently drops those,
/// so such a path can name a different object once it is used without the `\\?\` prefix.
pub fn has_trailing_dot_or_space(path: &Path) -> bool {
    path.components().any(|c| match c {
        std::path::Component::Normal(n) => n.to_string_lossy().ends_with(['.', ' ']),
        _ => false,
    })
}

/// Rejects the path if it or any ancestor is a symlink or reparse point (junction, mount point, ...).
pub fn reject_linked_ancestors(path: &Path) -> Result<(), String> {
    for ancestor in path.ancestors() {
        match ancestor.symlink_metadata() {
            Ok(m) if is_link_or_reparse(&m) => return Err(format!("{} is a link", ancestor.display())),
            Ok(_) => {}
            Err(_) if ancestor == path => return Err(format!("{} does not exist", path.display())),
            Err(_) => {} // e.g. drive roots or verbatim prefixes that cannot be stat'ed on their own
        }
    }
    Ok(())
}

/// True if canonical `real` is strictly below `<profiles_root>\<one user>\<subdirs...>\` (case-insensitive).
pub fn under_user_dir(real: &Path, profiles_root: &Path, subdirs: &[&str]) -> bool {
    let Ok(root) = fs::canonicalize(profiles_root) else { return false };
    let lower = |c: std::path::Component| c.as_os_str().to_string_lossy().to_lowercase();
    let root_parts: Vec<String> = root.components().map(lower).collect();
    let parts: Vec<String> = real.components().map(lower).collect();
    let n = root_parts.len();
    parts.len() > n + 1 + subdirs.len()
        && parts[..n] == root_parts[..]
        && subdirs.iter().enumerate().all(|(i, d)| parts[n + 1 + i] == d.to_lowercase())
}

/// Checks the fully resolved path: allowed file name, located under `<profiles_root>\<user>\AppData\Local\`
/// (case-insensitive), no trailing-dot/space components, and free of characters that could break out
/// of the quoted diskpart script.
pub fn check_canonical_vhd(real: &Path, profiles_root: &Path) -> Result<(), String> {
    let shown = real.display();
    if !allowed_vhd_name(real) {
        return Err(format!("refusing to compact {shown}: resolves to a different file"));
    }
    if real.to_string_lossy().contains(['"', '\r', '\n']) {
        return Err(format!("refusing to compact {shown}: unexpected characters in path"));
    }
    if has_trailing_dot_or_space(real) {
        return Err(format!("refusing to compact {shown}: a folder name ends in a dot or space"));
    }
    if !under_user_dir(real, profiles_root, &["AppData", "Local"]) {
        return Err(format!("refusing to compact {shown}: not inside a user's AppData\\Local folder"));
    }
    Ok(())
}

/// The path comes from a user-writable registry value, so it is validated strictly before the helper touches it.
/// Returns the resolved path (without a `\\?\` prefix) that diskpart should use.
pub fn validate_vhd(path: &Path, profiles_root: &Path) -> Result<PathBuf, String> {
    if !allowed_vhd_name(path) {
        return Err(format!("refusing to compact {}: not a WSL or Docker disk", path.display()));
    }
    if !path.is_absolute() {
        return Err(format!("refusing to compact {}: path is not absolute", path.display()));
    }
    reject_linked_ancestors(path).map_err(|e| format!("refusing to compact {}: {e}", path.display()))?;
    if !path.is_file() {
        return Err(format!("{} does not exist", path.display()));
    }
    let real = fs::canonicalize(path).map_err(|e| format!("cannot resolve {}: {e}", path.display()))?;
    check_canonical_vhd(&real, profiles_root)?;
    // diskpart gets the non-verbatim spelling; it must still name exactly the file validated above.
    let stripped = strip_verbatim(&real);
    let again = fs::canonicalize(&stripped).map_err(|e| format!("cannot resolve {}: {e}", stripped.display()))?;
    if again.to_string_lossy().to_lowercase() != real.to_string_lossy().to_lowercase() {
        return Err(format!("refusing to compact {}: path is ambiguous", path.display()));
    }
    Ok(stripped)
}

/// `\\?\C:\x` -> `C:\x` (diskpart does not take verbatim paths). Other paths are returned unchanged.
fn strip_verbatim(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => p.to_path_buf(),
    }
}

pub fn diskpart_script(path: &Path) -> String {
    format!("select vdisk file=\"{}\"\r\nattach vdisk readonly\r\ncompact vdisk\r\ndetach vdisk\r\nexit\r\n", path.display())
}

fn children(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default()
}

fn remove_entry(path: &Path, meta: &fs::Metadata) -> std::io::Result<()> {
    if meta.file_type().is_symlink() {
        // Delete only the link itself, never what it points at.
        return fs::remove_file(path).or_else(|_| fs::remove_dir(path));
    }
    if meta.is_dir() {
        // std's Windows remove_dir_all is handle-relative and does not follow junctions (CVE-2022-21658 fix).
        return fs::remove_dir_all(path);
    }
    match fs::remove_file(path) {
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            let mut perms = meta.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            fs::set_permissions(path, perms)?;
            fs::remove_file(path)
        }
        other => other,
    }
}

fn remove_into(safety: &Safety, path: &Path, root: &Path, dry_run: bool, result: &mut ActionResult) {
    // Act only on the resolved path Safety approved, never on the caller's spelling of it.
    let path = match safety.check(path, root) {
        Ok(resolved) => resolved,
        Err(e) => {
            result.skipped += 1;
            result.errors.push(e.to_string());
            return;
        }
    };
    let path = path.as_path();
    let Ok(meta) = path.symlink_metadata() else {
        result.skipped += 1;
        result.errors.push(format!("could not read {}", path.display()));
        return;
    };
    let bytes = if meta.is_file() { meta.len() } else { dir_size(path) };
    if dry_run {
        result.bytes_freed += bytes;
        return;
    }
    match remove_entry(path, &meta) {
        Ok(()) => result.bytes_freed += bytes,
        Err(e) => {
            result.skipped += 1;
            result.errors.push(format!("{}: {e}", path.display()));
        }
    }
}

/// Upper bound for `min_age_hours` (10 years) so the age can never overflow and wrap to "everything".
pub const MAX_AGE_HOURS: u64 = 24 * 365 * 10;

/// Absolute path of a System32 tool, so PATH/PATHEXT (user-controllable) are never consulted.
fn system_tool(env: &Env, exe: &str) -> String {
    env.system32.join(exe).to_string_lossy().into_owned()
}

fn command_failure(what: &str, r: Result<crate::command::CommandOutput, crate::command::CommandError>) -> Option<String> {
    match r {
        Ok(o) if o.success() => None,
        Ok(o) => Some(format!("{what} failed: {} {}", o.stdout.trim(), o.stderr.trim()).trim_end().to_string()),
        Err(e) => Some(format!("{what} failed: {e}")),
    }
}

/// Parses `sc query` output. Prefers the STATE line (`: 4  RUNNING`); since labels can be localized,
/// falls back to the untranslated `RUNNING` keyword anywhere.
fn service_running(stdout: &str) -> bool {
    for line in stdout.lines() {
        if let Some((label, value)) = line.split_once(':') {
            if label.trim().eq_ignore_ascii_case("STATE") {
                let value = value.trim();
                return value.split_whitespace().next() == Some("4") || value.to_ascii_uppercase().contains("RUNNING");
            }
        }
    }
    stdout.lines().any(|l| l.split_whitespace().any(|w| w == "RUNNING"))
}

const DISKPART_ERRORS: &[&str] = &["diskpart has encountered an error", "virtual disk service error"];

pub fn execute(req: &ActionRequest, env: &Env, runner: &dyn CommandRunner, dry_run: bool) -> ActionResult {
    execute_with(req, env, runner, dry_run, &[])
}

/// Like `execute`, additionally refusing to touch anything inside `excluded` (user exclusions).
pub fn execute_with(req: &ActionRequest, env: &Env, runner: &dyn CommandRunner, dry_run: bool, excluded: &[PathBuf]) -> ActionResult {
    let safety = Safety::new(env, excluded);
    let mut result = ActionResult { cleaner_id: req.cleaner_id.clone(), ..Default::default() };
    let service_timeout = Duration::from_secs(120);
    match &req.action {
        ElevatedAction::CleanWindowsTemp { min_age_hours } => {
            let root = windows_temp(env);
            let age = Duration::from_secs((*min_age_hours).min(MAX_AGE_HOURS) * 3600);
            for p in entries_older_than(&root, age) {
                remove_into(&safety, &p, &root, dry_run, &mut result);
            }
        }
        ElevatedAction::CleanCrashDumps => {
            for root in wer_dirs(env) {
                for p in children(&root) {
                    remove_into(&safety, &p, &root, dry_run, &mut result);
                }
            }
        }
        ElevatedAction::CleanWindowsUpdateCache => {
            let root = wu_download(env);
            let net = system_tool(env, "net.exe");
            // Stop (and later restart) the service only if it is running, or if its state is unknown
            // (net stop is harmless when already stopped).
            let was_running = !dry_run
                && match runner.run(&system_tool(env, "sc.exe"), &["query", "wuauserv"], service_timeout) {
                    Ok(o) if o.success() => service_running(&o.stdout),
                    _ => true,
                };
            if was_running {
                if let Some(e) = command_failure("stopping Windows Update", runner.run(&net, &["stop", "wuauserv"], service_timeout)) {
                    result.errors.push(e);
                }
            }
            for p in children(&root) {
                remove_into(&safety, &p, &root, dry_run, &mut result);
            }
            if was_running {
                if let Some(e) = command_failure("restarting Windows Update", runner.run(&net, &["start", "wuauserv"], service_timeout)) {
                    result.errors.push(e);
                }
            }
        }
        ElevatedAction::CompactVhd { path } => {
            let disk = match validate_vhd(path, &env.user_profiles) {
                Ok(disk) => disk,
                Err(e) => {
                    result.skipped = 1;
                    result.errors.push(e);
                    return result;
                }
            };
            if dry_run {
                return result;
            }
            let before = fs::metadata(&disk).map(|m| m.len()).unwrap_or(0);
            if let Some(e) = command_failure("wsl --shutdown", runner.run(&system_tool(env, "wsl.exe"), &["--shutdown"], service_timeout)) {
                result.skipped = 1;
                result.errors.push(e);
                return result;
            }
            // The disk may have been swapped while WSL shut down: validate again right before use.
            match validate_vhd(path, &env.user_profiles) {
                Ok(again) if again == disk => {}
                Ok(_) => {
                    result.skipped = 1;
                    result.errors.push(format!("refusing to compact {}: path changed during shutdown", path.display()));
                    return result;
                }
                Err(e) => {
                    result.skipped = 1;
                    result.errors.push(e);
                    return result;
                }
            }
            // Script goes over stdin: no temp file another process could swap.
            let script = diskpart_script(&disk);
            let diskpart = runner.run_with_input(&system_tool(env, "diskpart.exe"), &[], &script, Duration::from_secs(3600));
            // With piped stdin diskpart can exit 0 after a failed command, so also check its output.
            let diskpart = diskpart.map(|mut o| {
                let text = format!("{}\n{}", o.stdout, o.stderr).to_lowercase();
                if o.code == 0 && DISKPART_ERRORS.iter().any(|m| text.contains(m)) {
                    o.code = 1;
                }
                o
            });
            if let Some(e) = command_failure("diskpart", diskpart) {
                result.skipped = 1;
                result.errors.push(e);
                return result;
            }
            let after = fs::metadata(&disk).map(|m| m.len()).unwrap_or(before);
            result.bytes_freed = before.saturating_sub(after);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_json_shape() {
        let a = ElevatedAction::CleanWindowsTemp { min_age_hours: 24 };
        assert_eq!(serde_json::to_string(&a).unwrap(), r#"{"kind":"cleanWindowsTemp","minAgeHours":24}"#);
        let v: ElevatedAction = serde_json::from_str(r#"{"kind":"compactVhd","path":"C:\\x\\ext4.vhdx"}"#).unwrap();
        assert_eq!(v, ElevatedAction::CompactVhd { path: PathBuf::from("C:\\x\\ext4.vhdx") });
    }

    #[test]
    fn unknown_action_is_rejected() {
        let r: Result<ElevatedAction, _> = serde_json::from_str(r#"{"kind":"deleteEverything","path":"C:\\"}"#);
        assert!(r.is_err());
    }

    use crate::fsutil::now_ms;
    use crate::testing::{materialize, write_file, FakeRunner};
    #[allow(deprecated)] // filetime's set_file_mtime is deprecated upstream; kept for brevity
    use filetime::{set_file_mtime, FileTime};

    fn req(action: ElevatedAction) -> ActionRequest {
        ActionRequest { cleaner_id: "c".into(), action }
    }

    fn setup() -> (tempfile::TempDir, Env) {
        let d = tempfile::tempdir().unwrap();
        let env = materialize(&std::fs::canonicalize(d.path()).unwrap());
        (d, env)
    }

    #[test]
    #[allow(deprecated)] // filetime's set_file_mtime is deprecated upstream; kept for brevity
    fn cleans_old_windows_temp_entries() {
        let (_d, env) = setup();
        let wt = windows_temp(&env);
        write_file(&wt.join("old.log"), 40);
        set_file_mtime(wt.join("old.log"), FileTime::from_unix_time(now_ms() / 1000 - 3 * 86400, 0)).unwrap();
        write_file(&wt.join("new.log"), 5);
        let r = execute(&req(ElevatedAction::CleanWindowsTemp { min_age_hours: 24 }), &env, &FakeRunner::new(), false);
        assert_eq!(r.bytes_freed, 40);
        assert!(wt.join("new.log").exists());
    }

    #[test]
    fn cleans_wer_and_keeps_dirs() {
        let (_d, env) = setup();
        write_file(&wer_dirs(&env)[1].join("q1/Report.wer"), 25);
        let r = execute(&req(ElevatedAction::CleanCrashDumps), &env, &FakeRunner::new(), false);
        assert_eq!(r.bytes_freed, 25);
        assert!(wer_dirs(&env)[1].exists());
    }

    fn sys(env: &Env, exe: &str) -> String {
        env.system32.join(exe).display().to_string()
    }

    #[test]
    #[allow(deprecated)] // filetime's set_file_mtime is deprecated upstream; kept for brevity
    fn huge_min_age_never_wraps_into_deleting_everything() {
        let (_d, env) = setup();
        let wt = windows_temp(&env);
        write_file(&wt.join("old.log"), 40);
        set_file_mtime(wt.join("old.log"), FileTime::from_unix_time(now_ms() / 1000 - 3 * 86400, 0)).unwrap();
        for hours in [u64::MAX, u64::MAX / 3600 + 1, 1 << 60] {
            let r = execute(&req(ElevatedAction::CleanWindowsTemp { min_age_hours: hours }), &env, &FakeRunner::new(), false);
            assert_eq!(r.bytes_freed, 0, "min_age_hours={hours}");
            assert!(wt.join("old.log").exists());
        }
    }

    #[test]
    fn windows_update_stops_and_restarts_running_service_by_absolute_path() {
        let (_d, env) = setup();
        write_file(&wu_download(&env).join("x/a.cab"), 60);
        let runner = FakeRunner::new().installed(&["net", "sc"]).on("query wuauserv", 0, "SERVICE_NAME: wuauserv\r\n        STATE              : 4  RUNNING\r\n");
        let r = execute(&req(ElevatedAction::CleanWindowsUpdateCache), &env, &runner, false);
        assert_eq!(r.bytes_freed, 60);
        let (sc, net) = (sys(&env, "sc.exe"), sys(&env, "net.exe"));
        assert_eq!(runner.calls(), vec![format!("{sc} query wuauserv"), format!("{net} stop wuauserv"), format!("{net} start wuauserv")]);
        assert!(r.errors.is_empty());
    }

    #[test]
    fn windows_update_leaves_stopped_service_stopped() {
        let (_d, env) = setup();
        write_file(&wu_download(&env).join("x/a.cab"), 60);
        let runner = FakeRunner::new().installed(&["net", "sc"]).on("query wuauserv", 0, "SERVICE_NAME: wuauserv\r\n        STATE              : 1  STOPPED\r\n");
        let r = execute(&req(ElevatedAction::CleanWindowsUpdateCache), &env, &runner, false);
        assert_eq!(r.bytes_freed, 60);
        assert_eq!(runner.calls(), vec![format!("{} query wuauserv", sys(&env, "sc.exe"))]);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
    }

    #[test]
    fn compact_rejects_unexpected_files_without_running_anything() {
        let (_d, env) = setup();
        let evil = env.user_profile.join("important.vhdx");
        write_file(&evil, 10);
        let outside = env.user_profile.join("Documents/ext4.vhdx");
        write_file(&outside, 10);
        let runner = FakeRunner::new().installed(&["wsl", "diskpart"]);
        for path in [evil, outside] {
            let r = execute(&req(ElevatedAction::CompactVhd { path }), &env, &runner, false);
            assert_eq!((r.errors.len(), r.skipped), (1, 1));
        }
        assert!(runner.calls().is_empty());
    }

    fn ubuntu_disk(env: &Env) -> PathBuf {
        let disk = env.local_app_data.join("Packages/Ubuntu/LocalState/ext4.vhdx");
        write_file(&disk, 10);
        disk
    }

    #[test]
    fn compact_shuts_down_wsl_then_pipes_script_to_diskpart() {
        let (_d, env) = setup();
        let disk = ubuntu_disk(&env);
        let canonical = validate_vhd(&disk, &env.user_profiles).unwrap();
        let runner = FakeRunner::new().installed(&["wsl", "diskpart"]);
        let r = execute(&req(ElevatedAction::CompactVhd { path: disk }), &env, &runner, false);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let (wsl, diskpart) = (sys(&env, "wsl.exe"), sys(&env, "diskpart.exe"));
        assert_eq!(runner.calls(), vec![format!("{wsl} --shutdown"), diskpart.clone()]);
        let script = format!(
            "select vdisk file=\"{}\"\r\nattach vdisk readonly\r\ncompact vdisk\r\ndetach vdisk\r\nexit\r\n",
            canonical.display()
        );
        assert_eq!(runner.inputs(), vec![(diskpart, script)]);
    }

    #[test]
    fn failed_wsl_shutdown_is_skipped_and_diskpart_not_run() {
        let (_d, env) = setup();
        let disk = ubuntu_disk(&env);
        let runner = FakeRunner::new().installed(&["wsl", "diskpart"]).on("--shutdown", 1, "");
        let r = execute(&req(ElevatedAction::CompactVhd { path: disk }), &env, &runner, false);
        assert_eq!((r.skipped, r.errors.len()), (1, 1));
        assert_eq!(runner.calls().len(), 1);
    }

    #[test]
    fn failed_diskpart_is_skipped() {
        let (_d, env) = setup();
        let disk = ubuntu_disk(&env);
        let runner = FakeRunner::new().installed(&["wsl", "diskpart"]).on("diskpart", 1, "DiskPart has encountered an error");
        let r = execute(&req(ElevatedAction::CompactVhd { path: disk }), &env, &runner, false);
        assert_eq!((r.skipped, r.errors.len()), (1, 1));
        assert!(r.errors[0].contains("DiskPart has encountered an error"));
    }

    #[test]
    fn dry_run_runs_no_commands_and_deletes_nothing() {
        let (_d, env) = setup();
        write_file(&wu_download(&env).join("a.cab"), 60);
        let runner = FakeRunner::new().installed(&["net", "sc"]).on("query", 0, "RUNNING");
        let r = execute(&req(ElevatedAction::CleanWindowsUpdateCache), &env, &runner, true);
        assert_eq!(r.bytes_freed, 60);
        assert!(runner.calls().is_empty());
        assert!(wu_download(&env).join("a.cab").exists());
    }

    #[test]
    fn diskpart_script_is_quoted() {
        let s = diskpart_script(Path::new(r"C:\Users\A B\ext4.vhdx"));
        assert!(s.starts_with("select vdisk file=\"C:\\Users\\A B\\ext4.vhdx\"\r\n"));
        assert!(s.contains("compact vdisk"));
    }

    #[test]
    fn remove_into_deletes_dir_and_counts_bytes() {
        let (_d, env) = setup();
        let root = windows_temp(&env);
        write_file(&root.join("sub/a.bin"), 30);
        write_file(&root.join("sub/deep/b.bin"), 12);
        let mut r = ActionResult::default();
        remove_into(&Safety::new(&env, &[]), &root.join("sub"), &root, false, &mut r);
        assert_eq!(r.bytes_freed, 42);
        assert_eq!(r.skipped, 0);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(!root.join("sub").exists());
    }

    #[test]
    fn remove_into_deletes_file() {
        let (_d, env) = setup();
        let root = windows_temp(&env);
        write_file(&root.join("f.tmp"), 7);
        let mut r = ActionResult::default();
        remove_into(&Safety::new(&env, &[]), &root.join("f.tmp"), &root, false, &mut r);
        assert_eq!(r.bytes_freed, 7);
        assert!(!root.join("f.tmp").exists());
    }

    #[cfg(unix)]
    #[test]
    fn remove_into_removes_symlink_but_not_its_target() {
        let (_d, env) = setup();
        let root = windows_temp(&env);
        let outside = env.user_profile.join("outside");
        write_file(&outside.join("keep.txt"), 99);
        std::fs::create_dir_all(&root).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        let mut r = ActionResult::default();
        remove_into(&Safety::new(&env, &[]), &root.join("link"), &root, false, &mut r);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(r.bytes_freed, 0);
        assert!(root.join("link").symlink_metadata().is_err());
        assert!(outside.join("keep.txt").exists());
    }

    #[test]
    #[allow(deprecated)] // filetime's set_file_mtime is deprecated upstream; kept for brevity
    fn execute_with_honours_user_exclusions() {
        let (_d, env) = setup();
        let wt = windows_temp(&env);
        write_file(&wt.join("keep/x.bin"), 5);
        write_file(&wt.join("drop.bin"), 7);
        for p in ["keep/x.bin", "keep", "drop.bin"] {
            set_file_mtime(wt.join(p), FileTime::from_unix_time(now_ms() / 1000 - 3 * 86400, 0)).unwrap();
        }
        let r = execute_with(
            &req(ElevatedAction::CleanWindowsTemp { min_age_hours: 24 }),
            &env,
            &FakeRunner::new(),
            false,
            &[wt.join("keep")],
        );
        assert_eq!(r.bytes_freed, 7);
        assert_eq!(r.skipped, 1);
        assert!(wt.join("keep/x.bin").exists());
        assert!(!wt.join("drop.bin").exists());
    }

    #[test]
    fn action_file_without_excluded_paths_still_parses() {
        let f: ActionFile = serde_json::from_str(r#"{"dryRun":false,"requests":[]}"#).unwrap();
        assert!(f.excluded_paths.is_empty());
    }

    #[test]
    fn remove_into_skips_entries_rejected_by_safety() {
        let (_d, env) = setup();
        let root = windows_temp(&env);
        write_file(&root.join("excluded/x.bin"), 5);
        write_file(&env.user_profile.join("outside.bin"), 5);
        let safety = Safety::new(&env, &[root.join("excluded")]);
        let mut r = ActionResult::default();
        remove_into(&safety, &root.join("excluded"), &root, false, &mut r);
        remove_into(&safety, &env.user_profile.join("outside.bin"), &root, false, &mut r);
        assert_eq!(r.skipped, 2);
        assert_eq!(r.errors.len(), 2);
        assert_eq!(r.bytes_freed, 0);
        assert!(root.join("excluded/x.bin").exists());
        assert!(env.user_profile.join("outside.bin").exists());
    }

    #[test]
    fn remove_into_dry_run_deletes_nothing() {
        let (_d, env) = setup();
        let root = windows_temp(&env);
        write_file(&root.join("sub/a.bin"), 30);
        let mut r = ActionResult::default();
        remove_into(&Safety::new(&env, &[]), &root.join("sub"), &root, true, &mut r);
        assert_eq!(r.bytes_freed, 30);
        assert!(root.join("sub/a.bin").exists());
    }

    #[test]
    fn remove_into_deletes_resolved_path_for_non_canonical_input() {
        let (_d, env) = setup();
        let root = windows_temp(&env);
        write_file(&root.join("f.tmp"), 7);
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let mut r = ActionResult::default();
        remove_into(&Safety::new(&env, &[]), &root.join("sub").join("..").join("f.tmp"), &root, false, &mut r);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(r.bytes_freed, 7);
        assert!(!root.join("f.tmp").exists());
        assert!(root.join("sub").exists());
    }

    #[cfg(unix)]
    #[test]
    fn validate_vhd_rejects_symlink() {
        let (_d, env) = setup();
        let real = env.user_profile.join("real.bin");
        write_file(&real, 10);
        let link = env.local_app_data.join("ext4.vhdx");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(validate_vhd(&link, &env.user_profiles).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn validate_vhd_rejects_linked_ancestor() {
        let (_d, env) = setup();
        let real_dir = env.local_app_data.join("real");
        write_file(&real_dir.join("ext4.vhdx"), 10);
        std::os::unix::fs::symlink(&real_dir, env.local_app_data.join("lnk")).unwrap();
        assert!(validate_vhd(&real_dir.join("ext4.vhdx"), &env.user_profiles).is_ok());
        let err = validate_vhd(&env.local_app_data.join("lnk").join("ext4.vhdx"), &env.user_profiles).unwrap_err();
        assert!(err.contains("link"), "{err}");
    }

    #[cfg(windows)]
    #[test]
    fn validate_vhd_rejects_junction_ancestor() {
        let (_d, env) = setup();
        let real_dir = env.local_app_data.join("real");
        write_file(&real_dir.join("ext4.vhdx"), 10);
        let junction = env.local_app_data.join("junction");
        let strip = |p: &Path| p.to_string_lossy().trim_start_matches(r"\\?\").to_string();
        let out = crate::command::RealRunner
            .run("cmd", &["/C", "mklink", "/J", &strip(&junction), &strip(&real_dir)], crate::command::DEFAULT_TIMEOUT)
            .unwrap();
        assert!(out.success(), "{out:?}");
        assert!(validate_vhd(&real_dir.join("ext4.vhdx"), &env.user_profiles).is_ok());
        let err = validate_vhd(&junction.join("ext4.vhdx"), &env.user_profiles).unwrap_err();
        assert!(err.contains("link"), "{err}");
    }

    #[test]
    fn validate_vhd_rejects_relative_path() {
        let (_d, env) = setup();
        write_file(&env.local_app_data.join("ext4.vhdx"), 10);
        assert!(validate_vhd(Path::new("ext4.vhdx"), &env.user_profiles).is_err());
        assert!(validate_vhd(&env.local_app_data.join("ext4.vhdx"), &env.user_profiles).is_ok());
    }

    #[test]
    fn validate_vhd_requires_a_profile_appdata_local_location() {
        let (_d, env) = setup();
        let root = &env.user_profiles;
        let ok = root.join("other").join("appdata").join("LOCAL").join("Docker").join("docker_data.vhdx");
        let deep = root.join("a").join("b").join("AppData").join("Local").join("ext4.vhdx");
        let roaming = root.join("user").join("AppData").join("Roaming").join("ext4.vhdx");
        let bare = root.join("user").join("AppData").join("Local");
        for p in [&ok, &deep, &roaming] {
            write_file(p, 10);
        }
        assert!(validate_vhd(&ok, root).is_ok(), "case-insensitive match");
        assert!(validate_vhd(&deep, root).is_err());
        assert!(validate_vhd(&roaming, root).is_err());
        assert!(validate_vhd(&bare.join("ext4.vhdx"), &env.windows_dir).is_err(), "different profiles root");
        assert!(check_canonical_vhd(&bare.join("other.vhdx"), root).is_err(), "canonical name must be allowed");
        assert!(check_canonical_vhd(&bare.join("EXT4.VHDX"), root).is_ok());
        assert!(check_canonical_vhd(&bare.join("x\"\r\nclean").join("ext4.vhdx"), root).is_err(), "no script injection");
    }

    #[test]
    fn rejects_components_with_trailing_dot_or_space() {
        let (_d, env) = setup();
        let local = env.local_app_data.clone();
        for bad in ["x.", "x ", "x. .", "x.."] {
            assert!(check_canonical_vhd(&local.join(bad).join("ext4.vhdx"), &env.user_profiles).is_err(), "{bad:?}");
        }
        assert!(check_canonical_vhd(&local.join("x.y").join("ext4.vhdx"), &env.user_profiles).is_ok());
        assert!(check_canonical_vhd(&local.join(" x").join("ext4.vhdx"), &env.user_profiles).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn trailing_dot_dir_next_to_junction_is_rejected() {
        let (_d, env) = setup();
        let local = env.local_app_data.clone();
        let verbatim = |p: &Path| {
            let s = p.to_string_lossy().into_owned();
            if s.starts_with(r"\\?\") { PathBuf::from(s) } else { PathBuf::from(format!(r"\\?\{s}")) }
        };
        let plain = |p: &Path| p.to_string_lossy().trim_start_matches(r"\\?\").to_string();
        // Real dir "x." (only creatable via a verbatim path) holding the disk the helper validates...
        let dotted = verbatim(&local.join("x."));
        std::fs::create_dir(&dotted).unwrap();
        std::fs::write(dotted.join("ext4.vhdx"), b"disk").unwrap();
        // ...and a junction "x" (what Win32 normalization of "x." resolves to) pointing elsewhere.
        let elsewhere = local.join("elsewhere");
        write_file(&elsewhere.join("ext4.vhdx"), 10);
        let out = crate::command::RealRunner
            .run("cmd", &["/C", "mklink", "/J", &plain(&local.join("x")), &plain(&elsewhere)], crate::command::DEFAULT_TIMEOUT)
            .unwrap();
        assert!(out.success(), "{out:?}");
        let r = validate_vhd(&dotted.join("ext4.vhdx"), &env.user_profiles);
        assert!(r.is_err(), "{r:?}");
        let _ = std::fs::remove_file(dotted.join("ext4.vhdx"));
        let _ = std::fs::remove_dir(&dotted);
    }

    /// Runner that swaps the disk for a link while "wsl --shutdown" runs.
    struct SwapOnShutdown {
        inner: FakeRunner,
        disk: PathBuf,
    }

    impl CommandRunner for SwapOnShutdown {
        fn exists(&self, program: &str) -> bool {
            self.inner.exists(program)
        }
        fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<crate::command::CommandOutput, crate::command::CommandError> {
            if args == ["--shutdown"] {
                std::fs::remove_file(&self.disk).unwrap();
            }
            self.inner.run(program, args, timeout)
        }
        fn run_with_input(&self, program: &str, args: &[&str], input: &str, timeout: Duration) -> Result<crate::command::CommandOutput, crate::command::CommandError> {
            self.inner.run_with_input(program, args, input, timeout)
        }
    }

    #[test]
    fn revalidates_disk_after_wsl_shutdown() {
        let (_d, env) = setup();
        let disk = ubuntu_disk(&env);
        let runner = SwapOnShutdown { inner: FakeRunner::new().installed(&["wsl", "diskpart"]), disk: disk.clone() };
        let r = execute(&req(ElevatedAction::CompactVhd { path: disk }), &env, &runner, false);
        assert_eq!((r.skipped, r.errors.len()), (1, 1), "{:?}", r.errors);
        assert!(runner.inner.inputs().is_empty(), "diskpart must not run");
    }

    #[test]
    fn diskpart_error_text_with_exit_zero_is_failure() {
        for text in ["\r\nDiskPart has encountered an error: Access is denied.\r\n", "virtual disk service error:\r\nThe file is in use.\r\n"] {
            let (_d, env) = setup();
            let disk = ubuntu_disk(&env);
            let runner = FakeRunner::new().installed(&["wsl", "diskpart"]).on("diskpart", 0, text);
            let r = execute(&req(ElevatedAction::CompactVhd { path: disk }), &env, &runner, false);
            assert_eq!((r.skipped, r.errors.len()), (1, 1), "{text}");
        }
    }

    #[test]
    fn service_state_parsing_is_localization_robust() {
        assert!(service_running("SERVICE_NAME: wuauserv\r\n        TYPE               : 20  WIN32_SHARE_PROCESS\r\n        STATE              : 4  RUNNING\r\n"));
        assert!(service_running("        STATE              : 4\r\n"));
        assert!(service_running("        ZUSTAND            : 4  RUNNING\r\n"));
        assert!(!service_running("        TYPE               : 20  WIN32_SHARE_PROCESS\r\n        STATE              : 1  STOPPED\r\n        WIN32_EXIT_CODE    : 4  (0x4)\r\n"));
        assert!(!service_running(""));
    }

    #[test]
    fn windows_update_failed_query_still_stops_and_restarts() {
        let (_d, env) = setup();
        write_file(&wu_download(&env).join("a.cab"), 60);
        let runner = FakeRunner::new().installed(&["net", "sc"]).on("query wuauserv", 1, "");
        let r = execute(&req(ElevatedAction::CleanWindowsUpdateCache), &env, &runner, false);
        assert_eq!(r.bytes_freed, 60);
        let (sc, net) = (sys(&env, "sc.exe"), sys(&env, "net.exe"));
        assert_eq!(runner.calls(), vec![format!("{sc} query wuauserv"), format!("{net} stop wuauserv"), format!("{net} start wuauserv")]);
    }
}
