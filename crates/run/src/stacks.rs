//! What a running Python program is doing: the stacks of its threads and asyncio tasks, taken
//! without stopping it. It answers itself, through a small hook that is on its path from the
//! start (`stacks/hook.py`, [`attach`]): that knows the names of the threads. One without the
//! hook, or stuck in native code where the hook cannot answer, is read from outside, which
//! Python 3.14 and later can (`stacks/look.py`, run by the program's own interpreter).

mod report;

pub use report::report;

use crate::Command;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const HOOK: &str = include_str!("stacks/hook.py");
const LOOK: &str = include_str!("stacks/look.py");

/// The hook's folder of notes, in the environment of a program with the hook.
const VAR: &str = "LITEBRISK_IDE_STACKS";
/// A program that does not answer in this time is stuck where Python code cannot run.
const ANSWER: Duration = Duration::from_secs(2);
const READ: Duration = Duration::from_secs(10);
/// Listing the processes takes less than this.
const SETTLED: Duration = Duration::from_secs(60);
/// Processes looked at: a pool of workers can have hundreds.
const MAX_PROCESSES: usize = 24;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub file: String,
    pub line: usize,
    pub name: String,
}

/// A thread or an asyncio task; the innermost frame first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stack {
    pub id: u64,
    /// Empty where it is not known.
    pub name: String,
    pub main: bool,
    pub task: bool,
    pub frames: Vec<Frame>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub stacks: Vec<Stack>,
}

/// Why there is nothing to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The program has ended.
    Ended,
    /// The hook is not in it, and this Python (its version) cannot be read from outside.
    NoHook(String),
    /// The hook did not answer: native code holds Python's lock.
    NoAnswer,
    Other(String),
}

fn folder() -> PathBuf {
    // Not the shared temporary folder: what is in here runs in the user's programs. Nor the
    // cache folder: a Python from the Microsoft Store sees another %LOCALAPPDATA%.
    platform::dirs::config_dir().join("stacks")
}

/// Puts the hook on the path of the program `cmd` starts, and of the Pythons that one starts.
pub fn attach(cmd: &mut Command) -> std::io::Result<()> {
    let (hook, notes) = (folder().join("hook"), folder().join("notes"));
    let file = hook.join("sitecustomize.py");
    if std::fs::read_to_string(&file).ok().as_deref() != Some(HOOK) {
        std::fs::create_dir_all(&hook)?;
        platform::fs::write_atomic(&file, HOOK.as_bytes())?;
    }
    std::fs::create_dir_all(&notes)?;
    // First, or a sitecustomize of the user's would hide it; it passes on to that one.
    let own = cmd.env.get("PYTHONPATH").cloned().or_else(|| std::env::var("PYTHONPATH").ok()).filter(|p| !p.is_empty());
    let path = own.map_or_else(|| hook.display().to_string(), |p| format!("{}{}{p}", hook.display(), platform::shell::path_separator()));
    cmd.env.insert("PYTHONPATH".into(), path);
    cmd.env.insert(VAR.into(), notes.display().to_string());
    Ok(())
}

/// The stacks of the Python programs among `pid` and what it started. `python` is their
/// interpreter. Takes up to some seconds: call it in the background.
pub fn look(python: &Path, pid: u32) -> Result<Vec<Process>, Failure> {
    let all = platform::process::processes();
    if !all.is_empty() && !all.iter().any(|p| p.pid == pid) {
        return Err(Failure::Ended);
    }
    sweep(&folder().join("notes"), &all);
    let mut pids = vec![pid];
    pids.extend(platform::process::descendants(&all, pid).iter().map(|p| p.pid));
    pids.truncate(MAX_PROCESSES);
    let mut found = Vec::new();
    let mut silent = false;
    let is_python = |p: u32| all.iter().any(|i| i.pid == p && i.name.to_lowercase().starts_with("python"));
    pids.retain(|&p| match ask(p) {
        Some(Ok(process)) => {
            found.push(process);
            false
        }
        Some(Err(())) => {
            silent = true;
            true
        }
        None => p == pid || is_python(p),
    });
    let (outside, version, failed) = if found.is_empty() || !pids.is_empty() { read_outside(python, &pids) } else { Default::default() };
    found.extend(outside);
    found.retain(|p| !p.stacks.is_empty());
    found.sort_by_key(|p| (p.pid != pid, p.pid));
    if !found.is_empty() {
        return Ok(found);
    }
    Err(match (silent, version, failed) {
        (true, ..) => Failure::NoAnswer,
        (false, Some(v), _) => Failure::NoHook(v),
        (false, None, Some(e)) => Failure::Other(e),
        (false, None, None) => Failure::Other(String::new()),
    })
}

