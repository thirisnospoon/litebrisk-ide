//! JSON, ARB and the object of a JavaScript or TypeScript module. Comments, trailing commas,
//! names without quotes and other quotes are read in all of them.

use crate::{follows, line_of, Edits, Entry, Error, Format, Key, MAX_DEPTH};
use std::collections::HashMap;
use std::ops::Range;

/// An object: where its `{` and `}` are, and its members from the name to the value's end.
#[derive(Clone, Debug)]
struct Object {
    open: usize,
    close: usize,
    members: Vec<(String, Range<usize>)>,
}

#[derive(Debug, Default)]
pub struct Tree {
    pub entries: Vec<Entry>,
    objects: HashMap<Key, Object>,
}

struct Parser<'a> {
    text: &'a str,
    at: usize,
    arb: bool,
    out: Tree,
    path: Key,
}

/// The start of the object that a module exports.
fn exported(text: &str) -> usize {
    let starts = ["export default", "module.exports", "export const", "const "];
    let from = starts.iter().filter_map(|s| text.find(s).map(|i| i + s.len())).min().unwrap_or(0);
    // `: Type =` may have braces of its own.
    let from = text[from..].find('=').filter(|i| text[from..from + i].find('{').is_none_or(|b| text[from..from + i].contains(':') && b < *i)).map_or(from, |i| from + i + 1);
    text[from..].find('{').map_or(text.len(), |i| from + i)
}

impl Tree {
    pub fn parse(format: Format, text: &str) -> Result<Tree, Error> {
        let at = if format == Format::Script { exported(text) } else { 0 };
        let mut p = Parser { text, at, arb: format == Format::Arb, out: Tree::default(), path: Vec::new() };
        p.space();
        if p.at >= text.len() {
            return Ok(p.out);
        }
        if p.peek() != Some(b'{') {
            return Err(p.error("an object is expected"));
        }
        p.object()?;
        Ok(p.out)
    }
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn error(&self, message: &str) -> Error {
        Error { line: line_of(self.text, self.at), message: message.to_string() }
    }

    /// Skips spaces and comments.
    fn space(&mut self) {
        loop {
            let rest = &self.text[self.at..];
            let t = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
            self.at += rest.len() - t.len();
            if t.starts_with("//") {
                self.at += t.find('\n').unwrap_or(t.len());
            } else if t.starts_with("/*") {
                self.at += t.find("*/").map_or(t.len(), |i| i + 2);
            } else {
                return;
            }
        }
    }

    /// A string in any quotes.
    fn string(&mut self) -> Result<(String, Range<usize>), Error> {
        let start = self.at;
        let quote = self.peek().unwrap_or(b'"') as char;
        let mut out = String::new();
        let body = &self.text[start + 1..];
        let mut chars = body.char_indices();
        while let Some((i, c)) = chars.next() {
            if c == quote {
                self.at = start + 1 + i + 1;
                return Ok((out, start..self.at));
            }
            if c == '\n' && quote != '`' {
                break;
            }
            if c != '\\' {
                out.push(c);
                continue;
            }
            match chars.next().map(|(_, c)| c) {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('b') => out.push('\u{8}'),
                Some('f') => out.push('\u{c}'),
                Some('u') => {
                    let mut unit = || u16::from_str_radix(&chars.by_ref().take(4).map(|(_, c)| c).collect::<String>(), 16).unwrap_or(0xfffd);
                    let first = unit();
                    if (0xd800..0xdc00).contains(&first) && chars.as_str().starts_with("\\u") {
                        chars.next();
                        chars.next();
                        let mut unit = || u16::from_str_radix(&chars.by_ref().take(4).map(|(_, c)| c).collect::<String>(), 16).unwrap_or(0xfffd);
                        out.push_str(&String::from_utf16_lossy(&[first, unit()]));
                    } else {
                        out.push_str(&String::from_utf16_lossy(&[first]));
                    }
                }
                Some('\n') => {}
                Some(c) => out.push(c),
                None => break,
            }
        }
        Err(self.error("a string has no end"))
    }

