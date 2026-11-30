use cleaner_core::command::{base64_utf16le, CommandRunner};
use cleaner_core::elevated::{ActionFile, ActionResult};
use cleaner_core::engine::Elevator;
use cleaner_core::env::Env;
use cleaner_core::fsutil::now_ms;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Runs cleanpc-helper.exe through a UAC prompt (Start-Process -Verb RunAs) and reads its results file.
pub struct UacElevator {
    runner: Arc<dyn CommandRunner>,
    env: Env,
}

impl UacElevator {
    pub fn new(runner: Arc<dyn CommandRunner>, env: Env) -> Self {
        UacElevator { runner, env }
    }
}

fn random_suffix() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    // RandomState is seeded from the OS per instance.
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u32(std::process::id());
    h.finish()
}

/// Creates a fresh job dir directly under `<LocalAppData>\Temp`. The leaf is made with `create_dir`
/// so it fails if it already exists (the elevated helper only accepts such a private dir).
fn create_job_dir(env: &Env) -> Result<PathBuf, String> {
    let dir = env.local_app_data.join("Temp").join(format!("clean-my-pc-{}-{:016x}", now_ms(), random_suffix()));
    std::fs::create_dir(&dir).map_err(|e| format!("Could not create job folder {}: {e}", dir.display()))?;
    Ok(dir)
}

fn helper_path() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let helper = exe.with_file_name("cleanpc-helper.exe");
    if helper.is_file() {
        Ok(helper)
    } else {
        Err(format!("Elevated helper not found at {}", helper.display()))
    }
}

fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

impl Elevator for UacElevator {
    fn run(&self, file: &ActionFile) -> Result<Vec<ActionResult>, String> {
        let helper = helper_path()?;
        let dir = create_job_dir(&self.env)?;
        let input = dir.join("actions.json");
        let output = dir.join("results.json");
        let written = serde_json::to_string(file)
            .map_err(|e| e.to_string())
            .and_then(|json| std::fs::write(&input, json).map_err(|e| e.to_string()));
        if let Err(e) = written {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e);
        }
        // Inner double quotes keep each path a single argument even if it contains spaces.
        let script = format!(
            "$p = Start-Process -FilePath {} -ArgumentList {},{} -Verb RunAs -Wait -PassThru -ErrorAction Stop; exit $p.ExitCode",
            ps_quote(&helper.display().to_string()),
            ps_quote(&format!("\"{}\"", input.display())),
            ps_quote(&format!("\"{}\"", output.display())),
        );
        // Absolute PowerShell path (never resolved through PATH), same UTF-8 prefix as run_powershell.
        let ps = self.env.system32.join("WindowsPowerShell").join("v1.0").join("powershell.exe");
        let script = format!("$ProgressPreference='SilentlyContinue';[Console]::OutputEncoding=[System.Text.Encoding]::UTF8;{script}");
        let encoded = base64_utf16le(&script);
        let outcome = self.runner.run(
            &ps.display().to_string(),
            &["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded],
            Duration::from_secs(4 * 3600),
        );
        let results = std::fs::read_to_string(&output)
            .ok()
            .and_then(|text| serde_json::from_str::<Vec<ActionResult>>(&text).ok());
        let _ = std::fs::remove_dir_all(&dir);
        match (results, outcome) {
            (Some(results), _) => Ok(results),
            (None, Ok(out)) if !out.success() && out.stderr.contains("canceled by the user") => {
                Err("Administrator permission was declined".into())
            }
            (None, Ok(out)) if !out.success() => Err(format!("The elevated helper failed ({})", out.stderr.trim())),
            (None, Ok(_)) => Err("The elevated helper did not report any results".into()),
            (None, Err(e)) => Err(e.to_string()),
        }
    }
}
