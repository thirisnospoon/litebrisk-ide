//! `.env` files of a run configuration ("Paths to .env files"): `KEY=VALUE` lines
//! mixed into the run's environment before the configuration's own variables, which win.
//!
//! Syntax as python-dotenv reads it: `#` comments, blank lines, `export KEY=…`, values in
//! single quotes (literal), double quotes (`\n`, `\t`, `\"` escapes) or bare (trailing
//! ` # comment` dropped); `${VAR}` in double-quoted and bare values expands from earlier
//! lines, then from the environment.

use crate::{resolve, RunConfig};
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// The configuration's `.env` paths, resolved against the project.
pub fn paths(root: &Path, cfg: &RunConfig) -> Vec<PathBuf> {
    cfg.env_files.split(';').map(str::trim).filter(|p| !p.is_empty()).map(|p| resolve(root, p)).collect()
}

fn expand(v: &str, known: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = v;
    while let Some(i) = rest.find("${") {
        let Some(end) = rest[i + 2..].find('}') else { break };
        out.push_str(&rest[..i]);
        let name = &rest[i + 2..i + 2 + end];
        let (name, default) = name.split_once(":-").unwrap_or((name, ""));
        let val = known.get(name).cloned().or_else(|| std::env::var(name).ok()).filter(|v| !v.is_empty()).unwrap_or_else(|| default.to_string());
        out.push_str(&val);
        rest = &rest[i + 3 + end..];
    }
    out.push_str(rest);
    out
}

/// The variables of a `.env` text, in order.
pub fn parse(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for e in entries(text) {
        out.retain(|(k, _)| *k != e.key);
        out.push((e.key, e.value));
    }
    out
}

/// One `KEY=VALUE` of a `.env` text, a key given twice included.
struct Entry {
    key: String,
    value: String,
    line: usize,
}

fn entries(text: &str) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    let mut known: HashMap<String, String> = HashMap::new();
    let mut lines = text.lines().enumerate();
    while let Some((at, raw)) = lines.next() {
        let line = raw.trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").map(str::trim_start).unwrap_or(line);
        let Some((k, v)) = line.split_once('=') else { continue };
        let key = k.trim();
        if key.is_empty() || key.contains(char::is_whitespace) {
            continue;
        }
        let v = v.trim_start();
        let value = if let Some(body) = v.strip_prefix('\'') {
            // Literal; may span lines.
            let mut s = body.to_string();
            while !s.contains('\'') {
                match lines.next() {
                    Some((_, l)) => {
                        s.push('\n');
                        s.push_str(l);
                    }
                    None => break,
                }
            }
            s.split('\'').next().unwrap_or("").to_string()
        } else if let Some(body) = v.strip_prefix('"') {
            let mut s = body.to_string();
            let closed = |s: &str| {
                let mut esc = false;
                s.chars().any(|c| {
                    let end = c == '"' && !esc;
                    esc = c == '\\' && !esc;
                    end
                })
            };
            while !closed(&s) {
                match lines.next() {
                    Some((_, l)) => {
                        s.push('\n');
                        s.push_str(l);
                    }
                    None => break,
                }
            }
            let mut val = String::new();
            let mut chars = s.chars();
            while let Some(c) = chars.next() {
                match c {
                    '"' => break,
                    '\\' => match chars.next() {
                        Some('n') => val.push('\n'),
                        Some('t') => val.push('\t'),
                        Some('r') => val.push('\r'),
                        Some(o) => val.push(o),
                        None => {}
                    },
                    c => val.push(c),
                }
            }
            expand(&val, &known)
        } else {
            let bare = v.split(" #").next().unwrap_or(v).trim_end();
            expand(bare, &known)
        };
        known.insert(key.to_string(), value.clone());
        out.push(Entry { key: key.to_string(), value, line: at });
    }
    out
}

/// Where a variable is given a value. The value itself is left out: it may be a secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Defined {
    pub name: String,
    pub path: PathBuf,
    pub line: usize,
    /// The name's place in the line, in characters.
    pub cols: Range<usize>,
}

/// The variables a `.env` text defines and those its values take (`${X}`), which are no
/// definitions: (name, line, columns in characters, defined here).
pub fn names(text: &str) -> Vec<(String, usize, Range<usize>, bool)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    for e in entries(text) {
        let cols = key_cols(lines[e.line], &e.key);
        out.push((e.key, e.line, cols, true));
    }
    for (n, l) in lines.iter().enumerate().filter(|(_, l)| !l.trim_start().starts_with('#')) {
        for (i, _) in l.match_indices("${") {
            let name: String = l[i + 2..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            if !name.is_empty() && l[i..].contains('}') {
                let start = l[..i].chars().count() + 2;
                out.push((name.clone(), n, start..start + name.len(), false));
            }
        }
    }
    out
}

/// Where the key of a line is: before the `=`, after an `export`.
fn key_cols(line: &str, key: &str) -> Range<usize> {
    let end = line.find('=').map_or(0, |i| line[..i].trim_end().len());
    let start = line[..end].chars().count().saturating_sub(key.chars().count());
    start..start + key.chars().count()
}

/// `.env`, `.env.local`, `.envrc`, `dev.env`, `.flaskenv`.
pub fn is_env_file(path: &Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    name.starts_with(".env") || name.ends_with(".env") || name == ".flaskenv"
}

/// Folders deeper than this in the project are not looked into for `.env` files.
const MAX_DEPTH: usize = 3;
const MAX_FOLDERS: usize = 1000;
const MAX_FILE: u64 = 1 << 20;

