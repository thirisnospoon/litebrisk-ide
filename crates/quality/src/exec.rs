//! Running a process with a time limit and a way to stop it.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub struct Output {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    Cancelled,
    TimedOut,
    Failed(String),
}

/// More output than this is dropped: a program in a loop must not fill the memory.
const MAX_OUTPUT: u64 = 32 << 20;

/// The Python on `PATH`, for tests.
#[cfg(test)]
pub(crate) fn python() -> Option<std::path::PathBuf> {
    let names = ["python3", "python.exe"];
    // The Store's `python.exe` is only a link to its page.
    std::env::split_paths(&std::env::var_os("PATH")?).flat_map(|d| names.map(|n| d.join(n))).find(|p| p.is_file() && !p.to_string_lossy().contains("WindowsApps"))
}

pub fn run(mut c: Command, stdin: Option<String>, limit: Duration, cancel: &AtomicBool) -> Result<Output, Stop> {
    let input = if stdin.is_some() { Stdio::piped() } else { Stdio::null() };
    c.stdin(input).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| Stop::Failed(e.to_string()))?;
    platform::process::adopt(&child);
    if let (Some(text), Some(pipe)) = (stdin, child.stdin.take()) {
        platform::process::feed_stdin(pipe, text.into_bytes());
    }
    fn reader(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.by_ref().take(MAX_OUTPUT).read_to_end(&mut bytes);
                // The rest is read, or the program would wait for it.
                let _ = std::io::copy(&mut pipe, &mut std::io::sink());
            }
            String::from_utf8_lossy(&bytes).into_owned()
        })
    }
    let (out, err) = (reader(child.stdout.take()), reader(child.stderr.take()));
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {}
            Err(e) => return Err(Stop::Failed(e.to_string())),
        }
        let stop = if cancel.load(Ordering::Relaxed) {
            Some(Stop::Cancelled)
        } else {
            (started.elapsed() > limit).then_some(Stop::TimedOut)
        };
        if let Some(stop) = stop {
            platform::process::kill_tree(&mut child);
            let _ = child.wait();
            return Err(stop);
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    // What the program left running must not keep the pipes open.
    platform::process::kill_tree(&mut child);
    let text = |t: std::thread::JoinHandle<String>| t.join().unwrap_or_default();
    Ok(Output { ok: status.success(), stdout: text(out), stderr: text(err) })
}
