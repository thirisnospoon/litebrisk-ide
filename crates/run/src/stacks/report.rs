//! The stacks as text for the Threads tab.

use super::{Frame, Process, Stack};
use i18n::{tr, trf};
use std::path::Path;

/// Of a longer stack (an endless recursion) the ends are shown.
const TOP: usize = 40;
const BOTTOM: usize = 20;
/// A server can have thousands of tasks waiting.
const MAX_TASKS: usize = 200;

/// Whether `file` is the user's own: in the project, and not a package installed there.
fn own(file: &str, root: &str) -> bool {
    let file = file.replace('\\', "/").to_lowercase();
    // A program started as `python app.py` can name its file that way.
    let rel = match file.strip_prefix(root) {
        Some(rel) => rel,
        None if !file.contains(':') && !file.starts_with(['/', '<']) => &file,
        None => return false,
    };
    !rel.split('/').any(|p| matches!(p, "site-packages" | "dist-packages" | ".venv" | "venv" | "node_modules"))
}

/// One line without control characters: names come from the program.
fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

fn frame(out: &mut String, f: &Frame) {
    out.push_str(&format!("  File \"{}\", line {}, in {}\n", clean(&f.file), f.line, clean(&f.name)));
}

/// `first`, with what each thread did by the `second` look, a second later; `None`: the
/// program had ended by then. The user's own code comes first.
pub fn report(program: &str, first: &[Process], second: Option<&[Process]>, root: &Path) -> String {
    let root = format!("{}/", root.to_string_lossy().replace('\\', "/").trim_end_matches('/')).to_lowercase();
    let mut out = trf("What '{name}' is doing. The innermost call comes first.", &[("name", &clean(program))]) + "\n";
    if second.is_none() {
        out.push_str(tr("The program ended a moment later."));
        out.push('\n');
    }
    for p in first {
        if first.len() > 1 {
            out.push_str(&format!("\n{}\n", trf("Process {pid}", &[("pid", &p.pid.to_string())])));
        }
        let later = second.and_then(|s| s.iter().find(|s| s.pid == p.pid));
        let mut stacks: Vec<&Stack> = p.stacks.iter().collect();
        stacks.sort_by_key(|s| (s.task, !s.frames.iter().any(|f| own(&f.file, &root)), !s.main));
        let tasks = stacks.iter().filter(|s| s.task).count();
        let shown = stacks.len() - tasks.saturating_sub(MAX_TASKS);
        for s in &stacks[..shown] {
            out.push_str(&format!("\n{}{}\n", title(s), later.map_or(String::new(), |l| format!(" · {}", moved(s, l)))));
            if s.frames.is_empty() {
                out.push_str(&format!("  {}\n", tr("no Python code")));
            }
            if s.frames.len() <= TOP + BOTTOM {
                s.frames.iter().for_each(|f| frame(&mut out, f));
            } else {
                s.frames[..TOP].iter().for_each(|f| frame(&mut out, f));
                out.push_str(&format!("  {}\n", trf("… {n} more calls …", &[("n", &(s.frames.len() - TOP - BOTTOM).to_string())])));
                s.frames[s.frames.len() - BOTTOM..].iter().for_each(|f| frame(&mut out, f));
            }
        }
        if shown < stacks.len() {
            out.push_str(&format!("\n{}\n", trf("… and {n} more tasks", &[("n", &(stacks.len() - shown).to_string())])));
        }
    }
    out
}

fn title(s: &Stack) -> String {
    let name = clean(&s.name);
    match (s.task, s.main, name.is_empty()) {
        (true, _, true) => tr("Task").into(),
        (true, _, false) => trf("Task '{name}'", &[("name", &name)]),
        (false, true, _) => tr("Main thread").into(),
        (false, false, false) => trf("Thread '{name}'", &[("name", &name)]),
        (false, false, true) => trf("Thread {id}", &[("id", &s.id.to_string())]),
    }
}

fn moved(s: &Stack, later: &Process) -> &'static str {
    match later.stacks.iter().find(|l| l.id == s.id && l.task == s.task) {
        Some(l) if l.frames == s.frames => tr("at the same line a second later"),
        Some(_) => tr("it moves"),
        None => tr("it ended a second later"),
    }
}
