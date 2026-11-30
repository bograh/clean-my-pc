//! Elevated helper. Launched by Clean My PC via UAC with: cleanpc-helper.exe <actions.json> <results.json>
#![cfg_attr(windows, windows_subsystem = "windows")]

use cleaner_core::command::{CommandRunner, RealRunner};
use cleaner_core::elevated::{execute, ActionFile, ActionResult};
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
fn run_with(input: &Path, output: &Path, env: &Env, runner: &dyn CommandRunner) -> Result<(), String> {
    let parsed: Result<ActionFile, String> = std::fs::read_to_string(input)
        .map_err(|e| e.to_string())
        .and_then(|text| serde_json::from_str(&text).map_err(|e| e.to_string()));
    let (results, outcome) = match parsed {
        Ok(file) => (file.requests.iter().map(|r| execute(r, env, runner, file.dry_run)).collect::<Vec<_>>(), Ok(())),
        Err(e) => (vec![error_result(format!("invalid action file: {e}"))], Err(e)),
    };
    write_results(output, &results)?;
    outcome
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
    let output = Path::new(&args[2]);
    // Folders come from the OS, not from (user-overridable) environment variables.
    let outcome = match Env::from_system() {
        Ok(env) => run_with(Path::new(&args[1]), output, &env, &RealRunner),
        Err(e) => write_results(output, &[error_result(format!("cannot locate system folders: {e}"))]).and(Err(e)),
    };
    std::process::exit(if outcome.is_ok() { 0 } else { 1 });
}

#[cfg(test)]
mod tests {
    use super::*;
    use cleaner_core::elevated::{ActionRequest, ElevatedAction};
    use cleaner_core::testing::{materialize, FakeRunner};
    use std::path::PathBuf;

    #[test]
    fn executes_actions_and_writes_results() {
        let d = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(d.path()).unwrap();
        let env = materialize(&root.join("env"));
        let input = root.join("actions.json");
        let output = root.join("results.json");
        let file = ActionFile {
            dry_run: true,
            requests: vec![
                ActionRequest { cleaner_id: "windows-temp".into(), action: ElevatedAction::CleanWindowsTemp { min_age_hours: 24 } },
                ActionRequest { cleaner_id: "wsl-compact".into(), action: ElevatedAction::CompactVhd { path: root.join("nope.vhdx") } },
            ],
        };
        std::fs::write(&input, serde_json::to_string(&file).unwrap()).unwrap();
        run_with(&input, &output, &env, &FakeRunner::new()).unwrap();
        let results: Vec<ActionResult> = serde_json::from_str(&std::fs::read_to_string(&output).unwrap()).unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].cleaner_id, "windows-temp");
        assert_eq!(results[1].errors.len(), 1);
    }

    #[test]
    fn bad_action_file_writes_error_result() {
        let d = tempfile::tempdir().unwrap();
        let input = d.path().join("actions.json");
        let output = d.path().join("results.json");
        std::fs::write(&input, r#"{"dryRun":false,"requests":[{"cleanerId":"x","action":{"kind":"formatC"}}]}"#).unwrap();
        let env = Env::rooted(d.path());
        assert!(run_with(&input, &output, &env, &FakeRunner::new()).is_err());
        let results: Vec<ActionResult> = serde_json::from_str(&std::fs::read_to_string(&output).unwrap()).unwrap();
        assert_eq!(results[0].cleaner_id, "helper");
    }

    fn write_actions(dir: &Path) -> PathBuf {
        let input = dir.join("actions.json");
        std::fs::write(&input, r#"{"dryRun":true,"requests":[]}"#).unwrap();
        input
    }

    #[test]
    fn refuses_to_overwrite_existing_results_file() {
        let d = tempfile::tempdir().unwrap();
        let input = write_actions(d.path());
        let output = d.path().join("results.json");
        std::fs::write(&output, "keep").unwrap();
        let env = Env::rooted(d.path());
        assert!(run_with(&input, &output, &env, &FakeRunner::new()).is_err());
        assert_eq!(std::fs::read_to_string(&output).unwrap(), "keep");
    }

    #[cfg(unix)]
    #[test]
    fn refuses_results_path_that_is_a_link() {
        let d = tempfile::tempdir().unwrap();
        let input = write_actions(d.path());
        let victim = d.path().join("victim.txt");
        std::fs::write(&victim, "keep").unwrap();
        let output = d.path().join("results.json");
        std::os::unix::fs::symlink(&victim, &output).unwrap();
        assert!(run_with(&input, &output, &Env::rooted(d.path()), &FakeRunner::new()).is_err());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
    }

    #[cfg(unix)]
    #[test]
    fn refuses_results_in_linked_directory() {
        let d = tempfile::tempdir().unwrap();
        let input = write_actions(d.path());
        let target = d.path().join("protected");
        std::fs::create_dir(&target).unwrap();
        std::os::unix::fs::symlink(&target, d.path().join("out")).unwrap();
        let output = d.path().join("out").join("results.json");
        assert!(run_with(&input, &output, &Env::rooted(d.path()), &FakeRunner::new()).is_err());
        assert!(!target.join("results.json").exists());
    }
}
