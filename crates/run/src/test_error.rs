//! A failed test in the code: the exception the runner reported, the line it belongs to and
//! the short reason that stands after that line ("expected 5, got 4").

use serde::Deserialize;
use std::path::{Path, PathBuf};

/// The exception that failed a test, from `error_info` of `litebrisk_pytest.py`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct TestError {
    /// The class: `AssertionError`.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub message: String,
    /// Outermost first, without the standard library and installed packages.
    #[serde(default)]
    pub frames: Vec<Frame>,
    /// The library file that raised it, when the last of `frames` only called it.
    #[serde(default)]
    pub library: Option<String>,
    /// The parameters of a unittest subtest: `(i=3)`.
    #[serde(default)]
    pub label: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Frame {
    pub file: PathBuf,
    /// 1-based.
    pub line: usize,
    /// The function.
    #[serde(default)]
    pub name: String,
    /// The source line that ran, trimmed.
    #[serde(default)]
    pub code: String,
}

/// Why a test failed, in a few words. The app puts the words around the values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// One side of the comparison is written out in the test: that is what was expected.
    Expected { expected: String, actual: String },
    NotEqual { left: String, right: String },
    /// `assert is_ok(3)`: the call and what it returned.
    Is { call: String, value: String },
    /// Any other condition that did not hold, with the values in it.
    False(String),
    /// The test's own message, and what did not hold.
    Message { text: String, because: Option<Box<Reason>> },
    /// `ValueError: bad`.
    Raised(String),
    /// An `assert` without a message whose values are not known.
    Assertion,
}

/// More than fits after a line.
const MAX_VALUE: usize = 160;

impl TestError {
    /// Where the failure is shown: the project's line that raised, and, when that is a helper
    /// function in another place, the line of the test's own file that led there.
    pub fn places(&self, root: &Path, test_file: Option<&Path>) -> Vec<&Frame> {
        // Python and the IDE may spell a Windows path in different cases.
        let key = |p: &Path| p.to_string_lossy().replace('\\', "/").to_lowercase();
        let base = format!("{}/", key(root).trim_end_matches('/'));
        let ours = |f: &&Frame| f.line > 0 && key(&f.file).starts_with(&base) && !crate::trace::is_library(&f.file.to_string_lossy().replace('\\', "/"));
        let Some(deepest) = self.frames.iter().rev().find(ours) else { return Vec::new() };
        let mut places = vec![deepest];
        let own = test_file.and_then(|t| self.frames.iter().filter(ours).find(|f| key(&f.file) == key(t)));
        places.extend(own.filter(|o| (&o.file, o.line) != (&deepest.file, deepest.line)));
        places
    }

    /// The line that raised, for telling which side of a comparison was expected.
    fn code(&self) -> &str {
        self.frames.last().map_or("", |f| f.code.as_str())
    }

    pub fn reason(&self) -> Reason {
        let message = self.message.trim_end();
        // pytest.fail() and "DID NOT RAISE" come as `Failed`.
        let assertion = matches!(self.kind.as_str(), "AssertionError" | "Failed" | "failureException");
        if !assertion {
            let first = one_line(message.lines().find(|l| !l.trim().is_empty()).unwrap_or_default());
            return Reason::Raised(if first.is_empty() { self.kind.clone() } else { format!("{}: {first}", self.kind) });
        }
        if message.is_empty() {
            return Reason::Assertion;
        }
        let lines: Vec<&str> = message.lines().collect();
        if let Some(at) = lines.iter().rposition(|l| l.starts_with("assert ")) {
            let why = self.condition(&lines[at..]);
            let text = one_line(&lines[..at].join(" "));
            return if text.is_empty() { why } else { Reason::Message { text, because: Some(Box::new(why)) } };
        }
        self.unittest(lines[0]).unwrap_or_else(|| Reason::Message { text: one_line(lines.iter().find(|l| !l.trim().is_empty()).unwrap_or(&"")), because: None })
    }

