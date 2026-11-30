use std::io::Read;
use std::process::{Command, Stdio};
use std::time::Duration;
use wait_timeout::ChildExt;

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CommandOutput {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.code == 0
    }
}

#[derive(Debug, Clone, thiserror::Error, PartialEq)]
pub enum CommandError {
    #[error("{0} is not installed or not on PATH")]
    NotFound(String),
    #[error("{0} timed out after {1:?}")]
    Timeout(String, Duration),
    #[error("failed to run {0}: {1}")]
    Io(String, String),
}

pub trait CommandRunner: Send + Sync {
    fn exists(&self, program: &str) -> bool;
    fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<CommandOutput, CommandError>;
    /// Runs a PowerShell script via -EncodedCommand (no command-line quoting issues).
    fn run_powershell(&self, script: &str, timeout: Duration) -> Result<CommandOutput, CommandError> {
        let encoded = base64_utf16le(script);
        self.run("powershell", &["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded], timeout)
    }
}

pub fn base64_utf16le(script: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = script.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { ALPHABET[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHABET[n as usize & 63] as char } else { '=' });
    }
    out
}

pub struct RealRunner;

impl CommandRunner for RealRunner {
    fn exists(&self, program: &str) -> bool {
        which::which(program).is_ok()
    }

    fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<CommandOutput, CommandError> {
        let exe = which::which(program).map_err(|_| CommandError::NotFound(program.to_string()))?;
        let mut cmd = Command::new(exe);
        cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let io_err = |e: std::io::Error| CommandError::Io(program.to_string(), e.to_string());
        let mut child = cmd.spawn().map_err(io_err)?;
        let mut out = child.stdout.take().expect("piped stdout");
        let mut err = child.stderr.take().expect("piped stderr");
        let out_thread = std::thread::spawn(move || {
            let mut v = Vec::new();
            let _ = out.read_to_end(&mut v);
            v
        });
        let err_thread = std::thread::spawn(move || {
            let mut v = Vec::new();
            let _ = err.read_to_end(&mut v);
            v
        });
        let status = match child.wait_timeout(timeout).map_err(io_err)? {
            Some(status) => status,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                // Reader threads are abandoned: grandchildren may still hold the pipes.
                return Err(CommandError::Timeout(program.to_string(), timeout));
            }
        };
        let stdout = out_thread.join().unwrap_or_default();
        let stderr = err_thread.join().unwrap_or_default();
        Ok(CommandOutput {
            code: status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_utf16le_base64() {
        // "dir" -> 64 00 69 00 72 00
        assert_eq!(base64_utf16le("dir"), "ZABpAHIA");
        assert_eq!(base64_utf16le("a"), "YQA=");
    }

    #[cfg(unix)]
    #[test]
    fn real_runner_captures_output_and_exit_code() {
        let r = RealRunner.run("sh", &["-c", "echo hi; echo oops >&2; exit 3"], DEFAULT_TIMEOUT).unwrap();
        assert_eq!(r.code, 3);
        assert_eq!(r.stdout.trim(), "hi");
        assert_eq!(r.stderr.trim(), "oops");
    }

    #[cfg(unix)]
    #[test]
    fn real_runner_times_out() {
        let r = RealRunner.run("sleep", &["5"], Duration::from_millis(200));
        assert!(matches!(r, Err(CommandError::Timeout(..))));
    }

    #[test]
    fn real_runner_reports_missing_program() {
        let r = RealRunner.run("definitely-not-a-real-program-xyz", &[], DEFAULT_TIMEOUT);
        assert!(matches!(r, Err(CommandError::NotFound(_))));
    }
}