    fn object(&mut self) -> Result<(), Error> {
        let open = self.at;
        if self.path.len() > MAX_DEPTH {
            return Err(self.error("objects are nested too deep"));
        }
        self.at += 1;
        let mut members = Vec::new();
        loop {
            self.space();
            let start = self.at;
            match self.peek() {
                None => return Err(self.error("an object has no end")),
                Some(b'}') => break,
                Some(b',') => {
                    self.at += 1;
                    continue;
                }
                _ => {}
            }
            let name = match self.peek() {
                Some(b'"' | b'\'') => self.string()?.0,
                _ => {
                    let rest = &self.text[self.at..];
                    let len = rest.find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$'))).unwrap_or(rest.len());
                    self.at += len;
                    rest[..len].to_string()
                }
            };
            self.space();
            if self.peek() != Some(b':') || name.is_empty() {
                // `...other`, a method, a name alone: code, not a text.
                if self.at == start || self.peek().is_some_and(|b| !matches!(b, b',' | b'}')) {
                    self.skip_value()?;
                }
                continue;
            }
            self.at += 1;
            let note = self.arb && name.starts_with('@');
            self.path.push(name.clone());
            let end = self.value(note);
            self.path.pop();
            members.push((name, start..end?));
        }
        let close = self.at;
        self.at += 1;
        self.out.objects.insert(self.path.clone(), Object { open, close, members });
        Ok(())
    }

    /// Reads a value; returns its end.
    fn value(&mut self, note: bool) -> Result<usize, Error> {
        self.space();
        match self.peek() {
            Some(b'{') if !note => self.object()?,
            Some(b'[') if !note => self.array()?,
            Some(b'"' | b'\'' | b'`') if !note => {
                let (value, range) = self.string()?;
                self.space();
                let code = range.len() > 1 && self.text[range.clone()].starts_with('`') && self.text[range.clone()].contains("${");
                if matches!(self.peek(), Some(b',' | b'}' | b']')) && !code {
                    self.out.entries.push(Entry { key: self.path.clone(), value, range: range.clone(), fuzzy: false });
                    return Ok(range.end);
                }
                // `"a" + b`: put together by code.
                self.skip_value()?;
            }
            None => return Err(self.error("a value is expected")),
            _ => self.skip_value()?,
        }
        Ok(self.text[..self.at].trim_end().len())
    }

    fn array(&mut self) -> Result<(), Error> {
        if self.path.len() > MAX_DEPTH {
            return Err(self.error("lists are nested too deep"));
        }
        self.at += 1;
        let mut i = 0;
        loop {
            self.space();
            match self.peek() {
                None => return Err(self.error("a list has no end")),
                Some(b']') => {
                    self.at += 1;
                    return Ok(());
                }
                Some(b',') => self.at += 1,
                _ => {
                    self.path.push(i.to_string());
                    let end = self.value(false);
                    self.path.pop();
                    end?;
                    i += 1;
                }
            }
        }
    }

    /// Skips numbers, words, notes and code up to the `,` or the bracket that ends them.
    fn skip_value(&mut self) -> Result<(), Error> {
        let mut depth = 0;
        loop {
            self.space();
            match self.peek() {
                None => return Err(self.error("a value has no end")),
                Some(b'"' | b'\'' | b'`') => {
                    self.string()?;
                }
                Some(b'{' | b'[' | b'(') => {
                    depth += 1;
                    self.at += 1;
                }
                Some(b'}' | b']' | b')') if depth > 0 => {
                    depth -= 1;
                    self.at += 1;
                }
                Some(b',' | b'}' | b']') if depth == 0 => return Ok(()),
                Some(_) => self.at += self.text[self.at..].chars().next().map_or(1, char::len_utf8),
            }
        }
    }
}

/// Whether the file writes characters outside ASCII as `\uXXXX`.
fn escapes_unicode(text: &str) -> bool {
    text.is_ascii() && text.contains("\\u")
}

