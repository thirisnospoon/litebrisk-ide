//! An error as a Markdown message for a colleague or an issue tracker: the traceback, the code
//! around the failing lines and the versions, without secrets and without the user's name.
//! The message is in English whatever the language of the IDE is: its reader's is not known.

use crate::env::installed::{dist_for_module, Dist};
use crate::env::packages::normalize;
use crate::traceback::{full_path, in_project, TraceFrame, Traceback};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Lines shown before and after a failing one.
const AROUND: usize = 5;
/// Places of the project's code shown, the innermost ones.
const MAX_PLACES: usize = 3;
/// A longer traceback loses its middle.
const MAX_TRACE_LINES: usize = 100;
const MAX_PACKAGES: usize = 12;
const MAX_HEADLINE: usize = 200;

pub struct Input<'a> {
    pub trace: &'a Traceback,
    pub root: &'a Path,
    pub cwd: &'a Path,
    pub home: Option<&'a Path>,
    /// A file's text, `None` for one that is not to be shown or cannot be read.
    pub read: &'a dyn Fn(&Path) -> Option<String>,
    /// A line without the secrets in it, given the file it is from; the flag says that the
    /// text has a private key.
    pub mask: &'a dyn Fn(&str, Option<&Path>, bool) -> String,
    pub python: Option<&'a str>,
    /// What the run's Python has installed.
    pub dists: &'a HashMap<String, Dist>,
    pub system: &'a str,
}

/// The whole message.
pub fn message(i: &Input) -> String {
    let private = |text: &str| text.contains("PRIVATE KEY");
    let clean = |text: &str| {
        let pem = private(text);
        text.lines().map(|l| shorten(&(i.mask)(l, None, pem), i.root, i.home)).collect::<Vec<_>>().join("\n")
    };
    let t = i.trace;
    let places = places(i);
    let mut headline = t.kind.clone();
    if !t.first_line().is_empty() {
        headline = format!("{headline}: {}", clean(t.first_line()));
    }
    if headline.chars().count() > MAX_HEADLINE {
        headline = headline.chars().take(MAX_HEADLINE).chain(['…']).collect();
    }
    let mut out = format!("**{}**", code_span(&headline));
    if let Some((frame, file, _)) = places.last() {
        out.push_str(&format!(" at {}", place(frame, &shorten(file, i.root, i.home))));
    }
    out.push_str("\n\n");
    push_block(&mut out, "text", &clean(&middle_out(&trace_text(t))));
    for (frame, file, text) in &places {
        let path = full_path(i.cwd, file);
        let pem = private(text);
        out.push_str(&format!("{}:\n\n", place(frame, &shorten(file, i.root, i.home))));
        push_block(&mut out, "python", &excerpt(text, frame.line, &|l| shorten(&(i.mask)(l, Some(&path), pem), i.root, i.home)));
    }
    if let Some(v) = i.python.filter(|v| !v.is_empty()) {
        out.push_str(&format!("- Python {v}\n"));
    }
    let packages = packages(t, places.last().map(|p| p.2.as_str()), i.dists);
    if !packages.is_empty() {
        let list: Vec<String> = packages.into_iter().map(|(name, version)| format!("{name} {version}").trim_end().to_string()).collect();
        out.push_str(&format!("- {}\n", list.join(", ")));
    }
    out.push_str(&format!("- {}\n", i.system));
    out
}

fn place(frame: &TraceFrame, file: &str) -> String {
    let function = if frame.function.is_empty() || frame.function == "<module>" { String::new() } else { format!(" in {}", code_span(&frame.function)) };
    format!("{} line {}{function}", code_span(&file.replace('\\', "/")), frame.line)
}

/// The project's frames whose code can be shown, outermost first, each line once.
fn places<'a>(i: &'a Input) -> Vec<(&'a TraceFrame, String, String)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for f in i.trace.frames.iter().rev().filter(|f| f.line > 0) {
        let path = full_path(i.cwd, &f.file);
        let file = path.display().to_string();
        if out.len() == MAX_PLACES || !in_project(i.root, &file) || !seen.insert((file.clone(), f.line)) {
            continue;
        }
        // Another line than the one that ran: the file has changed since.
        let same = |text: &String| text.lines().nth(f.line - 1).is_some_and(|l| f.code.is_empty() || l.trim() == f.code.trim());
        if let Some(text) = (i.read)(&path).filter(same) {
            out.push((f, file, text));
        }
    }
    out.reverse();
    out
}

