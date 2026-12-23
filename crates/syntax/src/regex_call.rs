//! The pattern under the caret in a call of Python's `re`: where its literal and its flags are,
//! for the regular expression panel.

use crate::signature::{imports, Edit};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// One string literal of the pattern (`"a" "b"` has two).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    /// `r`, `b`, `Rb` or nothing.
    pub prefix: String,
    /// `"`, `'` or a tripled one.
    pub quote: String,
    /// The bytes between the quotes.
    pub inner: Range<usize>,
}

/// A call of `re` with a literal pattern.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternCall {
    /// The whole literal, all its parts.
    pub literal: Range<usize>,
    pub parts: Vec<Part>,
    /// The function of `re`: `compile`, `sub`.
    pub function: &'static str,
    /// The letters of the flags given (`IMSXA`).
    pub flags: String,
    /// The bytes of the flags expression. `None`: there is none, and it goes to `flags_at` as
    /// `flags=…`.
    pub flags_range: Option<Range<usize>>,
    pub flags_at: usize,
    /// Something in the flags is not one of the known names: they are left as they are.
    pub other_flags: bool,
    /// What the module is called in this file (`re`), when it is imported as a whole.
    pub module: Option<String>,
}

/// Why there is nothing to try.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotLiteral {
    /// An f-string: the pattern is known when the program runs.
    Interpolated,
}

/// The functions of `re` that take a pattern first, with the place of their flags.
const FUNCTIONS: [(&str, usize); 9] =
    [("compile", 1), ("search", 2), ("match", 2), ("fullmatch", 2), ("findall", 2), ("finditer", 2), ("split", 3), ("sub", 4), ("subn", 4)];

const FLAGS: [(&str, &str, char); 5] =
    [("I", "IGNORECASE", 'I'), ("M", "MULTILINE", 'M'), ("S", "DOTALL", 'S'), ("X", "VERBOSE", 'X'), ("A", "ASCII", 'A')];

fn src<'a>(n: Node, text: &'a str) -> &'a str {
    text.get(n.byte_range()).unwrap_or("")
}

/// The call whose pattern literal holds `byte`.
pub fn pattern_at(tree: &Tree, text: &str, byte: usize) -> Option<Result<PatternCall, NotLiteral>> {
    let at = tree.root_node().descendant_for_byte_range(byte, byte)?;
    // At the literal's end the node is the next one.
    let before = byte.checked_sub(1).and_then(|b| tree.root_node().descendant_for_byte_range(b, b));
    [Some(at), before].into_iter().flatten().find_map(|n| {
        let string = std::iter::successors(Some(n), |n| n.parent()).filter(|n| matches!(n.kind(), "string" | "concatenated_string")).last()?;
        of_literal(tree, text, string)
    })
}

fn of_literal(tree: &Tree, text: &str, literal: Node) -> Option<Result<PatternCall, NotLiteral>> {
    let outer = literal.parent()?;
    let args = match outer.kind() {
        "keyword_argument" if src(outer.child_by_field_name("name")?, text) == "pattern" => outer.parent()?,
        "argument_list" if first_argument(outer)?.id() == literal.id() => outer,
        _ => return None,
    };
    let call = args.parent().filter(|c| c.kind() == "call")?;
    let f = call.child_by_field_name("function")?;
    let imports = imports(tree, text);
    let module = imports.iter().filter(|i| i.from.is_none()).flat_map(|i| &i.names).find(|(_, what)| what == "re").map(|(bound, _)| bound.clone());
    let name = match f.kind() {
        "attribute" => {
            let object = src(f.child_by_field_name("object")?, text);
            // A file that imports it inside a function still means the module by `re`.
            if object != module.as_deref().unwrap_or("re") {
                return None;
            }
            src(f.child_by_field_name("attribute")?, text).to_string()
        }
        "identifier" => imports.iter().filter(|i| i.from.as_deref() == Some("re")).flat_map(|i| &i.names).find(|(bound, _)| bound == src(f, text))?.1.clone(),
        _ => return None,
    };
    let (function, flags_index) = FUNCTIONS.into_iter().find(|(n, _)| *n == name)?;
    let mut parts = Vec::new();
    let mut w = literal.walk();
    let strings: Vec<Node> = if literal.kind() == "string" { vec![literal] } else { literal.named_children(&mut w).filter(|c| c.kind() == "string").collect() };
    for s in strings {
        let mut w = s.walk();
        let kids: Vec<Node> = s.children(&mut w).collect();
        let (open, close) = (kids.first()?, kids.last()?);
        let start = src(*open, text);
        let prefix = start.trim_end_matches(['"', '\'']);
        if prefix.contains(['f', 'F', 't', 'T']) {
            return Some(Err(NotLiteral::Interpolated));
        }
        if close.kind() != "string_end" {
            return None;
        }
        parts.push(Part { prefix: prefix.to_string(), quote: start[prefix.len()..].to_string(), inner: open.end_byte()..close.start_byte() });
    }
    let mut w = args.walk();
    let given: Vec<Node> = args.named_children(&mut w).filter(|a| a.kind() != "comment").collect();
    let keyword = given.iter().find(|a| a.kind() == "keyword_argument" && a.child_by_field_name("name").is_some_and(|n| src(n, text) == "flags"));
    let flags_node = match keyword {
        Some(k) => k.child_by_field_name("value"),
        None => given.get(flags_index).copied().filter(|a| a.kind() != "keyword_argument" && given[..flags_index].iter().all(|a| a.kind() != "keyword_argument")),
    };
    let (mut flags, mut other_flags) = (String::new(), false);
    for name in flags_node.map(|n| src(n, text)).unwrap_or_default().split('|').map(str::trim).filter(|n| !n.is_empty() && *n != "0") {
        let name = name.rsplit('.').next().unwrap_or(name);
        match FLAGS.into_iter().find(|(short, long, _)| *short == name || *long == name) {
            Some((_, _, letter)) => flags.push(letter),
            None => other_flags = true,
        }
    }
    let flags_at = given.last().map_or(literal.end_byte(), |a| a.end_byte());
    // Splats can hold the flags.
    other_flags |= given.iter().any(|a| matches!(a.kind(), "list_splat" | "dictionary_splat"));
    Some(Ok(PatternCall { literal: literal.byte_range(), parts, function, flags, flags_range: flags_node.map(|n| n.byte_range()), flags_at, other_flags, module }))
}

