//! Git hooks and the pre-commit framework: what a failed hook printed, read as a list of
//! failures with their places in files; the hooks of `.pre-commit-config.yaml`; the
//! `pre-commit` program of a project.

use crate::find_links;
use std::path::{Path, PathBuf};

pub const CONFIG: &str = ".pre-commit-config.yaml";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    /// As printed: usually relative to the repository.
    pub path: String,
    /// From 1; the column is 0 when there is none.
    pub line: usize,
    pub col: usize,
    pub text: String,
}

/// A hook that did not pass.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Failure {
    /// Its name as pre-commit prints it; empty for output that is not pre-commit's.
    pub name: String,
    pub id: String,
    /// It changed files, which alone makes it fail.
    pub modified: bool,
    pub places: Vec<Place>,
    /// The first line that says something, for a failure without places.
    pub first: String,
}

/// `text` without terminal colors.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\x1b' {
            out.push(c);
        } else if it.next_if_eq(&'[').is_some() {
            while it.next().is_some_and(|c| !c.is_ascii_alphabetic()) {}
        }
    }
    out
}

/// `black........Failed` → the hook's name and whether it failed.
fn status_line(line: &str) -> Option<(&str, bool)> {
    let line = line.trim_end();
    let (head, failed) = match (line.strip_suffix("Failed"), line.strip_suffix("Passed").or(line.strip_suffix("Skipped"))) {
        (Some(h), _) => (h, true),
        (_, Some(h)) => (h, false),
        _ => return None,
    };
    // "(no files to check)" may stand before the status.
    let dots = head.find("...")?;
    let rest = head[dots..].trim_start_matches('.');
    (dots > 0 && (rest.is_empty() || rest.starts_with('('))).then_some((&head[..dots], failed))
}

/// Places in `lines`. The message stands after the place (`a.py:3:1: E501 …`), or on the line
/// before it (`--> a.py:3:1`). A path with spaces is told from words before a path by `is_file`.
fn places(lines: &[&str], is_file: &dyn Fn(&str) -> bool) -> Vec<Place> {
    let mut out: Vec<Place> = Vec::new();
    let mut before = "";
    for line in lines {
        let links = find_links(line);
        for l in &links {
            let after: String = line.chars().skip(l.cols.end).collect();
            let after = after.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ':' | '-' | ')' | ',')).trim_end();
            let text = if after.is_empty() { before } else { after };
            let before_path: String = line.chars().take(l.cols.start).collect();
            let whole = format!("{}{}", before_path.trim_start(), l.path);
            let path = if whole != l.path && is_file(&whole) { whole } else { l.path.clone() };
            let p = Place { path, line: l.line, col: l.col, text: text.to_string() };
            if !out.contains(&p) {
                out.push(p);
            }
        }
        if links.is_empty() && !line.trim().is_empty() {
            before = line.trim();
        }
    }
    out
}

/// What failed in the output of a hook. One without pre-commit's lines is a single failure.
/// `is_file` knows the paths of the repository.
pub fn failures(output: &str, is_file: &dyn Fn(&str) -> bool) -> Vec<Failure> {
    let output = plain(output);
    let lines: Vec<&str> = output.lines().collect();
    let mut found: Vec<(Failure, Vec<&str>)> = Vec::new();
    let mut in_failed = false;
    let mut framework = false;
    for line in &lines {
        if let Some((name, failed)) = status_line(line) {
            framework = true;
            in_failed = failed;
            if failed {
                found.push((Failure { name: name.to_string(), ..Default::default() }, Vec::new()));
            }
            continue;
        }
        let Some((f, said)) = found.last_mut().filter(|_| in_failed) else { continue };
        if let Some(id) = line.strip_prefix("- hook id: ") {
            f.id = id.trim().to_string();
        } else if line.starts_with("- files were modified by this hook") {
            f.modified = true;
        } else if !["- exit code: ", "- duration: "].iter().any(|p| line.starts_with(p)) {
            said.push(line);
        }
    }
    if !framework {
        found = vec![(Failure::default(), lines)];
    }
    found
        .into_iter()
        .map(|(mut f, said)| {
            f.places = places(&said, is_file);
            f.first = said.iter().map(|l| l.trim()).find(|l| !l.is_empty()).unwrap_or_default().to_string();
            f
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigMark {
    /// The `repos:` line: every hook.
    All,
    /// A hook, by its `id` (or `alias`, which is what `pre-commit run` takes too).
    Hook(String),
}

/// The lines of a `.pre-commit-config.yaml` that can be run.
pub fn config_marks(text: &str) -> Vec<(usize, ConfigMark)> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if line.trim_end() == "repos:" {
            out.push((n, ConfigMark::All));
            continue;
        }
        let Some(id) = line.trim_start().strip_prefix("- ").and_then(|l| l.trim_start().strip_prefix("id:")) else { continue };
        let id = id.split(" #").next().unwrap_or("").trim().trim_matches(['"', '\'']);
        // It becomes an argument of a command: only what an id looks like.
        if !id.is_empty() && !id.starts_with('-') && id.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.')) {
            out.push((n, ConfigMark::Hook(id.to_string())));
        }
    }
    out
}

