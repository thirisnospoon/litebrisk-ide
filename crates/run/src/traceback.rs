//! The last Python traceback of a program's output, taken apart.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Traceback {
    /// Outermost first. The code of a frame is empty when Python could not show it.
    pub frames: Vec<TraceFrame>,
    /// The exception's class as printed: `KeyError`, `requests.exceptions.ConnectionError`.
    pub kind: String,
    /// May have several lines.
    pub message: String,
    /// All of it as printed, with the exceptions that led to this one.
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceFrame {
    pub file: String,
    /// 1-based.
    pub line: usize,
    pub function: String,
    pub code: String,
}

const HEADER: &str = "Traceback (most recent call last):";
/// Lines of an exception's message that are read.
const MAX_MESSAGE: usize = 50;

/// `File "a.py", line 3, in f`: the file, the line and, but for a syntax error, the function.
fn place(line: &str) -> Option<(String, usize, Option<String>)> {
    let rest = line.strip_prefix("  File \"")?;
    let (file, rest) = rest.split_once("\", line ")?;
    let (number, function) = match rest.split_once(", in ") {
        Some((n, f)) => (n, Some(f.to_string())),
        None => (rest, None),
    };
    Some((file.to_string(), number.trim().parse().ok()?, function))
}

/// `KeyError: 'x'`: the class and the message.
fn exception(line: &str) -> Option<(&str, &str)> {
    let (kind, message) = line.split_once(':').unwrap_or((line, ""));
    let name = |s: &str| !s.is_empty() && !s.starts_with(|c: char| c.is_ascii_digit()) && s.chars().all(|c| c.is_alphanumeric() || c == '_');
    (kind.split('.').all(name)).then(|| (kind, message.trim_start()))
}

/// Reads one traceback; `lines[0]` is the line after the header. Also returns the lines read.
fn read(lines: &[&str], indent: usize) -> Option<(Traceback, usize)> {
    let mut t = Traceback::default();
    let mut code_next = false;
    for (i, line) in lines.iter().enumerate() {
        let line = line.get(indent..).filter(|_| line[..indent].trim().is_empty())?;
        if let Some((file, number, function)) = place(line) {
            t.frames.push(TraceFrame { file, line: number, function: function.unwrap_or_default(), code: String::new() });
            code_next = true;
        } else if line.starts_with("    ") {
            // The source line, then marks under it.
            if let Some(f) = t.frames.last_mut().filter(|_| std::mem::take(&mut code_next)) {
                f.code = line.trim().to_string();
            }
        } else if !line.starts_with("  [Previous line repeated ") {
            let (kind, first) = exception(line)?;
            let mut message = first.to_string();
            let mut end = i + 1;
            for more in lines[end..].iter().take(MAX_MESSAGE) {
                let Some(more) = more.get(indent..).filter(|l| !l.trim().is_empty() && !l.starts_with(HEADER)) else { break };
                message.push('\n');
                message.push_str(more);
                end += 1;
            }
            (t.kind, t.message) = (kind.to_string(), message);
            return Some((t, end));
        }
    }
    None
}

/// The last traceback of `output`, when it is complete.
pub fn last(output: &str) -> Option<Traceback> {
    let lines: Vec<&str> = output.lines().map(str::trim_end).collect();
    let header = |i: usize| lines[i].trim_start() == HEADER;
    let Some(at) = (0..lines.len()).rev().find(|&i| header(i)) else {
        // A syntax error of the script itself has no header.
        let at = lines.iter().rposition(|l| place(l).is_some_and(|p| p.2.is_none()))?;
        let (mut t, end) = read(&lines[at..], 0)?;
        t.text = lines[at..at + end].join("\n");
        return matches!(t.kind.as_str(), "SyntaxError" | "IndentationError" | "TabError").then_some(t);
    };
    let indent = |i: usize| lines[i].len() - lines[i].trim_start().len();
    let (mut t, end) = read(&lines[at + 1..], indent(at))?;
    // The exceptions before it in a chain.
    let mut start = at;
    while let Some(joint) = start.checked_sub(2).filter(|&j| lines[start - 1].is_empty() && chained(lines[j])) {
        match (0..joint).rev().find(|&i| header(i)) {
            Some(i) if indent(i) == indent(at) => start = i,
            _ => break,
        }
    }
    t.text = lines[start..at + 1 + end].join("\n");
    Some(t)
}

fn chained(line: &str) -> bool {
    let line = line.trim();
    line == "During handling of the above exception, another exception occurred:" || line == "The above exception was the direct cause of the following exception:"
}

