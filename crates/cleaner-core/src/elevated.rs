use crate::command::CommandRunner;
use crate::env::Env;
use crate::fsutil::{dir_size, entries_older_than, now_ms};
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
pub fn validate_vhd(path: &Path) -> Result<(), String> {
    if !allowed_vhd_name(path) {
        return Err(format!("refusing to compact {}: not a WSL or Docker disk", path.display()));
    }
    if !path.is_absolute() {
        return Err(format!("refusing to compact {}: path is not absolute", path.display()));
    }
    match path.symlink_metadata() {
        Ok(m) if m.file_type().is_symlink() => {
            return Err(format!("refusing to compact {}: path is a link", path.display()));
        }
        Ok(_) => {}
        Err(_) => return Err(format!("{} does not exist", path.display())),
    }
    if !path.is_file() {
        return Err(format!("{} does not exist", path.display()));
    }
    match fs::canonicalize(path) {
        Ok(real) if allowed_vhd_name(&real) => {}
        _ => return Err(format!("refusing to compact {}: resolves to a different file", path.display())),
    }
    Ok(())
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
    if let Err(e) = safety.check(path, root) {
        result.skipped += 1;
        result.errors.push(e.to_string());
        return;
    }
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

pub fn execute(req: &ActionRequest, env: &Env, runner: &dyn CommandRunner, dry_run: bool) -> ActionResult {
    let safety = Safety::new(env, &[]);
    let mut result = ActionResult { cleaner_id: req.cleaner_id.clone(), ..Default::default() };
    let service_timeout = Duration::from_secs(120);
    match &req.action {
        ElevatedAction::CleanWindowsTemp { min_age_hours } => {
            let root = windows_temp(env);
            for p in entries_older_than(&root, Duration::from_secs(min_age_hours * 3600)) {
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
            if !dry_run {
                let _ = runner.run("net", &["stop", "wuauserv"], service_timeout); // fails harmlessly if already stopped
            }
            for p in children(&root) {
                remove_into(&safety, &p, &root, dry_run, &mut result);
            }
            if !dry_run {
                match runner.run("net", &["start", "wuauserv"], service_timeout) {
                    Ok(o) if o.success() => {}
                    Ok(o) => result.errors.push(format!("could not restart Windows Update: {}{}", o.stdout.trim(), o.stderr.trim())),
                    Err(e) => result.errors.push(format!("could not restart Windows Update: {e}")),
                }
            }
        }
        ElevatedAction::CompactVhd { path } => {
            if let Err(e) = validate_vhd(path) {
                result.skipped = 1;
                result.errors.push(e);
                return result;
            }
            if dry_run {
                return result;
            }
            let before = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            match runner.run("wsl", &["--shutdown"], service_timeout) {
                Ok(o) if o.success() => {}
                Ok(o) => {
                    result.errors.push(format!("wsl --shutdown failed: {}", o.stderr.trim()));
                    return result;
                }
                Err(e) => {
                    result.errors.push(e.to_string());
                    return result;
                }
            }
            let script = std::env::temp_dir().join(format!("clean-my-pc-diskpart-{}.txt", now_ms()));
            if let Err(e) = std::fs::write(&script, diskpart_script(path)) {
                result.errors.push(format!("could not write diskpart script: {e}"));
                return result;
            }
            let script_arg = script.to_string_lossy().into_owned();
            match runner.run("diskpart", &["/s", &script_arg], Duration::from_secs(3600)) {
                Ok(o) if o.success() => {}
                Ok(o) => result.errors.push(format!("diskpart failed: {}", o.stdout.trim())),
                Err(e) => result.errors.push(e.to_string()),
            }
            let _ = std::fs::remove_file(&script);
            let after = std::fs::metadata(path).map(|m| m.len()).unwrap_or(before);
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

    #[test]
    fn windows_update_stops_and_restarts_service() {
        let (_d, env) = setup();
        write_file(&wu_download(&env).join("x/a.cab"), 60);
        let runner = FakeRunner::new().installed(&["net"]);
        let r = execute(&req(ElevatedAction::CleanWindowsUpdateCache), &env, &runner, false);
        assert_eq!(r.bytes_freed, 60);
        assert_eq!(runner.calls(), vec!["net stop wuauserv", "net start wuauserv"]);
        assert!(r.errors.is_empty());
    }

    #[test]
    fn compact_rejects_unexpected_files_without_running_anything() {
        let (_d, env) = setup();
        let evil = env.user_profile.join("important.vhdx");
        write_file(&evil, 10);
        let runner = FakeRunner::new().installed(&["wsl", "diskpart"]);
        let r = execute(&req(ElevatedAction::CompactVhd { path: evil }), &env, &runner, false);
        assert_eq!(r.errors.len(), 1);
        assert!(runner.calls().is_empty());
    }

    #[test]
    fn compact_shuts_down_wsl_then_runs_diskpart() {
        let (_d, env) = setup();
        let disk = env.local_app_data.join("Packages/Ubuntu/LocalState/ext4.vhdx");
        write_file(&disk, 10);
        let runner = FakeRunner::new().installed(&["wsl", "diskpart"]);
        let r = execute(&req(ElevatedAction::CompactVhd { path: disk }), &env, &runner, false);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        let calls = runner.calls();
        assert_eq!(calls[0], "wsl --shutdown");
        assert!(calls[1].starts_with("diskpart /s "));
    }

    #[test]
    fn dry_run_runs_no_commands_and_deletes_nothing() {
        let (_d, env) = setup();
        write_file(&wu_download(&env).join("a.cab"), 60);
        let runner = FakeRunner::new().installed(&["net"]);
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

    #[cfg(unix)]
    #[test]
    fn validate_vhd_rejects_symlink() {
        let (_d, env) = setup();
        let real = env.user_profile.join("real.bin");
        write_file(&real, 10);
        let link = env.local_app_data.join("ext4.vhdx");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(validate_vhd(&link).is_err());
    }

    #[test]
    fn validate_vhd_rejects_relative_path() {
        let (_d, env) = setup();
        write_file(&env.local_app_data.join("ext4.vhdx"), 10);
        assert!(validate_vhd(Path::new("ext4.vhdx")).is_err());
        assert!(validate_vhd(&env.local_app_data.join("ext4.vhdx")).is_ok());
    }
}