/// Python 3.14's way: the processes read, else its version when it is too old for that, else
/// what went wrong with the program itself (its helpers need not be Python).
fn read_outside(python: &Path, pids: &[u32]) -> (Vec<Process>, Option<String>, Option<String>) {
    use std::process::Stdio;
    let mut cmd = platform::process::command(python);
    // -I and -S: nothing of the project's or the user's runs here.
    cmd.args(["-I", "-S", "-c", LOOK]).args(pids.iter().map(u32::to_string)).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (Vec::new(), None, Some(e.to_string())),
    };
    platform::process::adopt(&child);
    let (tx, rx) = std::sync::mpsc::channel();
    if let Some(mut out) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut text = Vec::new();
            let _ = std::io::Read::read_to_end(&mut out, &mut text);
            let _ = tx.send(String::from_utf8_lossy(&text).into_owned());
        });
    }
    let text = rx.recv_timeout(READ).unwrap_or_default();
    platform::process::kill_tree(&mut child);
    let _ = child.wait();
    let (mut version, mut failed) = (None, None);
    for l in text.lines() {
        match l.split('\t').collect::<Vec<_>>()[..] {
            ["version", v] => version = Some(v.to_string()),
            ["failed", _, e] if failed.is_none() => failed = Some(e.to_string()),
            _ => {}
        }
    }
    (parse(&text), version, failed)
}

/// The lines of `look.py` and `hook.py`.
fn parse(text: &str) -> Vec<Process> {
    let mut out: Vec<Process> = Vec::new();
    for l in text.lines() {
        let f: Vec<&str> = l.split('\t').collect();
        match f[..] {
            ["process", pid] => out.push(Process { pid: pid.parse().unwrap_or(0), stacks: Vec::new() }),
            [kind @ ("main" | "thread" | "task"), id, name] => {
                let stack = Stack { id: id.parse().unwrap_or(0), name: name.into(), main: kind == "main", task: kind == "task", frames: Vec::new() };
                if let Some(p) = out.last_mut() {
                    p.stacks.push(stack);
                }
            }
            ["frame", file, line, name] => {
                if let Some(s) = out.last_mut().and_then(|p| p.stacks.last_mut()) {
                    s.frames.push(Frame { file: file.into(), line: line.parse().unwrap_or(0), name: name.into() });
                }
            }
            _ => {}
        }
    }
    // The task that runs now is on its thread's stack; read from outside, no thread is named:
    // the main one is the one whose first code was not started by `threading`.
    for p in &mut out {
        if !p.stacks.iter().any(|s| s.main) {
            let is_main = |s: &&mut Stack| !s.task && s.frames.last().is_some_and(|f| f.name == "<module>");
            if let Some(s) = p.stacks.iter_mut().find(is_main) {
                s.main = true;
            }
        }
    }
    out
}

/// How a process with the hook can be asked, from the note it left.
#[derive(Debug, PartialEq)]
enum Way {
    Pipe(String),
    /// The signal, and the descriptor the answer goes to.
    Signal(i32, u32),
}

fn way(note: &str, pid: u32) -> Option<Way> {
    match note.split(' ').collect::<Vec<_>>()[..] {
        // Only the hook's own pipe: a program could write any path there.
        ["pipe", p] if p == format!(r"\\.\pipe\litebrisk-stacks-{pid}") => Some(Way::Pipe(p.into())),
        ["signal", n, fd] => Some(Way::Signal(n.parse().ok()?, fd.parse().ok()?)),
        _ => None,
    }
}