impl Traceback {
    /// A failed test's exception.
    pub fn of_test(error: &crate::test_error::TestError) -> Self {
        let frames = error.frames.iter().map(|f| TraceFrame { file: f.file.display().to_string(), line: f.line, function: f.name.clone(), code: f.code.clone() });
        let library = error.library.iter().map(|file| TraceFrame { file: file.clone(), line: 0, function: String::new(), code: String::new() });
        Traceback { frames: frames.chain(library).collect(), kind: error.kind.clone(), message: error.message.clone(), text: String::new() }
    }

    /// The class without its module.
    pub fn class(&self) -> &str {
        self.kind.rsplit('.').next().unwrap_or(&self.kind)
    }

    /// The first line of the message.
    pub fn first_line(&self) -> &str {
        self.message.lines().next().unwrap_or_default()
    }
}

/// Whether `file` belongs to the project at `root` and not to an environment in it.
pub fn in_project(root: &Path, file: &str) -> bool {
    let key = |s: &str| s.replace('\\', "/").to_lowercase();
    let base = format!("{}/", key(&root.to_string_lossy()).trim_end_matches('/'));
    key(file).starts_with(&base) && !crate::trace::is_library(&file.replace('\\', "/"))
}

/// `file` of a run in `cwd` as a full path (`python app.py` prints `app.py` in old versions).
pub fn full_path(cwd: &Path, file: &str) -> PathBuf {
    cwd.join(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_one_with_its_frames() {
        let t = last("start\nTraceback (most recent call last):\n  File \"C:\\my app\\a.py\", line 3, in <module>\n    f(1)\n    ~^^^\n  File \"C:\\my app\\a.py\", line 1, in f\n    return d[\"є\"]\n           ~^^^^^\nKeyError: 'є'\n\nProcess finished\n").unwrap();
        assert_eq!((t.kind.as_str(), t.message.as_str()), ("KeyError", "'є'"));
        assert_eq!(t.frames.len(), 2);
        assert_eq!(t.frames[1], TraceFrame { file: r"C:\my app\a.py".into(), line: 1, function: "f".into(), code: "return d[\"є\"]".into() });
        assert!(t.text.starts_with(HEADER) && t.text.ends_with("KeyError: 'є'"));
    }

    #[test]
    fn a_chain_is_kept_whole() {
        let one = |k: &str| format!("Traceback (most recent call last):\n  File \"a.py\", line 1, in f\n    x\n{k}: m\n");
        let t = last(&format!("{}\nother\n{}\nDuring handling of the above exception, another exception occurred:\n\n{}", one("OSError"), one("KeyError"), one("a.b.AppError"))).unwrap();
        assert_eq!((t.kind.as_str(), t.class()), ("a.b.AppError", "AppError"));
        assert!(t.text.contains("KeyError") && !t.text.contains("OSError"), "{}", t.text);
    }

    #[test]
    fn odd_shapes() {
        let syntax = last("  File \"a.py\", line 2\n    def f(\n         ^\nSyntaxError: '(' was never closed\n").unwrap();
        assert_eq!((syntax.kind.as_str(), syntax.frames[0].line), ("SyntaxError", 2));
        let indented = last("  Traceback (most recent call last):\n    File \"a.py\", line 1, in f\n      x\n  ValueError\n").unwrap();
        assert_eq!((indented.kind.as_str(), indented.message.as_str(), indented.frames[0].code.as_str()), ("ValueError", "", "x"));
        let repeated = last("Traceback (most recent call last):\n  File \"a.py\", line 1, in f\n    f()\n  [Previous line repeated 996 more times]\nRecursionError: maximum recursion depth exceeded\n").unwrap();
        assert_eq!(repeated.frames.len(), 1);
        let lines = last("Traceback (most recent call last):\n  File \"a.py\", line 1, in f\nValueError: one\ntwo\n\nthree").unwrap();
        assert_eq!((lines.message.as_str(), lines.first_line()), ("one\ntwo", "one"));
        // Not over yet, or not one at all.
        for none in ["", "Traceback (most recent call last):\n  File \"a.py\", line 1, in f\n    x\n", "Traceback (most recent call last):\nwhat is this\n", "KeyError: 1", "  File \"a.py\", line 2, in f\n    x\nKeyError: 1"] {
            assert_eq!(last(none), None, "{none:?}");
        }
    }

    #[test]
    fn files_of_the_project() {
        let root = Path::new("/home/x/shop");
        assert!(in_project(root, "/home/x/shop/a.py"));
        for not in ["/home/x/shop2/a.py", "/home/x/shop/.venv/lib/python3.12/site-packages/a.py", "/usr/lib/python3.12/a.py", "<string>", "a.py"] {
            assert!(!in_project(root, not), "{not}");
        }
    }
}