/// The lines around `line` (1-based) with their numbers, less the indentation they share.
fn excerpt(text: &str, line: usize, clean: &dyn Fn(&str) -> String) -> String {
    let first = line.saturating_sub(AROUND).max(1);
    let lines: Vec<String> = text.lines().skip(first - 1).take(line + AROUND + 1 - first).map(|l| clean(&l.replace('\t', "    "))).collect();
    let indent = |l: &String| l.len() - l.trim_start_matches(' ').len();
    let shared = lines.iter().filter(|l| !l.trim().is_empty()).map(indent).min().unwrap_or(0);
    let width = (first + lines.len()).to_string().len();
    let row = |(n, l): (usize, &String)| {
        let mark = if first + n == line { '>' } else { ' ' };
        format!("{mark} {:>width$} | {}", first + n, l.get(shared..).unwrap_or_default()).trim_end().to_string()
    };
    lines.iter().enumerate().map(row).collect::<Vec<_>>().join("\n")
}

fn trace_text(t: &Traceback) -> String {
    if !t.text.is_empty() {
        return t.text.clone();
    }
    // A failed test's: only its frames are kept.
    let mut out = String::from("Traceback (most recent call last):\n");
    for f in t.frames.iter().filter(|f| f.line > 0) {
        let function = if f.function.is_empty() { String::new() } else { format!(", in {}", f.function) };
        out.push_str(&format!("  File \"{}\", line {}{function}\n", f.file, f.line));
        if !f.code.is_empty() {
            out.push_str(&format!("    {}\n", f.code.trim()));
        }
    }
    out.push_str(&t.kind);
    if !t.message.is_empty() {
        out.push_str(&format!(": {}", t.message));
    }
    out
}

fn middle_out(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= MAX_TRACE_LINES {
        return text.to_string();
    }
    let (head, tail) = (MAX_TRACE_LINES / 4, MAX_TRACE_LINES * 3 / 4);
    let left_out = format!("  ... {} lines left out ...", lines.len() - head - tail);
    let kept = lines[..head].iter().copied().chain([left_out.as_str()]).chain(lines[lines.len() - tail..].iter().copied());
    kept.collect::<Vec<_>>().join("\n")
}

/// The longest run of backticks in `text`.
fn ticks(text: &str) -> usize {
    text.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

/// A fenced block nothing in `text` can close.
fn push_block(out: &mut String, lang: &str, text: &str) {
    let fence = "`".repeat((ticks(text) + 1).max(3));
    out.push_str(&format!("{fence}{lang}\n{text}\n{fence}\n\n"));
}

fn code_span(text: &str) -> String {
    let tick = "`".repeat(ticks(text) + 1);
    let pad = if text.starts_with('`') || text.ends_with('`') { " " } else { "" };
    format!("{tick}{pad}{text}{pad}{tick}")
}

/// The packages that have to do with the error: those the traceback goes through, then those
/// the failing file imports.
fn packages(t: &Traceback, source: Option<&str>, dists: &HashMap<String, Dist>) -> Vec<(String, String)> {
    let through = t.frames.iter().rev().filter_map(|f| {
        let file = f.file.replace('\\', "/");
        let (_, rest) = file.rsplit_once("/site-packages/").or_else(|| file.rsplit_once("/dist-packages/"))?;
        Some(rest.split('/').next()?.trim_end_matches(".py").to_string())
    });
    let imported = source.into_iter().flat_map(imports);
    let mut out: Vec<(String, String)> = Vec::new();
    for module in through.chain(imported) {
        let name = normalize(&dist_for_module(&module));
        if let Some(d) = dists.get(&name).filter(|_| out.len() < MAX_PACKAGES && !out.iter().any(|(n, _)| *n == name)) {
            out.push((name, d.version.clone()));
        }
    }
    out
}

/// The modules named by the import lines of `source`.
fn imports(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in source.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("from ") {
            out.extend(rest.split_whitespace().next().filter(|m| !m.starts_with('.')).map(str::to_string));
        } else if let Some(rest) = line.strip_prefix("import ") {
            out.extend(rest.split('#').next().unwrap_or_default().split(',').filter_map(|m| m.split_whitespace().next()).map(str::to_string));
        }
    }
    out
}

/// `text` with paths in the project made relative to it, the home folder as `~` and the name
/// after `Users` or `home` in other paths as `<user>`.
pub fn shorten(text: &str, root: &Path, home: Option<&Path>) -> String {
    let mut out = replace_folder(text, root, Folder::Project);
    if let Some(home) = home {
        out = replace_folder(&out, home, Folder::Home);
    }
    hide_user(&out)
}

#[derive(Clone, Copy, PartialEq)]
enum Folder {
    Project,
    Home,
}

fn is_separator(c: char) -> bool {
    c == '/' || c == '\\'
}

