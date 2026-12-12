//! Hunspell, which most distributions install with their dictionaries
//! (`/usr/share/hunspell`): English and the user's language (`$LANG`), checked together. One
//! `hunspell -a` process answers every question, kept from the first one on.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Mutex;

struct Checker {
    _child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

static CHECKER: Mutex<Option<Option<Checker>>> = Mutex::new(None);

const DICT_DIRS: &[&str] = &["/usr/share/hunspell", "/usr/share/myspell", "/usr/share/myspell/dicts"];

fn has_dict(name: &str) -> bool {
    DICT_DIRS.iter().any(|d| std::path::Path::new(d).join(format!("{name}.dic")).is_file())
}

/// `en_US` and the language of `$LANG` (`ru_RU.UTF-8` → `ru_RU`), those installed.
fn dictionaries() -> Vec<String> {
    let mut v: Vec<String> = ["en_US", "en_GB"].iter().find(|d| has_dict(d)).map(|d| vec![d.to_string()]).unwrap_or_default();
    if let Ok(lang) = std::env::var("LANG") {
        let l = lang.split(['.', '@']).next().unwrap_or("").to_string();
        if !l.is_empty() && !l.starts_with("en") && has_dict(&l) {
            v.push(l);
        }
    }
    v
}

fn start() -> Option<Checker> {
    let dicts = dictionaries();
    if dicts.is_empty() {
        return None;
    }
    let mut c = Command::new("hunspell");
    crate::process::no_window(&mut c);
    let mut child = c.args(["-a", "-i", "utf-8", "-d", &dicts.join(",")]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let input = child.stdin.take()?;
    let mut output = BufReader::new(child.stdout.take()?);
    // The banner line: `@(#) International Ispell Version …`.
    let mut banner = String::new();
    output.read_line(&mut banner).ok()?;
    banner.starts_with("@(#)").then_some(Checker { _child: child, input, output })
}

/// Hunspell's answer lines for one word: `*`, `+`, `-` known; `&` and `#` not (the first with
/// suggestions). The answer ends with an empty line.
fn ask(c: &mut Checker, word: &str) -> Option<Vec<String>> {
    // `^` keeps a word that starts with a command character from being one.
    writeln!(c.input, "^{}", word.replace(['\n', '\r'], " ")).ok()?;
    c.input.flush().ok()?;
    let mut lines = Vec::new();
    loop {
        let mut l = String::new();
        if c.output.read_line(&mut l).ok()? == 0 {
            return None;
        }
        let l = l.trim_end().to_string();
        if l.is_empty() {
            return Some(lines);
        }
        lines.push(l);
    }
}

fn with<T>(f: impl FnOnce(&mut Checker) -> Option<T>) -> Option<T> {
    let mut g = CHECKER.lock().unwrap_or_else(|e| e.into_inner());
    let slot = g.get_or_insert_with(start);
    let r = f(slot.as_mut()?);
    if r.is_none() {
        // The process died: start again next time.
        *g = None;
    }
    r
}

fn misspelled_in(lines: &[String]) -> bool {
    lines.iter().any(|l| l.starts_with('&') || l.starts_with('#'))
}

pub fn misspelled(words: &[String]) -> Vec<bool> {
    with(|c| words.iter().map(|w| ask(c, w).map(|l| misspelled_in(&l))).collect()).unwrap_or_else(|| vec![false; words.len()])
}

/// `& word 3 0: one, two, three`.
pub fn suggestions(word: &str, max: usize) -> Vec<String> {
    let lines = with(|c| ask(c, word)).unwrap_or_default();
    lines
        .iter()
        .find_map(|l| l.strip_prefix('&'))
        .and_then(|l| l.split_once(": "))
        .map(|(_, list)| list.split(", ").map(str::to_string).take(max).collect())
        .unwrap_or_default()
}

pub fn available() -> bool {
    with(|_| Some(())).is_some()
}

#[cfg(test)]
mod tests {
    #[test]
    fn answers_are_read() {
        assert!(super::misspelled_in(&["& helo 2 0: hello, help".into()]));
        assert!(!super::misspelled_in(&["*".into()]));
        if super::available() {
            assert_eq!(super::misspelled(&["hello".into(), "wrld".into()]), [false, true]);
            assert!(super::suggestions("wrld", 5).contains(&"world".to_string()));
        }
    }
}
