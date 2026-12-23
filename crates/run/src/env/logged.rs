//! A tool run with its output collected line by line as it comes, for a dialog that shows it,
//! and a cancel that stops the tool with everything it started.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The oldest lines go beyond this many.
const MAX_LINES: usize = 20_000;

/// The lines of one or more runs. Shared with the reader threads and the view.
#[derive(Clone, Default)]
pub struct Log(Arc<Mutex<Lines>>);

#[derive(Default)]
struct Lines {
    list: Vec<String>,
    /// Lines ever written: tells a view whether anything is new.
    written: usize,
}

impl Log {
    pub fn push(&self, line: impl Into<String>) {
        let Ok(mut l) = self.0.lock() else { return };
        if l.list.len() >= MAX_LINES {
            l.list.drain(..MAX_LINES / 4);
        }
        l.list.push(line.into());
        l.written += 1;
    }

    pub fn lines(&self) -> Vec<String> {
        self.0.lock().map(|l| l.list.clone()).unwrap_or_default()
    }

    pub fn last(&self) -> Option<String> {
        self.0.lock().ok()?.list.iter().rev().find(|l| !l.trim().is_empty()).cloned()
    }

    pub fn written(&self) -> usize {
        self.0.lock().map_or(0, |l| l.written)
    }

    /// Everything written after the first `from` lines.
    fn since(&self, from: usize) -> Vec<String> {
        self.0.lock().map(|l| l.list[l.list.len().saturating_sub(l.written - from)..].to_vec()).unwrap_or_default()
    }
}

/// What a finished line shows: a progress bar redraws its line with `\r`, only its last state
/// is kept; colors go.
fn shown(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let text = text.trim_end_matches('\r');
    let text = text.rsplit('\r').next().unwrap_or_default();
    let mut out = String::with_capacity(text.len());
    let mut it = text.chars();
    while let Some(c) = it.next() {
        if c != '\u{1b}' {
            out.push(c);
        } else if it.next() == Some('[') {
            // `ESC [ … letter`.
            it.by_ref().find(|c| c.is_ascii_alphabetic());
        }
    }
    mask(out)
}

/// `https://user:token@host` without what stands before the `@`: an index or a Git address
/// can carry a password.
fn mask(line: String) -> String {
    if !line.contains("://") || !line.contains('@') {
        return line;
    }
    let mut out = String::with_capacity(line.len());
    let mut rest = line.as_str();
    while let Some(at) = rest.find("://") {
        let (head, tail) = rest.split_at(at + 3);
        out.push_str(head);
        let authority = &tail[..tail.find(|c: char| c == '/' || c.is_whitespace() || c == '"').unwrap_or(tail.len())];
        rest = match authority.rfind('@') {
            Some(end) => {
                out.push_str("***");
                &tail[end..]
            }
            None => tail,
        };
    }
    out.push_str(rest);
    out
}

fn reader(pipe: Option<impl Read + Send + 'static>, log: Log) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let Some(mut pipe) = pipe else { return };
        let (mut line, mut buf) = (Vec::new(), [0u8; 4096]);
        while let Ok(n) = pipe.read(&mut buf) {
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if b == b'\n' {
                    log.push(shown(&line));
                    line.clear();
                } else {
                    line.push(b);
                }
            }
        }
        if !line.is_empty() {
            log.push(shown(&line));
        }
    })
}

/// The program and its arguments as one line, for the log.
pub fn command_line(c: &Command) -> String {
    let name = std::path::Path::new(c.get_program()).file_stem().unwrap_or(c.get_program()).to_string_lossy().into_owned();
    let line = std::iter::once(name)
        .chain(c.get_args().map(|a| {
            let a = a.to_string_lossy();
            if a.is_empty() || a.contains(char::is_whitespace) {
                format!("\"{a}\"")
            } else {
                a.into_owned()
            }
        }))
        .collect::<Vec<_>>()
        .join(" ");
    mask(line)
}

/// Why a run did not succeed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    Cancelled,
    /// The output line that says what went wrong.
    Failed(String),
}

/// [`run_code`] for a tool that says with its exit code whether it succeeded.
pub fn run(c: Command, log: &Log, cancel: &AtomicBool) -> Result<(), Failure> {
    let from = log.written() + 1;
    match run_code(c, log, cancel)? {
        Some(0) => Ok(()),
        _ => Err(Failure::Failed(error_line(&log.since(from)))),
    }
}