/// Asks the hook in process `pid`. None: it has none; `Err`: it did not answer.
fn ask(pid: u32) -> Option<Result<Process, ()>> {
    let notes = folder().join("notes");
    let way = way(&std::fs::read_to_string(notes.join(format!("{pid}.how"))).ok()?, pid)?;
    let answer = notes.join(format!("{pid}.txt"));
    let start = Instant::now();
    let text = match way {
        Way::Pipe(pipe) => {
            let _ = std::fs::remove_file(&answer);
            // Between two questions the pipe is gone for a moment.
            while std::fs::OpenOptions::new().write(true).open(&pipe).is_err() {
                if start.elapsed() > ANSWER {
                    return Some(Err(()));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            wait_for(start, || std::fs::read_to_string(&answer).ok().filter(|t| t.ends_with("end\n")))
        }
        Way::Signal(number, fd) => {
            // A program that closed the file, or a later one with this number: the signal could
            // end it.
            if !platform::process::has_open(pid, fd, &answer) {
                return None;
            }
            let before = std::fs::metadata(&answer).map(|m| m.len()).unwrap_or(0) as usize;
            platform::process::signal(pid, number).ok()?;
            let mut last = 0;
            wait_for(start, || {
                let bytes = std::fs::read(&answer).ok()?;
                // Complete when it stopped growing: nothing marks the end.
                let done = bytes.len() > before && bytes.len() == last;
                last = bytes.len();
                done.then(|| from_faulthandler(&String::from_utf8_lossy(&bytes[before..])))
            })
        }
    };
    Some(text.ok_or(()).map(|t| {
        let mut p = parse(&format!("process\t{pid}\n{t}")).pop().unwrap_or_default();
        p.pid = pid;
        p
    }))
}

fn wait_for(start: Instant, mut done: impl FnMut() -> Option<String>) -> Option<String> {
    while start.elapsed() < ANSWER {
        std::thread::sleep(Duration::from_millis(40));
        if let Some(t) = done() {
            return Some(t);
        }
    }
    None
}

/// `faulthandler`'s text as the lines [`parse`] reads:
/// ```text
/// Thread 0x00007f3a (most recent call first):
///   File "/app/shop.py", line 3 in total
/// ```
fn from_faulthandler(text: &str) -> String {
    let mut out = String::new();
    for l in text.lines() {
        if let Some(rest) = l.strip_prefix("Current thread ").or_else(|| l.strip_prefix("Thread ")) {
            let id = rest.trim_start_matches("0x").split(|c: char| !c.is_ascii_hexdigit()).next().unwrap_or_default();
            // Python 3.14: `Thread 0x… [name] (most recent call first):`.
            let name = rest.split_once(" [").and_then(|(_, r)| r.rsplit_once("] (")).map_or("", |(n, _)| n);
            out.push_str(&format!("thread\t{}\t{}\n", u64::from_str_radix(id, 16).unwrap_or(0), unescape(name)));
        } else if let Some((file, rest)) = l.strip_prefix("  File \"").and_then(|r| r.rsplit_once("\", line ")) {
            let (line, name) = rest.split_once(" in ").unwrap_or((rest, ""));
            out.push_str(&format!("frame\t{}\t{line}\t{}\n", unescape(file), unescape(name)));
        }
    }
    out
}

/// `faulthandler` writes what is not ASCII as `\xe9`, `\u0457` and `\U0001f40d`.
fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('\\') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let digits = match rest.as_bytes().get(1) {
            Some(b'x') => 2,
            Some(b'u') => 4,
            Some(b'U') => 8,
            _ => 0,
        };
        match rest.get(2..2 + digits).filter(|_| digits > 0).and_then(|h| u32::from_str_radix(h, 16).ok()).and_then(char::from_u32) {
            Some(c) => {
                out.push(c);
                rest = &rest[2 + digits..];
            }
            None => {
                out.push('\\');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

/// Removes the notes of programs that were killed: they could not do it themselves. A new note
/// stays: its program may have started after `alive` was read.
fn sweep(notes: &Path, alive: &[platform::process::ProcessInfo]) {
    if alive.is_empty() {
        return;
    }
    for e in std::fs::read_dir(notes).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let pid = name.split('.').next().and_then(|n| n.parse::<u32>().ok());
        let old = e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|a| a > SETTLED));
        if old && pid.is_some_and(|pid| !alive.iter().any(|p| p.pid == pid)) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
#[path = "stacks/tests.rs"]
mod tests;
