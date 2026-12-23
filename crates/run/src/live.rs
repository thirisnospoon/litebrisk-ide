//! Live results: a process that runs a scratch file each time it is asked and says what each
//! line gave (`live_boot.py`). One run at a time: to stop one, drop the process.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;

use serde_json::Value;

const BOOT: &str = concat!(include_str!("boot_path.py"), include_str!("inline_value.py"), include_str!("live_boot.py"));

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// 0-based.
    pub line: usize,
    pub error: bool,
    /// The values on one line, and in full.
    pub text: String,
    pub full: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Lines of run `id` with something new to show, and the line that runs now.
    Lines { id: u64, lines: Vec<Line>, at: Option<usize> },
    /// Run `id` did not start.
    Syntax { id: u64, line: usize, message: String },
    /// Run `id` ended; not `clean`: threads it started still run, so the next run needs a
    /// process of its own.
    Done { id: u64, ms: u64, clean: bool },
    /// The process ended on its own; the last line it wrote to stderr.
    Exited(String),
}

pub struct Live {
    child: Child,
    requests: Sender<String>,
    /// Python's own process: a virtual environment's `python` may start another one. 0 until
    /// it has answered.
    pid: Arc<AtomicU32>,
}

impl Live {
    /// `on_event` is called from the thread that reads the process's answers.
    pub fn start(python: &Path, cwd: &Path, on_event: impl Fn(Event) + Send + 'static) -> std::io::Result<Live> {
        let mut cmd = std::process::Command::new(python);
        cmd.args(["-u", "-X", "utf8", "-c", BOOT])
            .current_dir(cwd)
            // No window of a chart while someone types.
            .env("MPLBACKEND", "Agg")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        platform::process::no_window(&mut cmd);
        let mut child = cmd.spawn()?;
        platform::process::adopt(&child);
        let (Some(mut stdin), Some(stdout), Some(mut stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
            platform::process::kill_tree(&mut child);
            return Err(std::io::Error::other("the process's pipes are missing"));
        };
        let pid = Arc::new(AtomicU32::new(0));
        let python_pid = pid.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                match parse(&line) {
                    Some(Answer::Ready(p)) => python_pid.store(p, Ordering::Relaxed),
                    Some(Answer::Event(e)) => on_event(e),
                    None => {}
                }
            }
            // Python's own complaint when it could not start; the code's stderr goes elsewhere.
            let mut err = Vec::new();
            let _ = stderr.read_to_end(&mut err);
            let err = String::from_utf8_lossy(&err);
            on_event(Event::Exited(err.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default().to_string()));
        });
        // The code is written from a thread: a pipe takes a few kilobytes at once, and a
        // process that is starting does not read yet.
        let (requests, rx) = channel::<String>();
        std::thread::spawn(move || {
            for r in rx {
                if stdin.write_all(r.as_bytes()).and_then(|_| stdin.flush()).is_err() {
                    return;
                }
            }
        });
        Ok(Live { child, requests, pid })
    }

    /// Runs `code`, the text of `file`. The caller waits for the run before.
    pub fn run(&self, id: u64, code: &str, file: &Path) {
        let request = serde_json::json!({ "id": id, "code": code, "file": file.to_string_lossy() });
        // Fails only when the process is gone, which `Exited` tells.
        let _ = self.requests.send(format!("{request}\n"));
    }

    /// The process's memory, in bytes.
    pub fn memory(&self) -> Option<u64> {
        let pid = self.pid.load(Ordering::Relaxed);
        platform::process::memory_of(if pid == 0 { self.child.id() } else { pid }).map(|m| m.1)
    }
}

impl Drop for Live {
    /// Stops the run with everything it started.
    fn drop(&mut self) {
        platform::process::kill_tree(&mut self.child);
        let _ = self.child.wait();
    }
}

enum Answer {
    Ready(u32),
    Event(Event),
}

fn parse(line: &str) -> Option<Answer> {
    let v: Value = serde_json::from_str(line).ok()?;
    let n = |k: &str| v[k].as_u64();
    let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
    Some(Answer::Event(match v["ev"].as_str()? {
        "ready" => return Some(Answer::Ready(u32::try_from(n("pid")?).ok()?)),
        "lines" => {
            let line = |i: &Value| {
                Some(Line { line: i[0].as_u64()? as usize, error: i[1] == "error", text: i[2].as_str()?.to_string(), full: i[3].as_str()?.to_string() })
            };
            Event::Lines { id: n("id")?, lines: v["items"].as_array()?.iter().filter_map(line).collect(), at: n("at").map(|n| n as usize) }
        }
        "syntax" => Event::Syntax { id: n("id")?, line: n("line")? as usize, message: s("message") },
        "done" => Event::Done { id: n("id")?, ms: n("ms")?, clean: v["clean"].as_bool().unwrap_or(false) },
        _ => return None,
    }))
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
