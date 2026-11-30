use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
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
    /// Like `run`, but writes `input` to the child's stdin and then closes it.
    fn run_with_input(&self, program: &str, args: &[&str], input: &str, timeout: Duration) -> Result<CommandOutput, CommandError>;
    /// Runs a PowerShell script via -EncodedCommand (no command-line quoting issues).
    fn run_powershell(&self, script: &str, timeout: Duration) -> Result<CommandOutput, CommandError> {
        let script = format!(
            "$ProgressPreference='SilentlyContinue';[Console]::OutputEncoding=[System.Text.Encoding]::UTF8;{script}"
        );
        let encoded = base64_utf16le(&script);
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

/// Absolute programs are used as given (never searched via PATH/PATHEXT) and must exist as a file.
fn resolve(program: &str) -> Option<std::path::PathBuf> {
    let p = std::path::Path::new(program);
    if p.is_absolute() {
        return p.is_file().then(|| p.to_path_buf());
    }
    which::which(program).ok()
}

impl CommandRunner for RealRunner {
    fn exists(&self, program: &str) -> bool {
        resolve(program).is_some()
    }

    fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<CommandOutput, CommandError> {
        run_real(program, args, None, timeout)
    }

    fn run_with_input(&self, program: &str, args: &[&str], input: &str, timeout: Duration) -> Result<CommandOutput, CommandError> {
        run_real(program, args, Some(input), timeout)
    }
}

fn run_real(program: &str, args: &[&str], input: Option<&str>, timeout: Duration) -> Result<CommandOutput, CommandError> {
    let exe = resolve(program).ok_or_else(|| CommandError::NotFound(program.to_string()))?;
    let mut cmd = Command::new(exe);
    let stdin = if input.is_some() { Stdio::piped() } else { Stdio::null() };
    cmd.args(args).stdin(stdin).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let io_err = |e: std::io::Error| CommandError::Io(program.to_string(), e.to_string());
    let deadline = Instant::now() + timeout;
    let mut child = cmd.spawn().map_err(io_err)?;
    if let (Some(text), Some(mut pipe)) = (input, child.stdin.take()) {
        // Written on a thread so a child that never reads cannot block us past the timeout;
        // dropping the pipe at the end closes stdin.
        let bytes = text.as_bytes().to_vec();
        std::thread::spawn(move || {
            use std::io::Write;
            let _ = pipe.write_all(&bytes);
        });
    }
    let (tx, rx) = mpsc::channel::<(bool, Vec<u8>)>();
    spawn_reader(child.stdout.take().expect("piped stdout"), false, tx.clone());
    spawn_reader(child.stderr.take().expect("piped stderr"), true, tx);
    let status = match child.wait_timeout(timeout) {
        Ok(Some(status)) => status,
        Ok(None) => {
            kill_tree(&mut child);
            return Err(CommandError::Timeout(program.to_string(), timeout));
        }
        Err(e) => {
            kill_tree(&mut child);
            return Err(io_err(e));
        }
    };
    // Bounded collection: a grandchild may keep the pipes open after the child exits.
    let collect_deadline = deadline.min(Instant::now()) + COLLECT_GRACE;
    let (mut stdout, mut stderr) = (None, None);
    while stdout.is_none() || stderr.is_none() {
        let remaining = collect_deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(remaining) {
            Ok((true, v)) => stderr = Some(v),
            Ok((false, v)) => stdout = Some(v),
            Err(_) => return Err(CommandError::Timeout(program.to_string(), timeout)),
        }
    }
    Ok(CommandOutput {
        code: status.code().unwrap_or(-1),
        stdout: decode_output(&stdout.unwrap_or_default()),
        stderr: decode_output(&stderr.unwrap_or_default()),
    })
}

const COLLECT_GRACE: Duration = Duration::from_secs(2);

fn spawn_reader<R: Read + Send + 'static>(mut r: R, is_err: bool, tx: mpsc::Sender<(bool, Vec<u8>)>) {
    std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = r.read_to_end(&mut v);
        let _ = tx.send((is_err, v));
    });
}