/// The line of the hook `id` in the configuration (from 0).
pub fn hook_line(config: &str, id: &str) -> Option<usize> {
    config_marks(config).into_iter().find(|(_, m)| matches!(m, ConfigMark::Hook(h) if h == id)).map(|m| m.0)
}

/// The `pre-commit` program: of the project's interpreter, else on PATH. Looks at files only.
pub fn find_tool(python: Option<&Path>) -> Option<PathBuf> {
    let name = format!("pre-commit{}", std::env::consts::EXE_SUFFIX);
    // Restricted mode: the interpreter's folder may be the project's own.
    let own = python.and_then(Path::parent).filter(|_| !platform::trust::restricted());
    own.and_then(|dir| platform::python::Layout::host().tool_dirs(dir).into_iter().map(|d| d.join(&name)).find(|p| p.is_file()))
        .or_else(|| platform::process::on_path("pre-commit"))
}

/// The arguments that run `mark` on every file of the project.
pub fn run_args(mark: &ConfigMark) -> Vec<String> {
    let mut args = vec!["run".to_string()];
    if let ConfigMark::Hook(id) = mark {
        args.push(id.clone());
    }
    args.push("--all-files".into());
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUT: &str = "\
trim trailing whitespace.................................................Passed
black....................................................................\x1b[41mFailed\x1b[m
- hook id: black
- files were modified by this hook

reformatted a b.py

All done!
check yaml...........................................(no files to check)Skipped
ruff.....................................................................Failed
- hook id: ruff-check
- exit code: 1

src/a.py:3:1: E501 line too long (120 > 88)
F401 `os` imported but unused
 --> src/b.py:7:8
src/a.py:3:1: E501 line too long (120 > 88)
Found 2 errors.
mypy.....................................................................Passed
";

    #[test]
    fn output_of_pre_commit() {
        let f = failures(OUT, &|_| false);
        assert_eq!(f.iter().map(|f| (f.name.as_str(), f.id.as_str(), f.modified)).collect::<Vec<_>>(), [("black", "black", true), ("ruff", "ruff-check", false)]);
        assert!(f[0].places.is_empty() && f[0].first == "reformatted a b.py");
        let place = |p: &str, line, col, t: &str| Place { path: p.into(), line, col, text: t.into() };
        assert_eq!(f[1].places, [place("src/a.py", 3, 1, "E501 line too long (120 > 88)"), place("src/b.py", 7, 8, "F401 `os` imported but unused")]);
        assert_eq!(failures(&OUT.replace('\n', "\r\n"), &|_| false), f);
    }

    #[test]
    fn output_of_another_hook() {
        let f = failures("Перевірка...\napp.py:12: немає докстрінга 🙂\n", &|_| false);
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].name.as_str(), f[0].first.as_str()), ("", "Перевірка..."));
        assert_eq!(f[0].places, [Place { path: "app.py".into(), line: 12, col: 0, text: "немає докстрінга 🙂".into() }]);
        assert_eq!(failures("", &|_| false), [Failure::default()]);
        assert!(failures("only passed....................Passed\n", &|_| false).is_empty());
    }

    #[test]
    fn a_path_with_spaces() {
        let f = failures("  my dir/b é.py:2:5: F401 unused\nsee a.py:3\n", &|p| p == "my dir/b é.py");
        let found: Vec<_> = f[0].places.iter().map(|p| (p.path.as_str(), p.line, p.col, p.text.as_str())).collect();
        assert_eq!(found, [("my dir/b é.py", 2, 5, "F401 unused"), ("a.py", 3, 0, "")]);
    }

    #[test]
    fn marks_of_the_configuration() {
        let text = "# hooks\r\nrepos:\r\n- repo: https://example.com/x\r\n  rev: v1\r\n  hooks:\r\n  - id: black # formatter\r\n    -   id: 'ruff-check'\r\n  - id: --help\r\n  - id: a;b\r\n  # - id: off\r\n";
        assert_eq!(config_marks(text), [(1, ConfigMark::All), (5, ConfigMark::Hook("black".into())), (6, ConfigMark::Hook("ruff-check".into()))]);
        assert_eq!((hook_line(text, "ruff-check"), hook_line(text, "none")), (Some(6), None));
        assert!(config_marks("repos: [\n{{{").is_empty());
        assert_eq!(run_args(&ConfigMark::Hook("black".into())), ["run", "black", "--all-files"]);
    }
}