fn is_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-')
}

/// Where `folder` ends in `text` when it starts at `at`. Separators match in either form and
/// doubled, as a `repr` prints them.
fn folder_at(text: &[char], at: usize, folder: &[char], any_case: bool) -> Option<usize> {
    let mut i = at;
    for &c in folder {
        let t = *text.get(i)?;
        if is_separator(c) {
            if !is_separator(t) {
                return None;
            }
            while text.get(i).is_some_and(|c| is_separator(*c)) {
                i += 1;
            }
        } else if t == c || (any_case && t.to_lowercase().eq(c.to_lowercase())) {
            i += 1;
        } else {
            return None;
        }
    }
    // `/home/ann` is not the start of `/home/anna` or `/home/ann.old`.
    let part_of_name = |i: usize| text.get(i).is_some_and(|&c| is_name(c) || (c == '.' && text.get(i + 1).is_some_and(|&n| is_name(n))));
    (!part_of_name(i)).then_some(i)
}

fn replace_folder(text: &str, folder: &Path, kind: Folder) -> String {
    let folder = folder.to_string_lossy();
    let folder: Vec<char> = folder.trim_end_matches(is_separator).chars().collect();
    // A project at the root of a drive has nothing to hide.
    if folder.iter().filter(|c| is_separator(**c)).count() == 0 || !folder.iter().any(|c| is_name(*c)) {
        return text.to_string();
    }
    let any_case = folder.get(1) == Some(&':');
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let starts = i == 0 || !is_name(chars[i - 1]);
        let Some(end) = starts.then(|| folder_at(&chars, i, &folder, any_case)).flatten() else {
            out.push(chars[i]);
            i += 1;
            continue;
        };
        i = end;
        match kind {
            Folder::Home => out.push('~'),
            Folder::Project => {
                while chars.get(i).is_some_and(|c| is_separator(*c)) {
                    i += 1;
                }
                if i == end {
                    out.push('.');
                }
            }
        }
    }
    out
}

