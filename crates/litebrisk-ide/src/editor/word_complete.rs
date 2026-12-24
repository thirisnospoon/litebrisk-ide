//! Completion without ty (not installed, still starting, or without an answer): words of the
//! open file, Python keywords and builtins, matched like ty's list (prefix, then camel humps).
//! After a dot the names the file uses on the same object come first, then those it uses after
//! any dot. No auto-import.

use super::Editor;
use gpui::Context;
use lsp::CompletionItem;
use std::collections::HashSet;

const KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "case", "class", "continue", "def", "del", "elif", "else", "except", "finally",
    "for", "from", "global", "if", "import", "in", "is", "lambda", "match", "nonlocal", "not", "or", "pass", "raise", "return", "self", "try", "while", "with",
    "yield",
];

/// Builtin functions (LSP kind 3: accepted with `()`).
const BUILTIN_FUNCTIONS: &[&str] = &[
    "abs",
    "aiter",
    "all",
    "anext",
    "any",
    "ascii",
    "bin",
    "breakpoint",
    "callable",
    "chr",
    "classmethod",
    "compile",
    "delattr",
    "dir",
    "divmod",
    "enumerate",
    "eval",
    "exec",
    "filter",
    "format",
    "getattr",
    "globals",
    "hasattr",
    "hash",
    "help",
    "hex",
    "id",
    "input",
    "isinstance",
    "issubclass",
    "iter",
    "len",
    "locals",
    "map",
    "max",
    "min",
    "next",
    "oct",
    "open",
    "ord",
    "pow",
    "print",
    "property",
    "repr",
    "reversed",
    "round",
    "setattr",
    "sorted",
    "staticmethod",
    "sum",
    "super",
    "vars",
    "zip",
    "__import__",
];

/// Builtin types and exceptions (LSP kind 7).
const BUILTIN_CLASSES: &[&str] = &[
    "bool",
    "bytearray",
    "bytes",
    "complex",
    "dict",
    "float",
    "frozenset",
    "int",
    "list",
    "memoryview",
    "object",
    "range",
    "set",
    "slice",
    "str",
    "tuple",
    "type",
    "BaseException",
    "Exception",
    "ArithmeticError",
    "AssertionError",
    "AttributeError",
    "EOFError",
    "FileExistsError",
    "FileNotFoundError",
    "ImportError",
    "IndexError",
    "KeyError",
    "KeyboardInterrupt",
    "LookupError",
    "ModuleNotFoundError",
    "NameError",
    "NotImplementedError",
    "OSError",
    "OverflowError",
    "PermissionError",
    "RecursionError",
    "RuntimeError",
    "StopIteration",
    "SyntaxError",
    "SystemExit",
    "TimeoutError",
    "TypeError",
    "UnicodeDecodeError",
    "UnicodeEncodeError",
    "ValueError",
    "ZeroDivisionError",
    "NotImplemented",
    "Ellipsis",
];

