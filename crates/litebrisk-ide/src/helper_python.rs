//! Small scripts of Litebrisk IDE run by the project's Python for what its packages know best:
//! reading Parquet, rendering templates. Each run is a process of its own with a time limit
//! and a limit on what it may answer. Callers check that the project is trusted.

use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The interpreter to run, and where.
#[derive(Clone, Debug)]
pub struct Python {
    pub exe: PathBuf,
    pub env: HashMap<String, String>,
    pub cwd: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    TimedOut,
    Cancelled,
    /// It could not start, or ended with an error: what it said.
    Failed(String),
}

/// What a script may write; more ends it.
const MAX_OUTPUT: u64 = 300 << 20;
const MAX_ERRORS: u64 = 1 << 20;

/// Runs `script` with `input` on its standard input and returns what it writes. `isolated`
/// keeps the project's own modules out of its way (`-I`).
pub fn run(python: &Python, script: &str, input: &serde_json::Value, isolated: bool, limit: Duration, cancel: &AtomicBool) -> Result<Vec<u8>, Failure> {
    let mut cmd = platform::process::command(&python.exe);
    if isolated {
        cmd.arg("-I");
    }
    cmd.args(["-X", "utf8", "-c", script]).envs(&python.env).current_dir(&python.cwd);
    output(cmd, Some(input.to_string().into_bytes()), limit, cancel)
}

/// Runs a program to its end, but no longer than `limit`, and returns what it wrote.
pub fn output(mut cmd: Command, input: Option<Vec<u8>>, limit: Duration, cancel: &AtomicBool) -> Result<Vec<u8>, Failure> {
    cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| Failure::Failed(format!("{}: {e}", cmd.get_program().to_string_lossy())))?;
    platform::process::adopt(&child);
    if let (Some(stdin), Some(input)) = (child.stdin.take(), input) {
        platform::process::feed_stdin(stdin, input);
    }
    let read = |r: Option<Box<dyn Read + Send>>, limit: u64| {
        std::thread::spawn(move || {
            let mut out = Vec::new();
            // A pipe that breaks ends with the process; its exit tells.
            let _ = r.map(|r| r.take(limit).read_to_end(&mut out));
            out
        })
    };
    let out = read(child.stdout.take().map(|s| Box::new(s) as _), MAX_OUTPUT);
    let err = read(child.stderr.take().map(|s| Box::new(s) as _), MAX_ERRORS);
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Err(e) => return Err(Failure::Failed(e.to_string())),
            Ok(None) => {}
        }
        let cancelled = cancel.load(Ordering::Relaxed);
        if cancelled || start.elapsed() > limit {
            platform::process::kill_tree(&mut child);
            return Err(if cancelled { Failure::Cancelled } else { Failure::TimedOut });
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    if status.success() {
        return Ok(out);
    }
    let err = String::from_utf8_lossy(&err);
    let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or_default().trim().to_string();
    Err(Failure::Failed(if last.is_empty() { status.to_string() } else { last }))
}