/// Another account's folder, or this one's on another machine or in another spelling.
fn hide_user(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        match user_at(&chars, i) {
            Some((name, end)) => {
                out.extend(&chars[i..name]);
                out.push_str("<user>");
                i = end;
            }
            None => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    out
}

/// The range of the user's name when the folder of the users starts at `at` with its separator.
fn user_at(c: &[char], at: usize) -> Option<(usize, usize)> {
    if !is_separator(c[at]) || (at > 0 && is_separator(c[at - 1])) {
        return None;
    }
    let skip = |mut i: usize| {
        while c.get(i).is_some_and(|c| is_separator(*c)) {
            i += 1;
        }
        i
    };
    let start = skip(at);
    let word = |w: &str| c.get(start..start + w.len()).is_some_and(|s| s.iter().zip(w.chars()).all(|(a, b)| a.eq_ignore_ascii_case(&b)));
    let end = ["users", "home"].iter().find(|w| word(w)).map(|w| start + w.len())?;
    // The start of a path: nothing before it, a drive (`C:`), or a drive as Git Bash and
    // mounts have it (`/c`, `/mnt/c`). `site.com/home/page` is none of these.
    let before = &c[..at];
    let drive = |b: &[char]| b.last().is_some_and(char::is_ascii_alphabetic) && b.len() >= 2 && is_separator(b[b.len() - 2]);
    let rooted = match before.last() {
        None => true,
        Some(':') => before.len() >= 2 && before[before.len() - 2].is_ascii_alphabetic(),
        Some(_) if drive(before) => {
            let rest: String = before[..before.len() - 2].iter().collect();
            rest.ends_with("/mnt") || !rest.ends_with(|c: char| is_name(c) || c == '.')
        }
        Some(&b) => !is_name(b) && b != '.' && b != '~',
    };
    let name = skip(end);
    if !rooted || name == end {
        return None;
    }
    let ends = |ch: &char| is_separator(*ch) || matches!(ch, '"' | '\'' | '<' | '>' | '|' | ':' | '*' | '?' | '\n' | ')' | ',');
    let mut stop = name + c[name..].iter().position(ends).unwrap_or(c.len() - name);
    // A name with a space is one only when the path goes on after it.
    if !c.get(stop).is_some_and(|c| is_separator(*c)) {
        stop = name + c[name..stop].iter().position(|c| c.is_whitespace()).unwrap_or(stop - name);
    }
    (stop > name).then_some((name, stop))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::traceback::last;

    fn short(text: &str) -> String {
        shorten(text, Path::new(r"C:\Users\Іван Bo\my shop"), Some(Path::new(r"C:\Users\Іван Bo")))
    }

    #[test]
    fn paths_say_nothing_about_the_user() {
        for (text, expected) in [
            (r#"File "C:\Users\Іван Bo\my shop\app\a.py", line 1"#, r#"File "app\a.py", line 1"#),
            (r"cwd is C:\Users\Іван Bo\my shop", "cwd is ."),
            (r"'C:\\Users\\Іван Bo\\my shop\\x.txt'", "'x.txt'"),
            ("file:///c:/users/іван bo/my shop/x.txt", "file:///x.txt"),
            (r"C:\Users\Іван Bo\AppData\x", r"~\AppData\x"),
            (r"C:\Users\Іван Bo\my shop2\x", r"~\my shop2\x"),
            (r"C:\Users\other man\x.py", r"C:\Users\<user>\x.py"),
            (r"D:\\Users\\bob\\x", r"D:\\Users\\<user>\\x"),
            ("/home/bob/x and /Users/ann", "/home/<user>/x and /Users/<user>"),
            ("/c/Users/bob/x /mnt/c/Users/bob", "/c/Users/<user>/x /mnt/c/Users/<user>"),
            ("no home for /home/bob today", "no home for /home/<user> today"),
            ("https://site.com/home/page and api/users/42", "https://site.com/home/page and api/users/42"),
            ("", ""),
        ] {
            assert_eq!(short(text), expected, "{text}");
        }
        // Case matters outside Windows, and a root folder is left alone.
        assert_eq!(shorten("/srv/App/x /srv/app/x /srv/app.old", Path::new("/srv/app"), None), "/srv/App/x x /srv/app.old");
        assert_eq!(shorten("/etc/x", Path::new("/"), None), "/etc/x");
    }

    fn input<'a>(trace: &'a Traceback, read: &'a dyn Fn(&Path) -> Option<String>, dists: &'a HashMap<String, Dist>) -> Input<'a> {
        let mask = &|l: &str, _: Option<&Path>, _: bool| l.replace("hunter22", "••••••••");
        Input { trace, root: Path::new("/home/ann/shop"), cwd: Path::new("/home/ann/shop"), home: Some(Path::new("/home/ann")), read, mask, python: Some("3.12.1"), dists, system: "Linux" }
    }

    #[test]
    fn the_whole_message() {
        let t = last("Traceback (most recent call last):\n  File \"/home/ann/shop/a.py\", line 3, in load\n    connect(\"hunter22\")\n  File \"/usr/lib/python3/x.py\", line 9, in connect\n    raise E\nValueError: bad ```hunter22```\n").unwrap();
        let read = |p: &Path| p.ends_with("a.py").then(|| "import os\r\ndef load():\r\n\tconnect(\"hunter22\")\r\n".to_string());
        let text = message(&input(&t, &read, &HashMap::new()));
        assert_eq!(
            text,
            "**```` ValueError: bad ```••••••••``` ````** at `a.py` line 3 in `load`\n\n````text\nTraceback (most recent call last):\n  File \"a.py\", line 3, in load\n    connect(\"••••••••\")\n  File \"/usr/lib/python3/x.py\", line 9, in connect\n    raise E\nValueError: bad ```••••••••```\n````\n\n`a.py` line 3 in `load`:\n\n```python\n  1 | import os\n  2 | def load():\n> 3 |     connect(\"••••••••\")\n```\n\n- Python 3.12.1\n- Linux\n"
        );
    }

    #[test]
    fn a_changed_or_missing_file_is_not_shown() {
        let t = last("Traceback (most recent call last):\n  File \"/home/ann/shop/a.py\", line 1, in load\n    f()\nKeyError\n").unwrap();
        for read in [&(|_: &Path| None) as &dyn Fn(&Path) -> Option<String>, &|_: &Path| Some("g()".into()), &|_: &Path| Some(String::new())] {
            let text = message(&input(&t, read, &HashMap::new()));
            assert!(text.starts_with("**`KeyError`**\n") && !text.contains("```python"), "{text}");
        }
    }

    #[test]
    fn a_long_traceback_loses_its_middle() {
        let text = (0..500).map(|i| i.to_string()).collect::<Vec<_>>().join("\n");
        let short = middle_out(&text);
        assert_eq!(short.lines().count(), MAX_TRACE_LINES + 1);
        assert!(short.contains("... 400 lines left out ...") && short.starts_with("0\n") && short.ends_with("\n499"));
    }

    #[test]
    fn imported_modules() {
        assert_eq!(imports("import os, yaml as y  # x\nfrom a.b import c\nfrom . import d\n    import z\nimportant = 1"), ["os", "yaml", "a.b", "z"]);
    }
}
