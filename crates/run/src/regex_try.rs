//! Tries a regular expression in the project's own Python, so that what the panel shows is what
//! `re` does there. A pattern that takes forever is stopped.

use serde::{Deserialize, Serialize};
use std::ops::Range;
use std::path::Path;
use std::process::Stdio;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::Duration;

const SCRIPT: &str = include_str!("regex_try.py");
/// Matching this long means a pattern that backtracks without end.
pub const LIMIT: Duration = Duration::from_secs(2);
/// Starting Python: slow the first time on a busy machine.
const START: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Request {
    pub pattern: String,
    /// Letters of `re`'s flags: `IMSXA`.
    pub flags: String,
    /// A `bytes` pattern: the text is matched as UTF-8.
    pub bytes: bool,
    /// `match` or `fullmatch`: that one match instead of all of them.
    pub whole: Option<&'static str>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Matches {
    /// The name of every group; the first is the whole match.
    pub names: Vec<Option<String>>,
    /// The characters of every group of every match; `None`: the group took no part.
    pub matches: Vec<Vec<Option<Range<usize>>>>,
    /// There are more than those.
    pub more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// Python does not accept the pattern: its words, and the character it stopped at.
    Pattern(String, Option<usize>),
    TooSlow,
    /// Python did not run.
    Python(String),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Answer {
    Error { error: String, at: Option<usize> },
    Found { names: Vec<Option<String>>, matches: Vec<Vec<(i64, i64)>>, more: bool },
}

/// Runs `q` in `python`; blocks for as long as the matching takes, at most [`LIMIT`].
pub fn evaluate(python: &Path, q: &Request) -> Result<Matches, Failure> {
    let failed = |e: std::io::Error| Failure::Python(e.to_string());
    let mut cmd = platform::process::command(python);
    // Isolated and without site-packages: nothing of the project is imported.
    cmd.args(["-I", "-S", "-X", "utf8", "-c", SCRIPT]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(failed)?;
    platform::process::adopt(&child);
    let (Some(stdin), Some(stdout), Some(mut stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
        return Err(Failure::Python("no pipes".into()));
    };
    platform::process::feed_stdin(stdin, serde_json::to_vec(q).map_err(|e| Failure::Python(e.to_string()))?);
    let (tx, rx) = channel::<String>();
    let reader = std::thread::spawn(move || {
        use std::io::{BufRead, Read};
        let mut out = std::io::BufReader::new(stdout);
        let mut text = String::new();
        // The empty line first, then all the rest.
        if out.read_line(&mut text).is_ok() && tx.send(std::mem::take(&mut text)).is_ok() {
            let _ = out.read_to_string(&mut text);
            let _ = tx.send(text);
        }
    });
    let answer = rx.recv_timeout(START).and_then(|_| rx.recv_timeout(LIMIT));
    // Its end closes the pipes, and with them the reader.
    platform::process::kill_tree(&mut child);
    let _ = child.wait();
    let _ = reader.join();
    let text = match answer {
        Ok(t) => t,
        Err(RecvTimeoutError::Timeout) => return Err(Failure::TooSlow),
        Err(RecvTimeoutError::Disconnected) => String::new(),
    };
    match serde_json::from_str(&text) {
        Ok(Answer::Error { error, at }) => Err(Failure::Pattern(error, at)),
        Ok(Answer::Found { names, matches, more }) => {
            let group = |(a, b): (i64, i64)| (a >= 0).then_some(a as usize..b as usize);
            Ok(Matches { names, matches: matches.into_iter().map(|m| m.into_iter().map(group).collect()).collect(), more })
        }
        Err(e) => {
            let mut said = String::new();
            let _ = std::io::Read::read_to_string(&mut stderr, &mut said);
            Err(Failure::Python(said.lines().rfind(|l| !l.trim().is_empty()).map_or_else(|| e.to_string(), str::to_string)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn python() -> Option<std::path::PathBuf> {
        let found = crate::discover_all(Path::new(".")).into_iter().map(|i| i.path).find(|p| p.is_file());
        if found.is_none() {
            eprintln!("skipped: no Python");
        }
        found
    }

    fn q(pattern: &str, flags: &str, text: &str) -> Request {
        Request { pattern: pattern.into(), flags: flags.into(), bytes: false, whole: None, text: text.into() }
    }

    #[test]
    fn python_decides() {
        let Some(py) = python() else { return };
        // Look-behind, a back reference, a named group that takes no part, characters beyond ASCII.
        let m = evaluate(&py, &q(r"(?<=№)(\d)\1(?P<tail>x)?", "", "ї№11 😀№22x")).unwrap();
        assert_eq!(m.names, [None, None, Some("tail".into())]);
        assert_eq!(m.matches, [vec![Some(2..4), Some(2..3), None], vec![Some(7..10), Some(7..8), Some(9..10)]]);
        assert!(!m.more);
        assert_eq!(evaluate(&py, &q("^a$", "IM", "A\nb\na")).unwrap().matches.len(), 2);
        assert_eq!(evaluate(&py, &q("", "", "")).unwrap().matches, [vec![Some(0..0)]]);
        let many = evaluate(&py, &q("a", "", &"a".repeat(3000))).unwrap();
        assert_eq!((many.matches.len(), many.more), (1000, true));
        let bytes = Request { bytes: true, ..q("\\xd1.", "", "aї1") };
        assert_eq!(evaluate(&py, &bytes).unwrap().matches, [vec![Some(1..2)]]);
        assert_eq!(evaluate(&py, &Request { whole: Some("fullmatch"), ..q("a+", "", "aab") }).unwrap().matches.len(), 0);
        assert_eq!(evaluate(&py, &Request { whole: Some("match"), ..q("a+", "", "aab a") }).unwrap().matches, [vec![Some(0..2)]]);
    }

    #[test]
    fn mistakes_and_endless_ones() {
        let Some(py) = python() else { return };
        assert!(matches!(evaluate(&py, &q("a(b", "", "")), Err(Failure::Pattern(m, Some(1))) if m.contains("subpattern")));
        assert!(matches!(evaluate(&py, &q("(?P<1>a)", "", "")), Err(Failure::Pattern(..))));
        let t = std::time::Instant::now();
        assert_eq!(evaluate(&py, &q("(a+)+$", "", &format!("{}b", "a".repeat(60)))), Err(Failure::TooSlow));
        assert!(t.elapsed() < START + LIMIT);
        assert!(matches!(evaluate(Path::new("no-such-python"), &q("a", "", "")), Err(Failure::Python(_))));
    }
}