    /// pytest's `assert 4 == 5` and the lines after it.
    fn condition(&self, lines: &[&str]) -> Reason {
        let shown = lines[0]["assert ".len()..].trim();
        if let Some((left, right)) = split_top(shown, " == ") {
            let source = self.code().strip_prefix("assert ").and_then(|c| split_top(c, " == "));
            let source = source.map(|(l, r)| (l, split_top(r, ", ").map_or(r, |(r, _)| r)));
            return compared(left, right, source);
        }
        // ` +  where False = is_ok(3)`
        let call = lines.iter().skip(1).find_map(|l| l.trim_start().strip_prefix("+")?.trim_start().strip_prefix("where ")?.split_once(" = "));
        let bare = shown.strip_prefix("not ").unwrap_or(shown);
        if let Some((value, call)) = call.filter(|(value, _)| *value == bare) {
            return Reason::Is { call: cut(call), value: cut(value) };
        }
        Reason::False(cut(shown))
    }

    /// `4 != 5` of `assertEqual`, with the message given to it after ` : `.
    fn unittest(&self, line: &str) -> Option<Reason> {
        let code = self.code();
        let at = code.find("assertEqual(").or_else(|| code.find("assertEquals("))?;
        let (values, text) = split_top(line, " : ").map_or((line, None), |(v, t)| (v, Some(one_line(t))));
        // "Lists differ: [1] != [2]", "Tuples differ: …".
        let values = values.split_once(" differ: ").filter(|(kind, _)| !kind.contains(' ')).map_or(values, |(_, v)| v);
        let (left, right) = split_top(values, " != ")?;
        let args = &code[at..];
        let args = &args[args.find('(')? + 1..];
        let source = split_top(args, ", ").map(|(l, r)| (l, split_top(r, ", ").map_or_else(|| r.trim_end().strip_suffix(')').unwrap_or(r), |(r, _)| r)));
        let why = compared(left, right, source);
        Some(match text.filter(|t| !t.is_empty()) {
            Some(text) => Reason::Message { text, because: Some(Box::new(why)) },
            None => why,
        })
    }
}

/// `left` is not `right`. `source`: both sides as the test has them.
fn compared(left: &str, right: &str, source: Option<(&str, &str)>) -> Reason {
    let (left, right) = (cut(left), cut(right));
    match source.map(|(l, r)| (is_expected(l), is_expected(r))) {
        Some((false, true)) => Reason::Expected { expected: right, actual: left },
        Some((true, false)) => Reason::Expected { expected: left, actual: right },
        _ => Reason::NotEqual { left, right },
    }
}

/// A value written out in the source, or a name that says it is the expected one.
fn is_expected(code: &str) -> bool {
    let code = code.trim();
    if !code.is_empty() && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        let name = code.to_ascii_lowercase();
        if name.split('_').any(|w| matches!(w, "expected" | "expect" | "want" | "wanted")) {
            return true;
        }
    }
    is_literal(code)
}

/// Numbers, strings, True / False / None and containers of only those.
fn is_literal(code: &str) -> bool {
    let bytes = code.as_bytes();
    let (mut i, mut any) = (0, false);
    while i < bytes.len() {
        match bytes[i] {
            q @ (b'"' | b'\'') => {
                let Some(end) = string_end(bytes, i, q) else { return false };
                (i, any) = (end, true);
            }
            b'0'..=b'9' => {
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'.' | b'_')) {
                    i += 1;
                }
                any = true;
            }
            b if b.is_ascii_alphabetic() => {
                let end = bytes[i..].iter().position(|b| !b.is_ascii_alphanumeric() && *b != b'_').map_or(bytes.len(), |n| i + n);
                let word = &code[i..end];
                // The prefix of a bytes or raw string.
                let prefix = matches!(word, "b" | "r" | "u" | "rb" | "br") && matches!(bytes.get(end), Some(b'"' | b'\''));
                if !prefix && !matches!(word, "True" | "False" | "None") {
                    return false;
                }
                (i, any) = (end, true);
            }
            b'[' | b'{' | b'(' => {
                any = true;
                i += 1;
            }
            b']' | b'}' | b')' | b',' | b':' | b' ' | b'-' | b'+' | b'.' => i += 1,
            _ => return false,
        }
    }
    any
}

