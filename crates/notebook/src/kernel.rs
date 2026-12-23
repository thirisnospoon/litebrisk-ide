//! A notebook's kernel: the project interpreter running `kernel_bridge.py`, which starts an
//! IPython kernel of the same interpreter through `jupyter_client` and relays it as JSON
//! lines. Litebrisk IDE itself speaks no ZeroMQ; the interpreter needs `ipykernel` (which brings
//! `jupyter_client`), and says so when it lacks it.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::{channel, Receiver};

use serde_json::Value;

const BRIDGE: &str = include_str!("kernel_bridge.py");

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The interpreter lacks this package (`ipykernel`).
    Missing(String),
    /// The kernel answers; the interpreter's version.
    Ready(String),
    Started {
        id: u64,
        count: Option<u64>,
    },
    Output {
        id: u64,
        output: Value,
    },
    Clear {
        id: u64,
        wait: bool,
    },
    /// `status`: "ok", "error" or "aborted" (not run: an earlier cell failed, or a restart).
    Done {
        id: u64,
        status: String,
    },
    /// A debugger can attach on `port` to debug cell `id`; the file name each cell's code
    /// runs under.
    Debug {
        id: u64,
        port: u16,
        files: Vec<(u64, PathBuf)>,
    },
    /// Cell `id` cannot be debugged: a package is missing, or why.
    DebugFail {
        id: u64,
        missing: Option<String>,
        message: String,
    },
    /// Names for [`Kernel::complete`]: each with its type, to replace `start..end` (characters
    /// of the code sent).
    Complete {
        id: u64,
        start: usize,
        end: usize,
        items: Vec<(String, String)>,
    },
    /// The answer to [`Kernel::evaluate`], as the helper's `evaluate` made it.
    Value {
        id: u64,
        value: Value,
    },
    Restarted,
    /// The kernel process ended on its own (a crash, `os._exit`, out of memory).
    Died,
    /// The bridge could not do something; the message is for the user.
    Fail(String),
    /// Text the bridge or the kernel's launcher wrote to stderr.
    Stderr(String),
    /// The bridge exited (with its exit code).
    Exited(Option<i32>),
}

pub struct Kernel {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Event>,
    exited: bool,
}

impl Kernel {
    /// Starts the bridge with `python` in `cwd`; `env` is added to Litebrisk IDE's environment.
    pub fn start(python: &Path, cwd: &Path, env: &HashMap<String, String>) -> std::io::Result<Kernel> {
        let mut cmd = std::process::Command::new(python);
        cmd.args(["-u", "-X", "utf8", "-c", BRIDGE])
            .current_dir(cwd)
            .envs(env)
            .env("PYTHONIOENCODING", "utf-8")
            .env("PYTHONUNBUFFERED", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        platform::process::no_window(&mut cmd);
        let mut child = cmd.spawn()?;
        platform::process::adopt(&child);
        let (Some(stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
            platform::process::kill_tree(&mut child);
            return Err(std::io::Error::other("the kernel's pipes are missing"));
        };
        let (tx, rx) = channel();
        let tx2 = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if let Some(e) = parse_event(&line) {
                    if tx.send(e).is_err() {
                        return;
                    }
                }
            }
        });
        std::thread::spawn(move || {
            let mut r = stderr;
            let mut buf = [0u8; 4096];
            loop {
                match r.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx2.send(Event::Stderr(String::from_utf8_lossy(&buf[..n]).into_owned())).is_err() {
                            return;
                        }
                    }
                }
            }
        });
        Ok(Kernel { child, stdin, rx, exited: false })
    }

    fn send(&mut self, v: Value) -> std::io::Result<()> {
        let mut line = v.to_string();
        line.push('\n');
        self.stdin.write_all(line.as_bytes())?;
        self.stdin.flush()
    }

    /// Queues a cell; its events carry `id`.
    pub fn execute(&mut self, id: u64, code: &str) -> std::io::Result<()> {
        self.send(serde_json::json!({ "op": "execute", "id": id, "code": code }))
    }

    /// Gets the kernel ready for a debugger, to debug cell `id`; answered with
    /// [`Event::Debug`] or [`Event::DebugFail`]. `cells`: the code cells as they are now.
    pub fn debug(&mut self, id: u64, cells: &[(u64, String)]) -> std::io::Result<()> {
        let cells: Vec<Value> = cells.iter().map(|(id, code)| serde_json::json!({ "id": id, "code": code })).collect();
        self.send(serde_json::json!({ "op": "debug", "id": id, "cells": cells }))
    }

    /// Asks for the names the running kernel knows at `pos` (characters) of `code`; answered
    /// with [`Event::Complete`], once the kernel is idle.
    pub fn complete(&mut self, id: u64, code: &str, pos: usize) -> std::io::Result<()> {
        self.send(serde_json::json!({ "op": "complete", "id": id, "code": code, "pos": pos }))
    }

    /// Runs `code` with the notebook's variables, without a cell and an output, for its value;
    /// `helper` is the Python source of `evaluate(code, ns, name)`, whose answer comes back in
    /// [`Event::Value`].
    pub fn evaluate(&mut self, id: u64, code: &str, helper: &str) -> std::io::Result<()> {
        self.send(serde_json::json!({ "op": "eval", "id": id, "code": code, "helper": helper }))
    }

    pub fn interrupt(&mut self) -> std::io::Result<()> {
        self.send(serde_json::json!({ "op": "interrupt" }))
    }

    pub fn restart(&mut self) -> std::io::Result<()> {
        self.send(serde_json::json!({ "op": "restart" }))
    }

    /// Events that arrived since the last call; `Exited` once the bridge is gone.
    pub fn events(&mut self) -> Vec<Event> {
        let mut v: Vec<Event> = self.rx.try_iter().collect();
        if !self.exited && matches!(self.child.try_wait(), Ok(Some(_))) {
            self.exited = true;
            std::thread::sleep(std::time::Duration::from_millis(20));
            v.extend(self.rx.try_iter());
            v.push(Event::Exited(self.child.try_wait().ok().flatten().and_then(|s| s.code())));
        }
        v
    }

    pub fn exited(&self) -> bool {
        self.exited
    }

    /// The bridge's process; the kernel is its child.
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Stops the bridge and the kernel with everything the cells started.
    pub fn kill(&mut self) {
        let _ = self.send(serde_json::json!({ "op": "shutdown" }));
        platform::process::kill_tree(&mut self.child);
        let _ = self.child.wait();
    }
}

