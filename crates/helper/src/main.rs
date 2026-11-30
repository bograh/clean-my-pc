//! Elevated helper. Launched by Clean My PC via UAC with: cleanpc-helper.exe <actions.json> <results.json>
#![cfg_attr(windows, windows_subsystem = "windows")]

use cleaner_core::command::{CommandRunner, RealRunner};
use cleaner_core::elevated::{execute_with, has_trailing_dot_or_space, reject_linked_ancestors, under_user_dir, ActionFile, ActionResult};
use cleaner_core::env::Env;
use cleaner_core::fsutil::is_link_or_reparse;
use std::path::Path;

/// Runs the actions in `input` and writes the results to `output`.
///
/// Contract with the GUI (the helper runs as admin, so these paths must not be redirectable by
/// other same-user processes): the GUI creates a fresh private directory (e.g. `tempfile::Builder`),
/// writes `actions.json` there, and passes `<same dir>\results.json`, which must NOT exist yet.
/// The results file is created with `create_new` (and on Windows `FILE_FLAG_OPEN_REPARSE_POINT`), so
/// an existing file or link is never followed or overwritten; a parent directory that is a link or
/// reparse point is refused.
///
/// Before anything is read or written, the paths themselves are validated (they come from an
/// unprivileged caller): `actions.json` and `results.json` in the same directory, which is strictly
/// below `<UserProfiles>\<user>\AppData\Local\Temp\` with no link/reparse point on the way. On any
/// violation nothing is written.
fn run_with(input: &Path, output: &Path, env: &Env, runner: &dyn CommandRunner) -> Result<(), String> {
    validate_io_paths(input, output, &env.user_profiles)?;
    let parsed: Result<ActionFile, String> = std::fs::read_to_string(input)
        .map_err(|e| e.to_string())
        .and_then(|text| serde_json::from_str(&text).map_err(|e| e.to_string()));
    let (results, outcome) = match parsed {
        Ok(file) => (file.requests.iter().map(|r| execute_with(r, env, runner, file.dry_run, &file.excluded_paths)).collect::<Vec<_>>(), Ok(())),
        Err(e) => (vec![error_result(format!("invalid action file: {e}"))], Err(e)),
    };
    write_results(output, &results)?;
    outcome
}

fn validate_io_paths(input: &Path, output: &Path, profiles_root: &Path) -> Result<(), String> {
    let named = |p: &Path, name: &str| p.file_name().is_some_and(|n| n == name);
    if !named(input, "actions.json") || !named(output, "results.json") {
        return Err("action and result files must be actions.json and results.json".into());
    }
    let dir_of = |p: &Path| p.parent().filter(|d| !d.as_os_str().is_empty()).map(Path::to_path_buf).ok_or("relative path");
    let (in_dir, out_dir) = (dir_of(input)?, dir_of(output)?);
    for dir in [&in_dir, &out_dir] {
        if has_trailing_dot_or_space(dir) {
            return Err(format!("{}: a folder name ends in a dot or space", dir.display()));
        }
        reject_linked_ancestors(dir)?;
    }
    let canon = |d: &Path| std::fs::canonicalize(d).map_err(|e| format!("{}: {e}", d.display()));
    let (real_in, real_out) = (canon(&in_dir)?, canon(&out_dir)?);
    let same = if cfg!(windows) {
        real_in.to_string_lossy().to_lowercase() == real_out.to_string_lossy().to_lowercase()
    } else {
        real_in == real_out
    };
    if !same {
        return Err("actions.json and results.json must be in the same folder".into());
    }
    if has_trailing_dot_or_space(&real_in) || !under_user_dir(&real_in, profiles_root, &["AppData", "Local", "Temp"]) {
        return Err(format!("{} is not a private folder under a user's AppData\\Local\\Temp", real_in.display()));
    }
    Ok(())
}

fn error_result(message: String) -> ActionResult {
    ActionResult { cleaner_id: "helper".into(), errors: vec![message], ..Default::default() }
}

fn write_results(output: &Path, results: &[ActionResult]) -> Result<(), String> {
    use std::io::Write;
    let parent = match output.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let meta = parent.symlink_metadata().map_err(|e| format!("{}: {e}", parent.display()))?;
    if is_link_or_reparse(&meta) || !meta.is_dir() {
        return Err(format!("refusing to write results: {} is a link or not a directory", parent.display()));
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let mut file = opts.open(output).map_err(|e| format!("{}: {e}", output.display()))?;
    let json = serde_json::to_string(results).map_err(|e| e.to_string())?;
    file.write_all(json.as_bytes()).map_err(|e| e.to_string())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: cleanpc-helper <actions.json> <results.json>");
        std::process::exit(2);
    }
    // Folders come from the OS, not from (user-overridable) environment variables. Without them the
    // results path cannot be validated, so nothing is written.
    let outcome = Env::from_system().and_then(|env| run_with(Path::new(&args[1]), Path::new(&args[2]), &env, &RealRunner));
    std::process::exit(if outcome.is_ok() { 0 } else { 1 });
}

#[cfg(test)]
mod tests {
    use super::*;
    use cleaner_core::elevated::{ActionRequest, ElevatedAction};
    use cleaner_core::testing::{materialize, FakeRunner};
    use std::path::PathBuf;

    struct Fx {
        _d: tempfile::TempDir,
        env: Env,
        job: PathBuf,
    }