/// Runs `c` to the end with both its streams going to `log`, and returns its exit code (`None`:
/// killed by a signal). Setting `cancel` stops it and the processes it started.
pub fn run_code(mut c: Command, log: &Log, cancel: &AtomicBool) -> Result<Option<i32>, Failure> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Failure::Cancelled);
    }
    log.push(format!("> {}", command_line(&c)));
    c.env("NO_COLOR", "1").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    platform::process::no_window(&mut c);
    let mut child = c.spawn().map_err(|e| {
        let e = format!("{}: {e}", c.get_program().to_string_lossy());
        log.push(e.clone());
        Failure::Failed(e)
    })?;
    platform::process::adopt(&child);
    let readers = [reader(child.stdout.take(), log.clone()), reader(child.stderr.take(), log.clone())];
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            platform::process::kill_tree(&mut child);
            let _ = child.wait();
            log.push(i18n::tr("Cancelled"));
            return Err(Failure::Cancelled);
        }
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(Failure::Failed(e.to_string())),
        }
    };
    for r in readers {
        let _ = r.join();
    }
    Ok(platform::process::exit_code(status))
}

/// The last line that names an error, else the last line with any text.
fn error_line(lines: &[String]) -> String {
    let named = |l: &&String| {
        let l = l.trim_start().to_ascii_lowercase();
        l.starts_with("error") || l.contains("error:")
    };
    let line = lines.iter().rev().find(named).or_else(|| lines.iter().rev().find(|l| !l.trim().is_empty()));
    line.map_or_else(|| i18n::tr("failed").to_string(), |l| l.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_as_shown() {
        assert_eq!(shown(b"plain\r"), "plain");
        assert_eq!(shown(" 10%\r 50%\r100% готово\r".as_bytes()), "100% готово");
        assert_eq!(shown(b"\x1b[32mok\x1b[0m done"), "ok done");
        assert_eq!(shown(b"\xff\xfe"), "\u{fffd}\u{fffd}");
    }

    #[test]
    fn passwords_in_addresses_are_hidden() {
        assert_eq!(shown(b"Looking in https://me:tok@en@host/simple, git+https://t0k@h/x"), "Looking in https://***@host/simple, git+https://***@h/x");
        assert_eq!(shown(b"see https://host/a@b"), "see https://host/a@b");
        let mut c = Command::new("C:/bin/pip.exe");
        c.args(["install", "x @ https://u:p@h/x.zip"]);
        assert_eq!(command_line(&c), "pip install \"x @ https://***@h/x.zip\"");
    }

    #[test]
    fn errors() {
        let v = |t: &str| t.lines().map(str::to_string).collect::<Vec<_>>();
        assert_eq!(error_line(&v("Collecting x\nERROR: No matching distribution\n[notice] new pip\n")), "ERROR: No matching distribution");
        assert_eq!(error_line(&v("\nsolving failed\n\n")), "solving failed");
        assert_eq!(error_line(&[]), "failed");
    }

    #[test]
    fn long_output_keeps_its_end() {
        let log = Log::default();
        for i in 0..MAX_LINES + 10 {
            log.push(i.to_string());
        }
        let lines = log.lines();
        assert!(lines.len() <= MAX_LINES);
        assert_eq!(lines.last().map(String::as_str), Some((MAX_LINES + 9).to_string().as_str()));
        assert_eq!(log.since(MAX_LINES + 8), [(MAX_LINES + 8).to_string(), (MAX_LINES + 9).to_string()]);
        // More was asked for than is kept.
        assert_eq!(log.since(0).len(), lines.len());
    }

    #[test]
    fn runs_and_cancels() {
        let log = Log::default();
        let missing = Command::new("litebrisk-no-such-tool");
        assert!(matches!(run(missing, &log, &AtomicBool::new(false)), Err(Failure::Failed(_))));
        assert_eq!(run(Command::new("git"), &log, &AtomicBool::new(true)), Err(Failure::Cancelled));
        assert!(log.lines()[0].starts_with("> litebrisk-no-such-tool"));
    }
}