impl Drop for Kernel {
    fn drop(&mut self) {
        self.kill();
    }
}

/// One line the bridge printed; None for anything that is not an event.
pub fn parse_event(line: &str) -> Option<Event> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let id = || v.get("id").and_then(Value::as_u64);
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    Some(match v.get("ev")?.as_str()? {
        "missing" => Event::Missing(s("module")),
        "ready" => Event::Ready(s("python")),
        "started" => Event::Started { id: id()?, count: v.get("count").and_then(Value::as_u64) },
        "output" => Event::Output { id: id()?, output: v.get("output")?.clone() },
        "clear" => Event::Clear { id: id()?, wait: v.get("wait").and_then(Value::as_bool).unwrap_or(false) },
        "done" => Event::Done { id: id()?, status: s("status") },
        "debug" => Event::Debug {
            id: id()?,
            port: v.get("port").and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok())?,
            files: v
                .get("files")
                .and_then(Value::as_array)?
                .iter()
                .filter_map(|f| Some((f.get("id")?.as_u64()?, PathBuf::from(f.get("path")?.as_str()?))))
                .collect(),
        },
        "debug_fail" => Event::DebugFail { id: id()?, missing: v.get("module").and_then(Value::as_str).map(str::to_string), message: s("message") },
        "complete" => {
            let n = |k: &str| v.get(k).and_then(Value::as_u64).map(|n| n as usize);
            let items = v.get("items").and_then(Value::as_array)?.iter();
            let items = items.filter_map(|i| Some((i.get(0)?.as_str()?.to_string(), i.get(1)?.as_str()?.to_string()))).collect();
            Event::Complete { id: id()?, start: n("start")?, end: n("end")?, items }
        }
        "value" => Event::Value { id: id()?, value: v.get("value")?.clone() },
        "restarted" => Event::Restarted,
        "died" => Event::Died,
        "fail" => Event::Fail(s("message")),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events() {
        assert_eq!(parse_event(r#"{"ev": "ready", "python": "3.12.1"}"#), Some(Event::Ready("3.12.1".into())));
        assert_eq!(parse_event(r#"{"ev": "started", "id": 4, "count": 2}"#), Some(Event::Started { id: 4, count: Some(2) }));
        assert_eq!(parse_event(r#"{"ev": "started", "id": 4, "count": null}"#), Some(Event::Started { id: 4, count: None }));
        assert_eq!(parse_event(r#"{"ev": "done", "id": 4, "status": "error"}"#), Some(Event::Done { id: 4, status: "error".into() }));
        assert_eq!(parse_event(r#"{"ev": "missing", "module": "ipykernel"}"#), Some(Event::Missing("ipykernel".into())));
        assert_eq!(parse_event(r#"{"ev": "clear", "id": 1, "wait": true}"#), Some(Event::Clear { id: 1, wait: true }));
        assert!(matches!(parse_event(r#"{"ev": "output", "id": 1, "output": {"output_type": "stream"}}"#), Some(Event::Output { id: 1, .. })));
        assert_eq!(
            parse_event(r#"{"ev": "debug", "id": 7, "port": 5678, "files": [{"id": 3, "path": "/tmp/1.py"}]}"#),
            Some(Event::Debug { id: 7, port: 5678, files: vec![(3, "/tmp/1.py".into())] })
        );
        assert_eq!(
            parse_event(r#"{"ev": "debug_fail", "id": 7, "module": null, "message": "no"}"#),
            Some(Event::DebugFail { id: 7, missing: None, message: "no".into() })
        );
        assert_eq!(
            parse_event(r#"{"ev": "complete", "id": 5, "start": 3, "end": 4, "items": [["city", "instance"], ["x"], 1]}"#),
            Some(Event::Complete { id: 5, start: 3, end: 4, items: vec![("city".into(), "instance".into())] })
        );
        assert_eq!(parse_event(r#"{"ev": "value", "id": 6, "value": {"kind": "none"}}"#), Some(Event::Value { id: 6, value: serde_json::json!({"kind": "none"}) }));
        assert_eq!(parse_event("stray print"), None);
        assert_eq!(parse_event(r#"{"ev": "done"}"#), None);
        assert_eq!(parse_event(r#"{"ev": "later"}"#), None);
    }
}