/// Kills the child (and on Windows its whole process tree, e.g. cmd.exe -> npm) and reaps it.
fn kill_tree(child: &mut Child) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Decodes process output: UTF-16LE (BOM or mostly-zero odd bytes) or lossy UTF-8.
pub fn decode_output(bytes: &[u8]) -> String {
    let bom = bytes.starts_with(&[0xFF, 0xFE]);
    let looks_utf16 = bytes.len() >= 2 && bytes.len() % 2 == 0 && {
        let zeros = bytes.iter().skip(1).step_by(2).filter(|&&b| b == 0).count();
        zeros * 10 > (bytes.len() / 2) * 3
    };
    if bom || looks_utf16 {
        let body = if bom { &bytes[2..] } else { bytes };
        let units: Vec<u16> = body.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&units);
    }
    String::from_utf8_lossy(bytes).into_owned()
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
        let start = std::time::Instant::now();
        let r = RealRunner.run("sleep", &["5"], Duration::from_millis(200));
        assert!(matches!(r, Err(CommandError::Timeout(..))));
        assert!(start.elapsed() < Duration::from_secs(5), "took {:?}", start.elapsed());
    }

    #[cfg(unix)]
    #[test]
    fn grandchild_holding_pipes_does_not_hang() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let start = std::time::Instant::now();
            let r = RealRunner.run("sh", &["-c", "sleep 30 & echo started"], Duration::from_secs(1));
            let _ = tx.send((r, start.elapsed()));
        });
        let (r, elapsed) = rx.recv_timeout(Duration::from_secs(20)).expect("run hung");
        assert!(matches!(r, Err(CommandError::Timeout(..))), "{r:?}");
        assert!(elapsed < Duration::from_secs(5), "took {elapsed:?}");
    }

    #[cfg(unix)]
    #[test]
    fn real_runner_feeds_stdin_and_closes_it() {
        let r = RealRunner.run_with_input("cat", &[], "select x\nexit\n", DEFAULT_TIMEOUT).unwrap();
        assert_eq!(r.stdout, "select x\nexit\n");
        assert!(r.success());
    }

    #[cfg(unix)]
    #[test]
    fn absolute_program_is_used_directly() {
        assert!(RealRunner.exists("/bin/sh"));
        assert_eq!(RealRunner.run("/bin/sh", &["-c", "echo abs"], DEFAULT_TIMEOUT).unwrap().stdout.trim(), "abs");
        // A bare file name next to it must not be resolved via PATH lookups for absolute input.
        assert!(!RealRunner.exists("/definitely/not/here/sh"));
        assert!(matches!(RealRunner.run("/definitely/not/here/sh", &[], DEFAULT_TIMEOUT), Err(CommandError::NotFound(_))));
    }

    #[test]
    fn real_runner_reports_missing_program() {
        let r = RealRunner.run("definitely-not-a-real-program-xyz", &[], DEFAULT_TIMEOUT);
        assert!(matches!(r, Err(CommandError::NotFound(_))));
    }

    #[test]
    fn decodes_utf8() {
        assert_eq!(decode_output("héllo".as_bytes()), "héllo");
        assert_eq!(decode_output(b""), "");
    }

    #[test]
    fn decodes_utf16le_with_bom() {
        let mut b = vec![0xFF, 0xFE];
        b.extend("hi".encode_utf16().flat_map(|u| u.to_le_bytes()));
        assert_eq!(decode_output(&b), "hi");
    }

    #[test]
    fn decodes_utf16le_without_bom() {
        let b: Vec<u8> = "hi".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert_eq!(decode_output(&b), "hi");
    }

    #[cfg(windows)]
    #[test]
    fn windows_cmd_echo() {
        let r = RealRunner.run("cmd", &["/C", "echo hi"], DEFAULT_TIMEOUT).unwrap();
        assert!(r.stdout.contains("hi"), "{r:?}");
    }

    #[cfg(windows)]
    #[test]
    fn windows_absolute_program_with_stdin() {
        let sort = crate::env::Env::from_system().unwrap().system32.join("sort.exe");
        let sort = sort.to_str().unwrap();
        assert!(RealRunner.exists(sort));
        let r = RealRunner.run_with_input(sort, &[], "b\r\na\r\n", DEFAULT_TIMEOUT).unwrap();
        assert_eq!(r.stdout.split_whitespace().collect::<Vec<_>>(), vec!["a", "b"], "{r:?}");
        // Extension-less absolute paths are not completed via PATHEXT.
        assert!(!RealRunner.exists(&sort[..sort.len() - 4]));
    }

    #[cfg(windows)]
    #[test]
    fn windows_powershell_round_trips_unicode() {
        let r = RealRunner.run_powershell("Write-Output 'héllo'", DEFAULT_TIMEOUT).unwrap();
        assert!(r.stdout.contains("héllo"), "{r:?}");
    }

    #[cfg(windows)]
    #[test]
    fn windows_timeout_kills_tree_and_returns() {
        let start = Instant::now();
        let r = RealRunner.run("cmd", &["/C", "ping -n 30 127.0.0.1"], Duration::from_secs(1));
        assert!(matches!(r, Err(CommandError::Timeout(..))), "{r:?}");
        assert!(start.elapsed() < Duration::from_secs(6), "took {:?}", start.elapsed());
    }
}