fn quoted(value: &str, quote: char, ascii: bool) -> String {
    let mut out = String::from(quote);
    for c in value.chars() {
        match c {
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            '\\' => out.push_str("\\\\"),
            '\n' if quote != '`' => out.push_str("\\n"),
            '\n' => out.push('\n'),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '$' if quote == '`' => out.push_str("\\$"),
            c if (c as u32) < 0x20 || ascii && !c.is_ascii() => {
                for u in c.encode_utf16(&mut [0; 2]) {
                    out.push_str(&format!("\\u{u:04x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

pub fn set(format: Format, text: &str, key: &Key, value: &str, order: &[Key]) -> Result<Option<Edits>, Error> {
    let ascii = escapes_unicode(text);
    let tree = Tree::parse(format, text)?;
    if let Some(e) = tree.entries.iter().find(|e| e.key == *key) {
        let quote = text[e.range.clone()].chars().next().unwrap_or('"');
        return Ok(Some(vec![(e.range.clone(), quoted(value, quote, ascii))]));
    }
    if text.trim().is_empty() && format != Format::Script {
        let names: Vec<String> = key.iter().map(|k| quoted(k, '"', ascii)).collect();
        return Ok(Some(vec![(0..text.len(), format!("{{\n{}\n}}\n", nested(&names, &quoted(value, '"', ascii), "  ", "  ")))]));
    }
    // The deepest group that is there already takes the rest of the key.
    let depth = (0..key.len()).rev().find(|d| tree.objects.contains_key(&key[..*d])).unwrap_or(0);
    let Some(o) = tree.objects.get(&key[..depth]) else { return Ok(None) };
    if o.members.iter().any(|(n, _)| *n == key[depth]) {
        return Ok(None); // A text or a list where a group should be.
    }
    let line_indent = |at: usize| {
        let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
        let l = &text[start..at];
        l.trim().is_empty().then(|| l.to_string())
    };
    let outer = {
        let start = text[..o.open].rfind('\n').map_or(0, |i| i + 1);
        text[start..].chars().take_while(|c| matches!(c, ' ' | '\t')).collect::<String>()
    };
    let unit = tree
        .objects
        .values()
        .find_map(|x| {
            let inner = line_indent(x.members.first()?.1.start)?;
            let start = text[..x.open].rfind('\n').map_or(0, |i| i + 1);
            let own: String = text[start..].chars().take_while(|c| matches!(c, ' ' | '\t')).collect();
            inner.strip_prefix(own.as_str()).filter(|u| !u.is_empty()).map(str::to_string)
        })
        .unwrap_or_else(|| "  ".into());
    // Names and values are quoted as those already in the file.
    let sample = tree.objects.values().flat_map(|o| &o.members).map(|(_, r)| text.as_bytes()[r.start]).next();
    let value_quote = tree.entries.iter().map(|e| text.as_bytes()[e.range.start] as char).find(|q| *q != '`').unwrap_or('"');
    let name = |n: &String| {
        let word = !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '$')) && !n.starts_with(|c: char| c.is_ascii_digit());
        match sample {
            Some(b'"') | None => quoted(n, '"', ascii),
            Some(b'\'') => quoted(n, '\'', ascii),
            Some(_) if word => n.clone(),
            Some(_) => quoted(n, value_quote, ascii),
        }
    };
    let names: Vec<String> = key[depth..].iter().map(name).collect();
    let value = quoted(value, value_quote, ascii);
    let before = follows(key, order, |n| o.members.iter().any(|(m, _)| m == n));
    let member = match before {
        Some(b) => o.members.iter().find(|(n, _)| n == b),
        None => o.members.last(),
    };
    let Some((_, range)) = member else {
        // An empty object.
        let inner = format!("{outer}{unit}");
        return Ok(Some(vec![(o.open + 1..o.close, format!("\n{}\n{outer}", nested(&names, &value, &inner, &unit)))]));
    };
    let last = o.members.last().is_some_and(|(_, r)| r == range);
    let one_line = match line_indent(range.start) {
        Some(indent) => format!("\n{}", nested(&names, &value, &indent, &unit)),
        None => format!(" {}", nested_flat(&names, &value)),
    };
    let after = &text[range.end..o.close];
    let comma = after.trim_start().starts_with(',').then(|| range.end + after.find(',').unwrap_or(0) + 1);
    Ok(Some(match comma {
        // After the comma and a comment on the same line.
        Some(at) => {
            let line = text[at..o.close].find('\n').map_or(at, |i| at + i);
            let rest = text[at..line].trim();
            let at = if rest.starts_with("//") || rest.starts_with("/*") && rest.ends_with("*/") { text[..line].trim_end().len() } else { at };
            vec![(at..at, format!("{one_line},"))]
        }
        None if last => vec![(range.end..range.end, format!(",{one_line}"))],
        None => return Ok(None),
    }))
}

fn nested(names: &[String], value: &str, indent: &str, unit: &str) -> String {
    match names {
        [] => String::new(),
        [n] => format!("{indent}{n}: {value}"),
        [n, rest @ ..] => format!("{indent}{n}: {{\n{}\n{indent}}}", nested(rest, value, &format!("{indent}{unit}"), unit)),
    }
}

fn nested_flat(names: &[String], value: &str) -> String {
    match names {
        [] => String::new(),
        [n] => format!("{n}: {value}"),
        [n, rest @ ..] => format!("{n}: {{ {} }}", nested_flat(rest, value)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply;

    fn key(s: &str) -> Key {
        s.split('/').map(str::to_string).collect()
    }

    fn list(f: Format, s: &str) -> Vec<String> {
        Tree::parse(f, s).unwrap().entries.iter().map(|e| format!("{}={}", e.key.join("/"), e.value)).collect()
    }

    fn edit(f: Format, s: &str, k: &str, v: &str, order: &[&str]) -> String {
        let order: Vec<Key> = order.iter().map(|k| key(k)).collect();
        let e = set(f, s, &key(k), v, &order).unwrap().expect("a place for it");
        let out = apply(s, &e);
        assert!(list(f, &out).contains(&format!("{k}={v}")), "{out}");
        out
    }

    #[test]
    fn reads() {
        assert_eq!(
            list(Format::Json, "\u{feff}{\"a\": \"x\\n\\u0416\\ud83c\\udf89\", \"b\": {\"c\": \"d\", \"n\": 1, \"t\": true}, \"l\": [\"p\", {\"q\": \"r\"}], \"e\": {}}"),
            ["a=x\nЖ🎉", "b/c=d", "l/0=p", "l/1/q=r"]
        );
        assert_eq!(list(Format::Arb, r#"{"@@locale": "en", "hi": "Hi", "@hi": {"description": "x"}}"#), ["hi=Hi"]);
        assert_eq!(
            list(
                Format::Script,
                "import {x} from 'y'\n// {\nexport const en: Messages = {\n  a: 'it\\'s', /* c */ 'b-c': `t`,\n  f: (n) => `${n} {`, g() { return '}' }, ...x, h: 'a' + x, i: \"z\",\n} as const\n"
            ),
            ["a=it's", "b-c=t", "i=z"]
        );
        assert_eq!(list(Format::Script, "module.exports = { a: '1' }"), ["a=1"]);
        assert!(list(Format::Json, "").is_empty() && list(Format::Json, "{}").is_empty());
    }

    #[test]
    fn broken() {
        for s in ["[", "{", "{\"a\"", "{\"a\":", "{\"a\": \"b", "{\"a\": \"b\n\"}", "{\"a\": [", "x", "{\"a\": \"\\"] {
            assert!(Tree::parse(Format::Json, s).is_err(), "{s}");
        }
        assert_eq!(Tree::parse(Format::Json, "{\n\n\"a\": \"").unwrap_err().line, 2);
        assert!(Tree::parse(Format::Json, &"{\"a\":".repeat(100_000)).is_err());
        assert!(Tree::parse(Format::Json, &"{\"a\":[".repeat(100_000)).is_err());
    }

    #[test]
    fn changes_only_the_value() {
        let s = "{\n  // note\n  \"a\" : 'x',\n  \"b\": \"y\"  ,\n}\n";
        assert_eq!(edit(Format::Json, s, "a", "it's", &[]), s.replace("'x'", "'it\\'s'"));
        assert_eq!(edit(Format::Json, s, "b", "\"q\"\\\n", &[]), s.replace("\"y\"", "\"\\\"q\\\"\\\\\\n\""));
        let ascii = r#"{"a": "\u0416"}"#;
        assert_eq!(edit(Format::Json, ascii, "a", "é🎉", &[]), r#"{"a": "\u00e9\ud83c\udf89"}"#);
        assert_eq!(edit(Format::Json, r#"{"a": "Ж"}"#, "a", "é", &[]), r#"{"a": "é"}"#);
    }

    #[test]
    fn adds_next_to_its_neighbour() {
        let s = "{\n    \"a\": \"1\",\n    \"c\": \"3\"\n}\n";
        assert_eq!(edit(Format::Json, s, "b", "2", &["a", "b", "c"]), "{\n    \"a\": \"1\",\n    \"b\": \"2\",\n    \"c\": \"3\"\n}\n");
        assert_eq!(edit(Format::Json, s, "d", "4", &["a", "c", "d"]), "{\n    \"a\": \"1\",\n    \"c\": \"3\",\n    \"d\": \"4\"\n}\n");
        assert_eq!(
            edit(Format::Json, s, "x/y", "4", &[]),
            "{\n    \"a\": \"1\",\n    \"c\": \"3\",\n    \"x\": {\n        \"y\": \"4\"\n    }\n}\n"
        );
        assert_eq!(edit(Format::Json, "{}", "a", "1", &[]), "{\n  \"a\": \"1\"\n}");
        assert_eq!(edit(Format::Json, "", "a", "1", &[]), "{\n  \"a\": \"1\"\n}\n");
        assert_eq!(edit(Format::Json, "{\"a\": \"1\", \"b\": \"2\"}", "c", "3", &["a", "c"]), "{\"a\": \"1\", \"c\": \"3\", \"b\": \"2\"}");
        let ts = "export default {\n  a: 'x', // note\n  b: {\n    c: 'y',\n  },\n}\n";
        assert_eq!(edit(Format::Script, ts, "n", "z", &["a", "n"]), ts.replace("// note\n", "// note\n  n: 'z',\n"));
        assert_eq!(edit(Format::Script, ts, "b/d-e", "z", &[]), ts.replace("'y',\n", "'y',\n    'd-e': 'z',\n"));
        assert_eq!(set(Format::Json, "{\"a\": \"1\"}", &key("a/b"), "x", &[]).unwrap(), None, "a text is no group");
        assert_eq!(set(Format::Json, "{\"a\": [\"1\"]}", &key("a/1"), "x", &[]).unwrap(), None, "a list");
    }
}