/// Past the end of the string that starts at `i` with the quote `q`.
fn string_end(bytes: &[u8], i: usize, q: u8) -> Option<usize> {
    let mut j = i + 1;
    while j < bytes.len() {
        match bytes[j] {
            b'\\' => j += 2,
            b if b == q => return Some(j + 1),
            _ => j += 1,
        }
    }
    None
}

/// `text` around the first `at` outside of brackets and strings.
fn split_top<'a>(text: &'a str, at: &str) -> Option<(&'a str, &'a str)> {
    let bytes = text.as_bytes();
    let (mut i, mut depth) = (0, 0i32);
    while i < bytes.len() {
        if depth == 0 && bytes[i..].starts_with(at.as_bytes()) {
            return Some((&text[..i], &text[i + at.len()..]));
        }
        match bytes[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            q @ (b'"' | b'\'') => {
                // A cut value ends inside its string.
                i = string_end(bytes, i, q).unwrap_or(i + 1);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn one_line(text: &str) -> String {
    let mut out = String::new();
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
        if out.len() > 4 * MAX_VALUE {
            break;
        }
    }
    cut(&out)
}

fn cut(text: &str) -> String {
    let text = text.trim();
    match text.char_indices().nth(MAX_VALUE) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reason(kind: &str, message: &str, code: &str) -> Reason {
        let frames = vec![Frame { file: "t.py".into(), line: 1, name: String::new(), code: code.into() }];
        TestError { kind: kind.into(), message: message.into(), frames, ..Default::default() }.reason()
    }

    fn expected(expected: &str, actual: &str) -> Reason {
        Reason::Expected { expected: expected.into(), actual: actual.into() }
    }

    fn not_equal(left: &str, right: &str) -> Reason {
        Reason::NotEqual { left: left.into(), right: right.into() }
    }

    #[test]
    fn the_written_out_side_was_expected() {
        let r = |m, c| reason("AssertionError", m, c);
        assert_eq!(r("assert 4 == 5\n +  where 4 = add(2, 2)", "assert add(2, 2) == 5"), expected("5", "4"));
        assert_eq!(r("assert 5 == 4\n +  where 4 = add(2, 2)", "assert 5 == add(2, 2)"), expected("5", "4"));
        assert_eq!(r("assert 'a == b' == 'c'\n  \n  - c\n  + a == b", "assert s == 'c'"), expected("'c'", "'a == b'"));
        assert_eq!(r("assert [1, 2] == [1, 3]\n  \n  At index 1 diff: 2 != 3", "assert f(x) == [1, -3], \"no\""), expected("[1, 3]", "[1, 2]"));
        assert_eq!(r("assert 4 == 5", "assert got == expected_sum"), expected("5", "4"));
        // Nothing says which one was meant.
        assert_eq!(r("assert 4 == 5", "assert a == b"), not_equal("4", "5"));
        assert_eq!(r("assert 4 == 5", "assert 4 == 5"), not_equal("4", "5"));
        assert_eq!(r("assert 4 == 5", ""), not_equal("4", "5"));
        assert_eq!(r("assert 4 == 5", "assert (  # a long one"), not_equal("4", "5"));
        assert_eq!(r("assert 4 == 5", "assert a == f'{b}'"), not_equal("4", "5"));
    }

    #[test]
    fn conditions_and_messages() {
        let r = |m| reason("AssertionError", m, "assert x");
        assert_eq!(r("assert False\n +  where False = is_ok(3)"), Reason::Is { call: "is_ok(3)".into(), value: "False".into() });
        assert_eq!(r("assert not True\n +  where True = is_ok(3)"), Reason::Is { call: "is_ok(3)".into(), value: "True".into() });
        assert_eq!(r("assert 3 in [1, 2]"), Reason::False("3 in [1, 2]".into()));
        assert_eq!(r("assert 4 > 5\n +  where 4 = len('abcd')"), Reason::False("4 > 5".into()));
        let with = Reason::Message { text: "the sum is wrong".into(), because: Some(Box::new(not_equal("1", "2"))) };
        assert_eq!(r("the sum\n  is wrong\nassert 1 == 2"), with);
        assert_eq!(r("only words\nand more"), Reason::Message { text: "only words".into(), because: None });
        assert_eq!(r(""), Reason::Assertion);
        assert_eq!(reason("Failed", "DID NOT RAISE <class 'ValueError'>", ""), Reason::Message { text: "DID NOT RAISE <class 'ValueError'>".into(), because: None });
        assert_eq!(reason("ValueError", "bad\nworse", ""), Reason::Raised("ValueError: bad".into()));
        assert_eq!(reason("KeyError", "", ""), Reason::Raised("KeyError".into()));
    }

    #[test]
    fn unittest_messages() {
        let r = |m, c| reason("AssertionError", m, c);
        assert_eq!(r("4 != 5", "self.assertEqual(add(2, 2), 5)"), expected("5", "4"));
        assert_eq!(r("5 != 4", "self.assertEqual(5, add(2, 2), \"m\")"), expected("5", "4"));
        assert_eq!(r("Lists differ: [1] != [2]\n\nFirst differing element 0:\n1\n2", "self.assertEqual(f(), [2])"), expected("[2]", "[1]"));
        let with = Reason::Message { text: "sums".into(), because: Some(Box::new(expected("5", "4"))) };
        assert_eq!(r("4 != 5 : sums", "self.assertEqual(add(2, 2), 5, \"sums\")"), with);
        assert_eq!(r("4 != 5", "self.assertEqual("), not_equal("4", "5"));
        assert_eq!(r("False is not true", "self.assertTrue(x)"), Reason::Message { text: "False is not true".into(), because: None });
    }

    #[test]
    fn long_and_foreign_values() {
        let long = "ї".repeat(500);
        let Reason::Expected { actual, .. } = reason("AssertionError", &format!("assert '{long}' == 'x'"), "assert s == 'x'") else { panic!() };
        assert_eq!(actual.chars().count(), MAX_VALUE + 1);
        // pytest cuts long values in the middle, which leaves a quote open.
        assert_eq!(reason("AssertionError", "assert 'aaa...a\" == 'b'", "assert s == 'b'"), Reason::False("'aaa...a\" == 'b'".into()));
        let Reason::Message { text, .. } = reason("AssertionError", &"слово \n".repeat(100_000), "") else { panic!() };
        assert_eq!(text, "слово");
    }

    #[test]
    fn places() {
        let root = std::env::temp_dir().join("проєкт one");
        let frame = |f: &str, line| Frame { file: root.join(f), line, name: String::new(), code: String::new() };
        let test = root.join("tests/test_a.py");
        let at = |frames: Vec<Frame>| {
            let e = TestError { frames, ..Default::default() };
            e.places(&root, Some(&test)).iter().map(|f| (f.file.file_name().unwrap().to_string_lossy().into_owned(), f.line)).collect::<Vec<_>>()
        };
        let named = |v: &[(&str, usize)]| v.iter().map(|(f, l)| (f.to_string(), *l)).collect::<Vec<_>>();
        assert_eq!(at(vec![frame("tests/test_a.py", 3)]), named(&[("test_a.py", 3)]));
        assert_eq!(at(vec![frame("tests/test_a.py", 3), frame("tests/helpers.py", 9)]), named(&[("helpers.py", 9), ("test_a.py", 3)]));
        assert_eq!(at(vec![frame("tests/test_a.py", 3), frame("tests/test_a.py", 20)]), named(&[("test_a.py", 20), ("test_a.py", 3)]));
        // Libraries and files outside of the project are not places.
        let elsewhere = Frame { file: std::env::temp_dir().join("other.py"), line: 1, name: String::new(), code: String::new() };
        assert_eq!(at(vec![frame("tests/test_a.py", 3), frame(".venv/Lib/site-packages/x.py", 2), elsewhere.clone()]), named(&[("test_a.py", 3)]));
        assert_eq!(at(vec![elsewhere]), named(&[]));
        assert_eq!(at(Vec::new()), named(&[]));
    }
}
