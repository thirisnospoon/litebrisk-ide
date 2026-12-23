//! The arguments of a failed call, for a test that makes the same call. The hook in the program
//! (`stacks/crash.py`) keeps them when an exception ends it or is logged: as Python code, with a
//! marked place for what has none, in a folder of this run ([`attach`]).

use crate::as_code::{self, Import, Todo};
use crate::stacks::hook;
use crate::traceback::Traceback;
use crate::Command;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

const VAR: &str = "LITEBRISK_IDE_CRASHES";
const ROOT: &str = "LITEBRISK_IDE_ROOT";
/// The folder of a run whose window was closed without its end being seen goes after this time.
const OLD: Duration = Duration::from_secs(3 * 24 * 60 * 60);

/// A call of a function of the project.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Call {
    pub name: String,
    pub class: Option<String>,
    /// The code of the object whose method it is.
    pub subject: Option<String>,
    pub call: String,
    /// `async`, `generator` or nothing.
    pub kind: String,
    pub imports: Vec<Import>,
    pub todo: Vec<Todo>,
    /// Arguments the function gave another value to: that one is in the code.
    pub changed: Vec<String>,
    pub file: String,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Crash {
    /// The exception's class.
    pub error: String,
    /// The script that was run.
    pub main: String,
    /// The innermost line of the project it went through, 1-based.
    pub file: String,
    pub line: usize,
    /// The functions around that line, the innermost first.
    pub calls: Vec<Call>,
}

/// Makes the program `cmd` starts keep the arguments of failed calls.
pub fn attach(cmd: &mut Command, root: &Path) -> std::io::Result<()> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    hook::put_on_path(cmd)?;
    let all = hook::folder().join("crashes");
    sweep(&all, OLD);
    let dir = all.join(format!("{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    // One left by an earlier IDE with this process id.
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    cmd.env.insert(VAR.into(), dir.display().to_string());
    cmd.env.insert(ROOT.into(), root.display().to_string());
    Ok(())
}

fn sweep(all: &Path, old: Duration) {
    for e in std::fs::read_dir(all).into_iter().flatten().flatten() {
        if e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|a| a > old)) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// The folder of the run `cmd`, when it has the hook.
fn folder(cmd: &Command) -> Option<PathBuf> {
    // The variable can be the user's own: only a folder of the hook's is read or removed.
    cmd.env.get(VAR).map(PathBuf::from).filter(|d| d.parent() == Some(&hook::folder().join("crashes")))
}

pub(crate) fn has(cmd: &Command) -> bool {
    folder(cmd).is_some()
}

/// The run and its output are gone.
pub(crate) fn forget(cmd: &Command) {
    if let Some(dir) = folder(cmd) {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// What the hook kept of the exception `trace`: the last one of the same class at the same line.
pub fn of(cmd: &Command, trace: &Traceback) -> Option<Crash> {
    let mut notes: Vec<_> = std::fs::read_dir(folder(cmd)?).ok()?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
    notes.sort_by_key(|p| std::cmp::Reverse(p.metadata().and_then(|m| m.modified()).ok()));
    let class = trace.kind.rsplit('.').next()?;
    let same = |a: &str, b: &str| {
        let key = |s: &str| s.replace('\\', "/").to_lowercase();
        key(a) == key(b)
    };
    notes.iter().filter_map(|p| serde_json::from_str::<Crash>(&std::fs::read_to_string(p).ok()?).ok()).find(|c| {
        let full = |f: &str| crate::traceback::full_path(&cmd.cwd, f).display().to_string();
        !c.calls.is_empty() && c.error == class && trace.frames.iter().any(|f| f.line == c.line && same(&full(&f.file), &full(&c.file)))
    })
}

impl Crash {
    /// The call to test: the innermost whose arguments could all be written, else the innermost.
    pub fn call(&self) -> Option<&Call> {
        self.calls.iter().find(|c| c.todo.is_empty()).or(self.calls.first())
    }
}

impl Call {
    /// The body of the test, less its indentation, and its imports. `module`: what the script
    /// that was run is called when it is imported.
    pub fn body(&self, error: &str, module: &str) -> (Vec<String>, Vec<Import>) {
        let file = self.file.rsplit(['/', '\\']).next().unwrap_or_default();
        let mut lines = vec![format!("# From a run that ended with {error} at {file}:{}: the call fails until that is fixed.", self.line)];
        let mut imports: Vec<Import> = self.imports.iter().map(|Import(m, n, u)| Import(if m == "__main__" { module.into() } else { m.clone() }, n.clone(), u.clone())).collect();
        lines.extend(as_code::todo_lines(&self.todo));
        lines.extend(self.changed.iter().map(|a| format!("# The function gives another value to {a}: here is the one it had when it failed.")));
        lines.extend(self.subject.as_ref().map(|s| format!("subject = {s}")));
        lines.push(match self.kind.as_str() {
            "async" => {
                imports.push(Import("asyncio".into(), String::new(), "asyncio".into()));
                format!("asyncio.run({})", self.call)
            }
            // Nothing of a generator runs until it is asked for.
            "generator" => format!("list({})", self.call),
            _ => self.call.clone(),
        });
        (lines, imports)
    }
}

#[cfg(test)]
#[path = "crash_tests.rs"]
mod tests;
