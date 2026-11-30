//! Elevated helper. Launched by Clean My PC via UAC with: cleanpc-helper.exe <actions.json> <results.json>
#![cfg_attr(windows, windows_subsystem = "windows")]

use cleaner_core::command::{CommandRunner, RealRunner};
use cleaner_core::elevated::{execute, ActionFile, ActionResult};
use cleaner_core::env::Env;
use std::path::Path;

fn run_with(input: &Path, output: &Path, env: &Env, runner: &dyn CommandRunner) -> Result<(), String> {
    let parsed: Result<ActionFile, String> = std::fs::read_to_string(input)
        .map_err(|e| e.to_string())
        .and_then(|text| serde_json::from_str(&text).map_err(|e| e.to_string()));
    let (results, outcome) = match parsed {
        Ok(file) => (file.requests.iter().map(|r| execute(r, env, runner, file.dry_run)).collect::<Vec<_>>(), Ok(())),
        Err(e) => (
            vec![ActionResult { cleaner_id: "helper".into(), errors: vec![format!("invalid action file: {e}")], ..Default::default() }],
            Err(e),
        ),
    };
    let json = serde_json::to_string(&results).map_err(|e| e.to_string())?;
    std::fs::write(output, json).map_err(|e| e.to_string())?;
    outcome
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        eprintln!("usage: cleanpc-helper <actions.json> <results.json>");
        std::process::exit(2);
    }
    let code = match run_with(Path::new(&args[1]), Path::new(&args[2]), &Env::from_process(), &RealRunner) {
        Ok(()) => 0,
        Err(_) => 1,
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;
    use cleaner_core::elevated::{ActionRequest, ElevatedAction};
    use cleaner_core::testing::{materialize, FakeRunner};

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
}
