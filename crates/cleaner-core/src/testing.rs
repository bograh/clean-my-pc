//! Test double for CommandRunner. Public so the helper crate's tests can use it too.
use crate::command::{CommandError, CommandOutput, CommandRunner};
use std::sync::Mutex;
use std::time::Duration;

#[derive(Default)]
pub struct FakeRunner {
    installed: Mutex<Vec<String>>,
    responses: Mutex<Vec<(String, CommandOutput)>>,
    calls: Mutex<Vec<String>>,
    inputs: Mutex<Vec<(String, String)>>,
}

impl FakeRunner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn installed(self, programs: &[&str]) -> Self {
        self.installed.lock().unwrap().extend(programs.iter().map(|p| p.to_string()));
        self
    }

    /// Respond to any call whose line contains `key` (longest matching key wins).
    pub fn on(self, key: &str, code: i32, stdout: &str) -> Self {
        self.responses.lock().unwrap().push((
            key.to_string(),
            CommandOutput { code, stdout: stdout.to_string(), stderr: if code == 0 { String::new() } else { format!("fake failure for {key}") } },
        ));
        self
    }

    /// Like `on`, with a chosen stderr.
    pub fn on_stderr(self, key: &str, code: i32, stderr: &str) -> Self {
        self.responses.lock().unwrap().push((key.to_string(), CommandOutput { code, stdout: String::new(), stderr: stderr.to_string() }));
        self
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    /// `(call line, stdin)` for every `run_with_input` call, in order.
    pub fn inputs(&self) -> Vec<(String, String)> {
        self.inputs.lock().unwrap().clone()
    }

    fn respond(&self, program: &str, line: String) -> Result<CommandOutput, CommandError> {
        if !self.exists(program) {
            return Err(CommandError::NotFound(program.to_string()));
        }
        let response = self
            .responses
            .lock()
            .unwrap()
            .iter()
            .filter(|(key, _)| line.contains(key.as_str()))
            .max_by_key(|(key, _)| key.len())
            .map(|(_, out)| out.clone())
            .unwrap_or_default();
        self.calls.lock().unwrap().push(line);
        Ok(response)
    }
}

impl CommandRunner for FakeRunner {
    /// Installed names match the program exactly, or an absolute program by file stem (`net` matches `...\System32\net.exe`).
    fn exists(&self, program: &str) -> bool {
        let stem = std::path::Path::new(program).file_stem().and_then(|s| s.to_str()).unwrap_or(program);
        self.installed.lock().unwrap().iter().any(|p| p == program || p.eq_ignore_ascii_case(stem))
    }

    fn run(&self, program: &str, args: &[&str], _timeout: Duration) -> Result<CommandOutput, CommandError> {
        self.respond(program, line(program, args))
    }

    fn run_with_input(&self, program: &str, args: &[&str], input: &str, _timeout: Duration) -> Result<CommandOutput, CommandError> {
        let out = self.respond(program, line(program, args))?;
        self.inputs.lock().unwrap().push((line(program, args), input.to_string()));
        Ok(out)
    }

    fn run_powershell(&self, script: &str, _timeout: Duration) -> Result<CommandOutput, CommandError> {
        self.respond("powershell", format!("powershell {script}"))
    }
}

fn line(program: &str, args: &[&str]) -> String {
    std::iter::once(program).chain(args.iter().copied()).collect::<Vec<_>>().join(" ")
}

use crate::cleaner::Ctx;
use crate::env::Env;
use crate::settings::Settings;
use std::sync::Arc;

/// Accepts a `FakeRunner` or an `Arc<FakeRunner>` (keep a clone of the Arc to assert `calls()`).
pub fn ctx(env: Env, runner: impl Into<Arc<FakeRunner>>) -> Ctx {
    ctx_with(env, runner, Settings::default())
}

pub fn ctx_with(env: Env, runner: impl Into<Arc<FakeRunner>>, settings: Settings) -> Ctx {
    let runner: Arc<FakeRunner> = runner.into();
    Ctx::new(env, settings, runner)
}

/// Creates every Env folder on disk and returns the Env (root must already be canonical).
pub fn materialize(root: &std::path::Path) -> Env {
    let env = Env::rooted(root);
    for p in [&env.user_profile, &env.local_app_data, &env.app_data, &env.temp, &env.windows_dir, &env.program_data] {
        std::fs::create_dir_all(p).unwrap();
    }
    env
}

/// Writes a file of `bytes` bytes, creating parents.
pub fn write_file(path: &std::path::Path, bytes: usize) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, vec![b'x'; bytes]).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::DEFAULT_TIMEOUT;

    #[test]
    fn records_calls_and_matches_longest_key() {
        let f = FakeRunner::new().installed(&["docker"]).on("docker", 0, "short").on("docker system df", 0, "long");
        assert_eq!(f.run("docker", &["system", "df", "-v"], DEFAULT_TIMEOUT).unwrap().stdout, "long");
        assert_eq!(f.run("docker", &["info"], DEFAULT_TIMEOUT).unwrap().stdout, "short");
        assert_eq!(f.calls(), vec!["docker system df -v", "docker info"]);
    }

    #[test]
    fn not_installed_is_not_found() {
        let f = FakeRunner::new();
        assert!(matches!(f.run("npm", &[], DEFAULT_TIMEOUT), Err(CommandError::NotFound(_))));
        assert!(f.calls().is_empty());
    }

    #[test]
    fn absolute_programs_match_installed_by_file_name_and_inputs_are_recorded() {
        let net = std::env::temp_dir().join("System32").join("net.exe");
        let net = net.to_str().unwrap();
        let f = FakeRunner::new().installed(&["net", "diskpart"]).on("stop wuauserv", 0, "ok");
        assert!(f.exists(net));
        assert_eq!(f.run(net, &["stop", "wuauserv"], DEFAULT_TIMEOUT).unwrap().stdout, "ok");
        f.run_with_input("diskpart", &[], "exit\r\n", DEFAULT_TIMEOUT).unwrap();
        assert_eq!(f.calls(), vec![format!("{net} stop wuauserv"), "diskpart".to_string()]);
        assert_eq!(f.inputs(), vec![("diskpart".to_string(), "exit\r\n".to_string())]);
        assert!(!f.exists("netsh"));
    }

    #[test]
    fn powershell_calls_record_script() {
        let f = FakeRunner::new().installed(&["powershell"]).on("Get-CimInstance", 0, "[]");
        let out = f.run_powershell("Get-CimInstance Win32_LogicalDisk", DEFAULT_TIMEOUT).unwrap();
        assert_eq!(out.stdout, "[]");
        assert_eq!(f.calls(), vec!["powershell Get-CimInstance Win32_LogicalDisk"]);
    }
}