fn item(label: &str, kind: u32, detail: &str) -> CompletionItem {
    CompletionItem {
        label: label.to_string(),
        detail: detail.to_string(),
        kind,
        sort: String::new(),
        insert: label.to_string(),
        range: None,
        resolve: None,
        extra: Vec::new(),
        doc: String::new(),
    }
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// What stands before the dot at the end of `before`: `client`, `self.client`. Nothing for a
/// call or an index, whose value has no name.
fn receiver(before: &str) -> &str {
    let Some(b) = before.strip_suffix('.') else { return "" };
    let at = b.char_indices().rev().find(|(_, c)| !is_ident(*c) && *c != '.').map_or(0, |(i, c)| i + c.len_utf8());
    let name = &b[at..];
    if name.starts_with(['.']) || name.starts_with(|c: char| c.is_ascii_digit()) { "" } else { name }
}

/// Whether the end of `before`, the text of a line, is in a string or a comment that begins
/// on the line. The braces of an f-string hold code.
fn in_text(before: &str) -> bool {
    enum In {
        Quote { mark: char, long: bool, format: bool },
        Braces,
    }
    let c: Vec<char> = before.chars().collect();
    let long = |i: usize| c.get(i + 1) == Some(&c[i]) && c.get(i + 2) == Some(&c[i]);
    let mut stack: Vec<In> = Vec::new();
    let mut i = 0;
    while i < c.len() {
        match stack.last() {
            Some(&In::Quote { mark, long: l, format }) => match c[i] {
                '\\' => i += 1,
                q if q == mark && (!l || long(i)) => {
                    i += if l { 2 } else { 0 };
                    stack.pop();
                }
                '{' if format && c.get(i + 1) == Some(&'{') => i += 1,
                '{' if format => stack.push(In::Braces),
                _ => {}
            },
            _ => match c[i] {
                '#' => return true,
                '}' if matches!(stack.last(), Some(In::Braces)) => drop(stack.pop()),
                q @ ('"' | '\'') => {
                    let prefix = c[..i].iter().rev().take(2).take_while(|p| p.is_ascii_alphabetic());
                    let format = prefix.copied().any(|p| matches!(p, 'f' | 'F' | 't' | 'T'));
                    let l = long(i);
                    i += if l { 2 } else { 0 };
                    stack.push(In::Quote { mark: q, long: l, format });
                }
                _ => {}
            },
        }
        i += 1;
    }
    matches!(stack.last(), Some(In::Quote { .. }))
}

/// Whether a number is being typed at the end of `before`: `1.`, but not `1.if`, where the
/// letters are a postfix template's.
pub fn types_number(before: &str) -> bool {
    in_number(before) && !before.rsplit('.').next().is_some_and(|w| w.len() < before.len() && w.starts_with(|c: char| c.is_alphabetic() && !matches!(c, 'e' | 'E' | 'j' | 'J')))
}

/// Whether the end of `before` is in a number: `1.`, `0x`, `2.5e`.
fn in_number(before: &str) -> bool {
    let at = before.char_indices().rev().find(|(_, c)| !is_ident(*c) && *c != '.').map_or(0, |(i, c)| i + c.len_utf8());
    before[at..].trim_start_matches('.').starts_with(|c: char| c.is_ascii_digit())
}

/// Whether the word at the end of `before` can be one of the file's: not in a comment, a
/// string or a number, not a new name, not a module's.
fn takes_words(before: &str) -> bool {
    if in_number(before) || in_text(before) {
        return false;
    }
    let mut words = before.trim_end_matches(is_ident).split_whitespace();
    !matches!(words.clone().next(), Some("import" | "from")) && !matches!(words.next_back(), Some("def" | "class" | "as"))
}

/// Candidates for the word starting at char `start` (the caret is at `caret`): words of
/// `text` nearest to the caret first, then keywords, then builtins. After a dot: what follows
/// one, first on the same object.
pub fn word_items(text: &str, start: usize, caret: usize, after_dot: bool) -> Vec<CompletionItem> {
    let line: String = if after_dot { text.chars().take(start).collect() } else { String::new() };
    let object = receiver(line.rsplit('\n').next().unwrap_or_default());
    let mut on_object: HashSet<usize> = HashSet::new();
    if !object.is_empty() {
        // Where the name after `object.` starts, in chars like the words.
        let (mut byte, mut chars) = (0, 0);
        for (at, m) in text.match_indices(object) {
            chars += text[byte..at].chars().count();
            byte = at;
            if text[at + m.len()..].starts_with('.') && !text[..at].ends_with(|c: char| is_ident(c) || c == '.') {
                on_object.insert(chars + m.chars().count() + 1);
            }
        }
    }
    // (word, distance from the caret, follows a dot)
    let mut words: Vec<(String, usize, bool)> = Vec::new();
    let mut cur = String::new();
    let mut cur_start = 0;
    let mut prev = ' ';
    let mut before_word = ' ';
    for (i, c) in text.chars().chain(std::iter::once(' ')).enumerate() {
        if is_ident(c) {
            if cur.is_empty() {
                cur_start = i;
                before_word = prev;
            }
            cur.push(c);
        } else if !cur.is_empty() {
            let word = std::mem::take(&mut cur);
            // Skip the word being typed and numbers.
            if cur_start != start && !word.starts_with(|c: char| c.is_ascii_digit()) {
                let other = usize::from(!on_object.is_empty() && !on_object.contains(&cur_start)) * text.len();
                words.push((word, cur_start.abs_diff(caret) + other, before_word == '.'));
            }
        }
        prev = c;
    }
    words.sort_by_key(|w| w.1);
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for (w, _, dotted) in words {
        if after_dot && !dotted {
            continue;
        }
        if !after_dot && (KEYWORDS.contains(&w.as_str()) || BUILTIN_FUNCTIONS.contains(&w.as_str()) || BUILTIN_CLASSES.contains(&w.as_str())) {
            continue;
        }
        if seen.insert(w.clone()) {
            out.push(item(&w, 1, ""));
        }
    }
    if !after_dot {
        out.extend(KEYWORDS.iter().map(|k| item(k, 14, "keyword")));
        out.extend(BUILTIN_FUNCTIONS.iter().map(|f| item(f, 3, "builtin")));
        out.extend(BUILTIN_CLASSES.iter().map(|c| item(c, 7, "builtin")));
    }
    out
}

impl Editor {
    /// Show the word list at the caret; false when nothing matches what is typed.
    pub fn show_word_completion(&mut self, cx: &mut Context<Self>) -> bool {
        let start = self.word_start_before_caret();
        let after_dot = start > 0 && self.buffer.rope().char(start - 1) == '.';
        let items = self.word_list(start, after_dot);
        // After a dot the list may still hold postfix items (`.if`, `.not`, ...).
        if items.is_empty() && !after_dot {
            return false;
        }
        self.show_completion_list(items, start, false, cx);
        self.completion_open()
    }

    /// The words to offer when ty has nothing for the caret: none where no name of the file
    /// can stand, but anything when asked for (`explicit`).
    pub fn guesses(&self, explicit: bool) -> Vec<CompletionItem> {
        let start = self.word_start_before_caret();
        let before = self.line_before_caret();
        let after_dot = start > 0 && self.buffer.rope().char(start - 1) == '.';
        if !explicit && (!takes_words(&before) || self.in_long_string(start)) || in_number(&before) {
            return Vec::new();
        }
        self.word_list(start, after_dot)
    }

    fn line_before_caret(&self) -> String {
        let (line, col) = self.caret_line_col();
        self.buffer.line(line).chars().take(col).collect()
    }

    /// Whether the caret is in a comment or in a string of its line, not in an f-string's braces.
    pub fn in_text(&self) -> bool {
        in_text(&self.line_before_caret())
    }

    /// Whether the caret is in a Python number or after its dot, where only a postfix template
    /// can follow: ty takes the letters of `1.if` for a name of their own.
    pub fn after_number(&self) -> bool {
        self.is_python() && in_number(&self.line_before_caret())
    }

    /// Whether char `at` is in a string that begins on a line above.
    fn in_long_string(&self, at: usize) -> bool {
        let Some(tree) = self.tree_copy() else { return false };
        let byte = self.buffer.rope().char_to_byte(at);
        let mut node = tree.root_node().descendant_for_byte_range(byte, byte);
        while let Some(n) = node {
            match n.kind() {
                "interpolation" => return false,
                "string" => return n.start_byte() < byte && byte < n.end_byte() && n.start_position().row < self.buffer.pos_to_line_col(at).0,
                _ => node = n.parent(),
            }
        }
        false
    }

    fn word_list(&self, start: usize, after_dot: bool) -> Vec<CompletionItem> {
        let caret = self.buffer.primary().head;
        // In a large file only the lines around the caret (scanning 50k lines per key is slow).
        if self.is_big() {
            let line = self.buffer.pos_to_line_col(caret).0;
            let first = self.buffer.line_start(line.saturating_sub(super::big::WORD_WINDOW));
            let last_line = (line + super::big::WORD_WINDOW).min(self.buffer.len_lines() - 1);
            let end = self.buffer.line_start(last_line);
            let text = self.buffer.rope().slice(first..end.max(caret)).to_string();
            word_items(&text, start - first, caret - first, after_dot)
        } else {
            word_items(&self.buffer.text(), start, caret, after_dot)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{in_number, in_text, receiver, takes_words, types_number, word_items};

    #[test]
    fn words_keywords_builtins() {
        let text = "user_name = 1\nresult = compute(user_name)\nobj.attr_one = 2\nus";
        let start = text.chars().count() - 2;
        let labels: Vec<String> = word_items(text, start, start + 2, false).into_iter().map(|i| i.label).collect();
        // Nearest words first, the typed word itself left out, then keywords and builtins.
        assert_eq!(&labels[..3], ["attr_one", "obj", "user_name"]);
        assert!(!labels.iter().any(|l| l == "us"));
        assert!(labels.contains(&"return".to_string()) && labels.contains(&"print".to_string()) && labels.contains(&"ValueError".to_string()));
        // After a dot: only names used after a dot.
        let text = "obj.attr_one = 2\nobj.";
        let n = text.chars().count();
        let labels: Vec<String> = word_items(text, n, n, true).into_iter().map(|i| i.label).collect();
        assert_eq!(labels, ["attr_one"]);
    }

    #[test]
    fn names_on_the_same_object_first() {
        let text = "self.client.send(1)\nклієнт.a\nx.client.fetch\nother.near\nself.client.close()\nself.client.";
        let n = text.chars().count();
        let labels: Vec<String> = word_items(text, n, n, true).into_iter().map(|i| i.label).collect();
        assert_eq!(labels[..2], ["close", "send"], "{labels:?}");
        assert!(labels.contains(&"near".to_string()) && labels.contains(&"fetch".to_string()));
        assert_eq!((receiver("a(self.b."), receiver("f(x)."), receiver("x[0]."), receiver("1."), receiver("")), ("self.b", "", "", "", ""));
    }

    #[test]
    fn where_words_belong() {
        for code in ["x = na", "f(client.", "f'{user.", "f\"{a['b']}{user.", "s = 'it'; s.", "x = [cl", "return re", "\"\"\"a\"\"\" + b"] {
            assert!(takes_words(code), "{code}");
        }
        for other in ["# na", "x = 1  # client.", "'na", "s = \"client.", "f'user.", "f'{{user.", "1.", "x = 12.e", "0x", "def na", "    class Na", "import os as sy", "from os", "with a as f", "\"\"\"it's a"] {
            assert!(!takes_words(other), "{other}");
        }
        assert!(in_text("'a\\'b") && !in_text("'a\\\\' b") && in_text("a # 'b'"));
        assert!(!in_number("x1.") && !in_number("a[1].") && in_number("(1_0.") && in_number("-.5"));
        assert!(types_number("x = 1.") && types_number("2.e") && types_number("0x") && !types_number("x > 1.i") && !types_number("a.i"));
    }
}