/// The `.env` files of the project, the ones Git ignores included, and the variables they and
/// the files `extra` (of the run configurations) define. Reads the disk: for the background.
pub fn project_vars(root: &Path, extra: Vec<PathBuf>) -> (Vec<PathBuf>, Vec<Defined>) {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut folders = std::collections::VecDeque::from([(root.to_path_buf(), 0)]);
    let mut seen = 0;
    while let Some((dir, depth)) = folders.pop_front().filter(|_| seen < MAX_FOLDERS) {
        seen += 1;
        let Ok(list) = std::fs::read_dir(&dir) else { continue };
        for e in list.flatten() {
            let path = e.path();
            // Links are not followed: they may lead out of the project or in circles.
            match e.file_type() {
                Ok(t) if t.is_file() && is_env_file(&path) => files.push(path),
                Ok(t) if t.is_dir() && depth < MAX_DEPTH && !e.file_name().to_string_lossy().starts_with('.') && !project::is_excluded_dir(&path, root) => {
                    folders.push_back((path, depth + 1))
                }
                _ => {}
            }
        }
    }
    files.extend(extra);
    files.sort_by_key(|p| (p.components().count(), p.clone()));
    files.dedup();
    let mut vars = Vec::new();
    for path in &files {
        if std::fs::metadata(path).map_or(true, |m| m.len() > MAX_FILE) {
            continue;
        }
        let Ok(text) = std::fs::read(path) else { continue };
        let text = String::from_utf8_lossy(&text);
        let lines: Vec<&str> = text.lines().collect();
        for e in entries(&text) {
            vars.push(Defined { cols: key_cols(lines[e.line], &e.key), name: e.key, path: path.clone(), line: e.line });
        }
    }
    (files, vars)
}

/// All variables of the configuration's `.env` files (later files win). An error names a
/// file that cannot be read.
pub fn load(root: &Path, cfg: &RunConfig) -> Result<Vec<(String, String)>, String> {
    let mut out: Vec<(String, String)> = Vec::new();
    for p in paths(root, cfg) {
        let text = std::fs::read_to_string(&p).map_err(|e| format!("Cannot read the .env file {}: {e}", p.display()))?;
        for (k, v) in parse(&text) {
            out.retain(|(o, _)| *o != k);
            out.push((k, v));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_references() {
        let t = "# ${NO}\r\nexport A=1\r\nB = \"ї ${A} ${C:-x} ${open\"\r\n";
        let n: Vec<_> = names(t).into_iter().map(|(n, l, c, d)| (n, l, c.start, d)).collect();
        assert_eq!(n, [("A".to_string(), 1, 7, true), ("B".into(), 2, 0, true), ("A".into(), 2, 9, false), ("C".into(), 2, 14, false)]);
    }

    #[test]
    fn dotenv_syntax() {
        let t = "\u{feff}# comment\n\nA=1\nexport B = two words  # note\nC='lit ${A} # kept'\nD=\"x\\ny \\\"q\\\" ${A}\"\nE=${A}-${MISSING_VAR:-def}\nM=\"line1\nline2\"\nA=override\nbad line\n=nokey\n";
        let v: HashMap<String, String> = parse(t).into_iter().collect();
        assert_eq!(v["A"], "override");
        assert_eq!(v["B"], "two words");
        assert_eq!(v["C"], "lit ${A} # kept");
        assert_eq!(v["D"], "x\ny \"q\" 1");
        assert_eq!(v["E"], "1-def");
        assert_eq!(v["M"], "line1\nline2");
        assert_eq!(v.len(), 6);
    }

    #[test]
    fn names_of_a_project() {
        let dir = std::env::temp_dir().join(format!("litebrisk-envnames-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["app/deep/er/est", "node_modules", ".git"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        for (f, t) in [
            (".env", "# c\n export A = 1\nM='x\nN=2'\nB=2\nA=3\n"),
            (".env.example", "C=\n"),
            ("app/dev.env", "D=4\n"),
            ("app/deep/er/est/.env", "TOO_DEEP=1\n"),
            ("node_modules/.env", "X=1\n"),
            ("prod.txt", "P=1\n"),
            ("env.py", "E=1\n"),
        ] {
            std::fs::write(dir.join(f), t).unwrap();
        }
        let (files, vars) = project_vars(&dir, vec![dir.join("prod.txt"), dir.join(".env"), dir.join("missing")]);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(files.len(), 5);
        let got: Vec<_> = vars.iter().map(|v| (v.name.as_str(), v.line, v.cols.clone())).collect();
        assert_eq!(got, [("A", 1, 8..9), ("M", 2, 0..1), ("B", 4, 0..1), ("A", 5, 0..1), ("C", 0, 0..1), ("P", 0, 0..1), ("D", 0, 0..1)]);
    }

    #[test]
    fn files_resolve_and_merge() {
        let dir = std::env::temp_dir().join(format!("litebrisk-envfile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("cfg")).unwrap();
        std::fs::write(dir.join(".env"), "A=1\nB=2\n").unwrap();
        std::fs::write(dir.join("cfg").join("dev.env"), "B=dev\n").unwrap();
        let cfg = RunConfig { env_files: ".env; $PROJECT_DIR$/cfg/dev.env".into(), ..Default::default() };
        assert_eq!(load(&dir, &cfg).unwrap(), vec![("A".to_string(), "1".to_string()), ("B".to_string(), "dev".to_string())]);
        let missing = RunConfig { env_files: "nope.env".into(), ..Default::default() };
        assert!(load(&dir, &missing).unwrap_err().contains("nope.env"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