    /// Profiles root = tempdir; the job dir is `<root>\user\AppData\Local\Temp\job`, as the GUI makes it.
    fn fx() -> Fx {
        let d = tempfile::tempdir().unwrap();
        let env = materialize(&std::fs::canonicalize(d.path()).unwrap());
        let job = env.temp.join("job");
        std::fs::create_dir_all(&job).unwrap();
        Fx { _d: d, env, job }
    }

    fn write_actions(path: &Path) -> PathBuf {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, r#"{"dryRun":true,"requests":[]}"#).unwrap();
        path.to_path_buf()
    }

    fn assert_rejected(f: &Fx, input: &Path, output: &Path) {
        assert!(run_with(input, output, &f.env, &FakeRunner::new()).is_err(), "{} -> {}", input.display(), output.display());
        assert!(output.symlink_metadata().is_err(), "nothing may be written to {}", output.display());
    }

    #[test]
    fn executes_actions_and_writes_results() {
        let f = fx();
        let input = f.job.join("actions.json");
        let output = f.job.join("results.json");
        let file = ActionFile {
            dry_run: true,
            requests: vec![
                ActionRequest { cleaner_id: "windows-temp".into(), action: ElevatedAction::CleanWindowsTemp { min_age_hours: 24 } },
                ActionRequest { cleaner_id: "wsl-compact".into(), action: ElevatedAction::CompactVhd { path: f.job.join("nope.vhdx") } },
            ],
            excluded_paths: vec![],
        };
        std::fs::write(&input, serde_json::to_string(&file).unwrap()).unwrap();
        run_with(&input, &output, &f.env, &FakeRunner::new()).unwrap();
        let results: Vec<ActionResult> = serde_json::from_str(&std::fs::read_to_string(&output).unwrap()).unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].cleaner_id, "windows-temp");
        assert_eq!(results[1].errors.len(), 1);
    }

    #[test]
    fn bad_action_file_writes_error_result() {
        let f = fx();
        let input = f.job.join("actions.json");
        let output = f.job.join("results.json");
        std::fs::write(&input, r#"{"dryRun":false,"requests":[{"cleanerId":"x","action":{"kind":"formatC"}}]}"#).unwrap();
        assert!(run_with(&input, &output, &f.env, &FakeRunner::new()).is_err());
        let results: Vec<ActionResult> = serde_json::from_str(&std::fs::read_to_string(&output).unwrap()).unwrap();
        assert_eq!(results[0].cleaner_id, "helper");
    }

    #[test]
    fn refuses_to_overwrite_existing_results_file() {
        let f = fx();
        let input = write_actions(&f.job.join("actions.json"));
        let output = f.job.join("results.json");
        std::fs::write(&output, "keep").unwrap();
        assert!(run_with(&input, &output, &f.env, &FakeRunner::new()).is_err());
        assert_eq!(std::fs::read_to_string(&output).unwrap(), "keep");
    }

    #[test]
    fn rejects_output_not_named_results_json() {
        let f = fx();
        let input = write_actions(&f.job.join("actions.json"));
        assert_rejected(&f, &input, &f.job.join("evil.cmd"));
        assert_rejected(&f, &input, &f.job.join("RESULTS.JSON.cmd"));
    }

    #[test]
    fn rejects_input_not_named_actions_json() {
        let f = fx();
        let input = write_actions(&f.job.join("other.json"));
        assert_rejected(&f, &input, &f.job.join("results.json"));
    }

    #[test]
    fn rejects_output_in_another_directory() {
        let f = fx();
        let input = write_actions(&f.job.join("actions.json"));
        let other = f.env.temp.join("other");
        std::fs::create_dir_all(&other).unwrap();
        assert_rejected(&f, &input, &other.join("results.json"));
    }

    #[test]
    fn rejects_directory_outside_user_temp() {
        let f = fx();
        for dir in [f.env.local_app_data.join("job"), f.env.temp.clone(), f.env.windows_dir.join("job"), f.env.user_profiles.join("x").join("job")] {
            let input = write_actions(&dir.join("actions.json"));
            assert_rejected(&f, &input, &dir.join("results.json"));
        }
    }

    #[test]
    fn rejects_trailing_dot_or_space_directory() {
        let f = fx();
        for name in ["job.", "job "] {
            let dir = f.env.temp.join(name);
            if std::fs::create_dir_all(&dir).is_err() {
                continue; // Win32 strips these; the check still runs on the given spelling
            }
            let input = write_actions(&dir.join("actions.json"));
            assert_rejected(&f, &input, &dir.join("results.json"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn refuses_results_path_that_is_a_link() {
        let f = fx();
        let input = write_actions(&f.job.join("actions.json"));
        let victim = f.job.join("victim.txt");
        std::fs::write(&victim, "keep").unwrap();
        let output = f.job.join("results.json");
        std::os::unix::fs::symlink(&victim, &output).unwrap();
        assert!(run_with(&input, &output, &f.env, &FakeRunner::new()).is_err());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
    }

    #[cfg(unix)]
    #[test]
    fn refuses_linked_directory_or_ancestor() {
        let f = fx();
        let real = f.env.temp.join("real");
        std::fs::create_dir_all(real.join("job")).unwrap();
        std::os::unix::fs::symlink(&real, f.env.temp.join("lnk")).unwrap();
        std::os::unix::fs::symlink(real.join("job"), f.env.temp.join("jlnk")).unwrap();
        for dir in [f.env.temp.join("lnk").join("job"), f.env.temp.join("jlnk")] {
            let input = write_actions(&dir.join("actions.json"));
            assert_rejected(&f, &input, &dir.join("results.json"));
            assert!(!real.join("job").join("results.json").exists());
        }
    }
}