fn first_argument(args: Node) -> Option<Node> {
    let mut w = args.walk();
    let first = args.named_children(&mut w).find(|a| a.kind() != "comment");
    first
}

impl PatternCall {
    /// Whether the flags can be written: they are the known ones, and the module has a name in
    /// the file.
    pub fn can_change_flags(&self) -> bool {
        !self.other_flags && self.module.is_some()
    }

    /// The edit that gives the call the flags `letters`, or `None` when they are the same or not
    /// ours to write.
    pub fn flags_edit(&self, letters: &str) -> Option<Edit> {
        let has = |s: &str, c: char| s.contains(c);
        let module = self.module.as_deref().filter(|_| self.can_change_flags())?;
        if FLAGS.iter().all(|(_, _, c)| has(letters, *c) == has(&self.flags, *c)) {
            return None;
        }
        let names: Vec<String> = FLAGS.iter().filter(|(_, _, c)| has(letters, *c)).map(|(_, long, _)| format!("{module}.{long}")).collect();
        let value = if names.is_empty() { "0".to_string() } else { names.join(" | ") };
        Some(match &self.flags_range {
            Some(r) => (r.clone(), value),
            None => (self.flags_at..self.flags_at, format!(", flags={value}")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The call at `|` of the text.
    fn at(text: &str) -> Option<Result<PatternCall, NotLiteral>> {
        let byte = text.find('|').unwrap();
        let text = text.replacen('|', "", 1);
        let tree = crate::parse_full(crate::Lang::Python, &text, None).unwrap();
        pattern_at(&tree, &text, byte)
    }

    fn with_flags(text: &str, letters: &str) -> String {
        let text = format!("import re\n{text}");
        let call = at(&text).unwrap().unwrap();
        let mut out = text.replacen('|', "", 1);
        if let Some((r, new)) = call.flags_edit(letters) {
            out.replace_range(r, &new);
        }
        out["import re\n".len()..].to_string()
    }

    #[test]
    fn finds_calls() {
        for ok in ["re.compile(r'a|b')", "re.search('|a', s)", "re.sub('a|', 'b', s)", "x = re.findall(pattern=r'|a', string=s)", "import re as R\nR.match('|a', s)", "from re import search as find\nfind('|a', s)", "re.compile(\n    r'a'\n    r'|b'  # two\n)"] {
            assert!(matches!(at(ok), Some(Ok(_))), "{ok}");
        }
        for no in ["re.sub('a', '|b', s)", "re.escape('|a')", "search('|a', s)", "import regex\nregex.search('|a', s)", "x = '|a'", "re.compile(|x)", "re.compile('a|", "f(re.compile, '|a')"] {
            assert_eq!(at(no), None, "{no}");
        }
        assert_eq!(at("re.compile(rf'a|{b}')"), Some(Err(NotLiteral::Interpolated)));
    }

    #[test]
    fn parts_and_flags() {
        let c = at("re.search(rb\"|a\" '''б''', s, re.I | re.DOTALL)").unwrap().unwrap();
        assert_eq!(c.parts.iter().map(|p| (p.prefix.as_str(), p.quote.as_str(), p.inner.len())).collect::<Vec<_>>(), [("rb", "\"", 1), ("", "'''", 2)]);
        assert_eq!((c.flags.as_str(), c.other_flags), ("IS", false));
        assert!(at("re.compile('|a', FLAGS)").unwrap().unwrap().other_flags);
        assert_eq!(at("re.sub('|a', '', s, 0, re.X)").unwrap().unwrap().flags, "X");
        assert_eq!(at("re.sub('|a', '', s, 0)").unwrap().unwrap().flags_range, None);
    }

    #[test]
    fn writes_flags() {
        assert_eq!(with_flags("re.compile('|a')", "IM"), "re.compile('a', flags=re.IGNORECASE | re.MULTILINE)");
        assert_eq!(with_flags("re.compile('|a', re.I)", ""), "re.compile('a', 0)");
        assert_eq!(with_flags("re.search('|a', s, flags=re.I)", "S"), "re.search('a', s, flags=re.DOTALL)");
        assert_eq!(with_flags("re.compile('|a', re.I)", "I"), "re.compile('a', re.I)");
        assert_eq!(with_flags("re.compile('|a', FLAGS)", "S"), "re.compile('a', FLAGS)");
        // No name to write `re.DOTALL` with.
        assert_eq!(at("from re import search\nsearch('|a', s)").unwrap().unwrap().flags_edit("S"), None);
        assert_eq!(with_flags("re.compile('|a',)", "S"), "re.compile('a', flags=re.DOTALL,)");
    }
}
