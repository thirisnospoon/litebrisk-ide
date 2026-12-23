//! The YAML that locale files are written in: maps by indents, lists, all kinds of strings.
//! Anchors, tags and `{…}` are passed over: their texts are not in the table.

use crate::{follows, line_of, Edits, Entry, Error, Key, MAX_DEPTH};
use std::collections::HashMap;
use std::ops::Range;

/// A map: the indent of its keys, and where each of them ends with all that is in it.
#[derive(Clone, Debug, Default)]
struct Map {
    indent: usize,
    members: Vec<(String, usize)>,
}

#[derive(Debug, Default)]
pub struct Tree {
    pub entries: Vec<Entry>,
    maps: HashMap<Key, Map>,
    /// Keys with nothing after them: where their line ends, and their indent.
    empty: HashMap<Key, (usize, usize)>,
    /// `en:` around everything, as Ruby has it: not part of the keys.
    root: Option<String>,
}

struct Parser<'a> {
    text: &'a str,
    at: usize,
    out: Tree,
    path: Key,
}

struct Line {
    start: usize,
    indent: usize,
    /// Where its text starts and ends (its line break is not in it).
    text: Range<usize>,
}

impl Tree {
    pub fn parse(language: &str, text: &str) -> Result<Tree, Error> {
        let mut p = Parser { text, at: if text.starts_with('\u{feff}') { 3 } else { 0 }, out: Tree::default(), path: Vec::new() };
        if let Some(l) = p.line()? {
            p.map(l.indent)?;
        }
        if let Some(l) = p.line()? {
            p.at = l.text.start;
            return Err(p.error("the indent does not match the lines above"));
        }
        let mut out = p.out;
        let same = |a: &str, b: &str| a.replace('-', "_").eq_ignore_ascii_case(&b.replace('-', "_"));
        let top = out.maps.get(&Vec::new()).map(|m| m.members.as_slice());
        if let Some([(name, _)]) = top {
            if same(name, language) {
                out.root = Some(name.clone());
                out.entries.iter_mut().for_each(|e| {
                    e.key.remove(0);
                });
            }
        }
        out.entries.retain(|e| !e.key.is_empty());
        Ok(out)
    }

    fn full(&self, key: &Key) -> Key {
        self.root.iter().chain(key).cloned().collect()
    }
}

impl Parser<'_> {
    fn error(&self, message: &str) -> Error {
        Error { line: line_of(self.text, self.at), message: message.to_string() }
    }

    fn end_of_line(&self, at: usize) -> usize {
        self.text[at..].find('\n').map_or(self.text.len(), |i| at + i)
    }

    /// The next line with something on it, without going past it.
    fn line(&mut self) -> Result<Option<Line>, Error> {
        while self.at < self.text.len() {
            let start = self.at;
            let end = self.end_of_line(start);
            let raw = self.text[start..end].trim_end();
            let t = raw.trim_start_matches(' ');
            let indent = raw.len() - t.len();
            let marker = indent == 0 && (t == "---" || t == "..." || t.starts_with('%'));
            if t.is_empty() || t.starts_with('#') || marker {
                self.at = (end + 1).min(self.text.len());
                continue;
            }
            if t.starts_with('\t') {
                return Err(self.error("a tab in the indent"));
            }
            return Ok(Some(Line { start, indent, text: start + indent..start + raw.len() }));
        }
        Ok(None)
    }

    fn map(&mut self, indent: usize) -> Result<(), Error> {
        if self.path.len() > MAX_DEPTH {
            return Err(self.error("maps are nested too deep"));
        }
        let mut map = Map { indent, members: Vec::new() };
        while let Some(l) = self.line()? {
            if l.indent < indent {
                break;
            }
            self.at = l.text.start;
            if l.indent > indent {
                return Err(self.error("the indent does not match the lines above"));
            }
            let name = self.name(&l)?;
            self.path.push(name.clone());
            let done = self.value(indent, false);
            self.path.pop();
            map.members.push((name, done?));
        }
        self.out.maps.insert(self.path.clone(), map);
        Ok(())
    }

    /// A key; stops after its colon.
    fn name(&mut self, l: &Line) -> Result<String, Error> {
        let t = &self.text[l.text.clone()];
        let (name, len) = match t.as_bytes()[0] {
            b'"' | b'\'' => {
                let (name, range) = self.quoted()?;
                (name, range.end - l.text.start)
            }
            _ => {
                let end = t.match_indices(':').map(|(i, _)| i).find(|&i| t[i + 1..].is_empty() || t[i + 1..].starts_with([' ', '\t']));
                let end = end.ok_or_else(|| self.error("a key with a colon is expected"))?;
                (t[..end].trim_end().to_string(), end)
            }
        };
        let rest = &t[len.min(t.len())..];
        let colon = rest.len() - rest.trim_start().len();
        if !rest[colon..].starts_with(':') {
            return Err(self.error("a key with a colon is expected"));
        }
        self.at = l.text.start + len + colon + 1;
        Ok(name)
    }

    /// The value after a key or a dash at `indent`; returns where it ends.
    fn value(&mut self, indent: usize, item: bool) -> Result<usize, Error> {
        let end = self.end_of_line(self.at);
        let raw = &self.text[self.at..end];
        let t = raw.trim_start();
        let start = self.at + raw.len() - t.len();
        let key_end = self.text[..self.at].len();
        match t.as_bytes().first() {
            None | Some(b'#') => {
                let line_end = self.at + raw.trim_end().len();
                self.at = (end + 1).min(self.text.len());
                match self.line()? {
                    // A list may stand at the indent of its key.
                    Some(l) if self.text[l.text.clone()].starts_with('-') && (l.indent > indent || l.indent == indent && !item) && is_item(&self.text[l.text.clone()]) => {
                        self.list(l.indent)
                    }
                    Some(l) if l.indent > indent => {
                        self.map(l.indent)?;
                        Ok(self.out.maps.get(&self.path).and_then(|m| m.members.last()).map_or(line_end, |m| m.1))
                    }
                    _ => {
                        self.out.empty.insert(self.path.clone(), (line_end.max(key_end), indent));
                        Ok(line_end.max(key_end))
                    }
                }
            }
            Some(b'|' | b'>') => Ok(self.block(start, indent)),
            Some(b'"' | b'\'') => {
                self.at = start;
                let (value, range) = self.quoted()?;
                self.push(value, range.clone());
                self.at = (self.end_of_line(range.end) + 1).min(self.text.len());
                Ok(range.end)
            }
            Some(b'{' | b'[') => {
                self.at = start;
                self.flow()?;
                let end = self.at;
                self.at = (self.end_of_line(end) + 1).min(self.text.len());
                Ok(end)
            }
            // An anchor, an alias, a tag: passed over with all that is under it.
            Some(b'&' | b'*' | b'!') => {
                let last = start + t.trim_end().len();
                Ok(self.under(end, indent).max(last))
            }
            Some(_) => {
                let one = start + plain(t).len();
                let last = self.under(end, indent);
                let range = start..last.max(one);
                let value = if last > one {
                    self.text[range.clone()].lines().map(|l| plain(l.trim())).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ")
                } else {
                    self.text[range.clone()].to_string()
                };
                self.push(value, range.clone());
                Ok(range.end)
            }
        }
    }

    fn push(&mut self, value: String, range: Range<usize>) {
        self.out.entries.push(Entry { key: self.path.clone(), value, range, fuzzy: false });
    }

    /// Goes past the lines under the one that ends at `end`, deeper than `indent`; returns the
    /// end of the last of them.
    fn under(&mut self, end: usize, indent: usize) -> usize {
        self.at = (end + 1).min(self.text.len());
        let mut last = 0;
        while self.at < self.text.len() {
            let e = self.end_of_line(self.at);
            let raw = self.text[self.at..e].trim_end();
            let deep = raw.len() - raw.trim_start().len() > indent;
            if !raw.is_empty() {
                if !deep {
                    break;
                }
                last = self.at + raw.len();
            }
            self.at = (e + 1).min(self.text.len());
        }
        last
    }

    /// `|` and `>` with the lines under them.
    fn block(&mut self, start: usize, indent: usize) -> usize {
        let end = self.end_of_line(start);
        let header = self.text[start..end].trim_end();
        let last = self.under(end, indent).max(start + header.len());
        let body = self.text.get(end + 1..last).unwrap_or("");
        let depth = body.lines().find(|l| !l.trim().is_empty()).map_or(0, |l| l.len() - l.trim_start().len());
        let lines: Vec<&str> = body.lines().map(|l| l.get(depth..).unwrap_or("").trim_end_matches('\r')).collect();
        let mut value = if header.starts_with('|') {
            lines.join("\n")
        } else {
            let mut out = String::new();
            for (i, l) in lines.iter().enumerate() {
                let joined = i > 0 && !l.is_empty() && !lines[i - 1].is_empty();
                out.push_str(if joined { " " } else if l.is_empty() { "\n" } else { "" });
                out.push_str(l);
            }
            out
        };
        if !header.contains('-') && !value.is_empty() {
            value.push('\n');
        }
        self.push(value, start..last);
        last
    }

    fn list(&mut self, indent: usize) -> Result<usize, Error> {
        if self.path.len() > MAX_DEPTH {
            return Err(self.error("lists are nested too deep"));
        }
        let mut last = self.at;
        let mut i = 0;
        while let Some(l) = self.line()? {
            let t = &self.text[l.text.clone()];
            if l.indent != indent || !is_item(t) {
                break;
            }
            self.at = l.text.start + 1;
            let inside = t[1..].trim_start();
            let map = !inside.starts_with(['"', '\'', '{', '[', '|', '>', '#', '&', '*', '!']) && (inside.contains(": ") || inside.ends_with(':'));
            if map || is_item(inside) {
                // Maps in a list are data more than texts: passed over.
                let end = self.end_of_line(l.start);
                last = self.under(end, indent).max(l.text.end);
            } else {
                self.path.push(i.to_string());
                let done = self.value(indent, true);
                self.path.pop();
                last = done?;
            }
            i += 1;
        }
        Ok(last)
    }

    /// A string in quotes, on several lines too.
    fn quoted(&mut self) -> Result<(String, Range<usize>), Error> {
        let start = self.at;
        let double = self.text.as_bytes()[start] == b'"';
        let mut out = String::new();
        let mut chars = self.text[start + 1..].char_indices().peekable();
        while let Some((i, c)) = chars.next() {
            match c {
                '\'' if !double && chars.next_if(|(_, c)| *c == '\'').is_some() => out.push('\''),
                '"' if double => return Ok((out, start..start + i + 2)),
                '\'' if !double => return Ok((out, start..start + i + 2)),
                '\\' if double => {
                    // The letter and its digits.
                    let mut hex = |n: usize| char::from_u32(u32::from_str_radix(&chars.by_ref().take(n).skip(1).map(|(_, c)| c).collect::<String>(), 16).ok()?);
                    let c = match self.text[start + 1 + i + 1..].chars().next() {
                        Some('x') => hex(3),
                        Some('u') => hex(5),
                        Some('U') => hex(9),
                        c => {
                            chars.next();
                            match c {
                                Some('n') => Some('\n'),
                                Some('t') => Some('\t'),
                                Some('r') => Some('\r'),
                                Some('0') => Some('\0'),
                                Some('_') => Some('\u{a0}'),
                                Some('\n') => {
                                    while chars.next_if(|(_, c)| matches!(c, ' ' | '\t')).is_some() {}
                                    None
                                }
                                c => c,
                            }
                        }
                    };
                    out.extend(c);
                }
                '\n' => {
                    // One line break is a space, more of them are one less.
                    out.truncate(out.trim_end().len());
                    let mut breaks = 0;
                    while let Some((_, c)) = chars.next_if(|(_, c)| c.is_whitespace()) {
                        breaks += usize::from(c == '\n');
                    }
                    out.push_str(&if breaks == 0 { " ".to_string() } else { "\n".repeat(breaks) });
                }
                c => out.push(c),
            }
        }
        Err(self.error("a string has no end"))
    }

    /// Goes past `{…}` or `[…]`.
    fn flow(&mut self) -> Result<(), Error> {
        let mut depth = 0;
        while let Some(c) = self.text[self.at..].chars().next() {
            match c {
                '{' | '[' => depth += 1,
                '}' | ']' => depth -= 1,
                '"' | '\'' if self.text[..self.at].ends_with([' ', '{', '[', ',', ':', '\n']) => {
                    let (_, r) = self.quoted()?;
                    self.at = r.end;
                    continue;
                }
                _ => {}
            }
            self.at += c.len_utf8();
            if depth == 0 {
                return Ok(());
            }
        }
        Err(self.error("a bracket is not closed"))
    }
}

fn is_item(t: &str) -> bool {
    t == "-" || t.starts_with("- ")
}

/// A plain value without the comment after it.
fn plain(t: &str) -> &str {
    let end = t.match_indices('#').map(|(i, _)| i).find(|&i| i > 0 && t[..i].ends_with([' ', '\t'])).unwrap_or(t.len());
    t[..end].trim_end()
}

/// Whether a text may stand without quotes and still be read as this text.
fn may_be_plain(s: &str) -> bool {
    let special = ["true", "false", "yes", "no", "on", "off", "null", "~", "y", "n"];
    !s.is_empty()
        && s.trim() == s
        && !s.contains(['\n', '\r', '\t'])
        && !s.contains(": ")
        && !s.ends_with(':')
        && !s.contains(" #")
        && !s.starts_with(['-', '?', ':', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%', '@', '`', '='])
        && !special.iter().any(|x| s.eq_ignore_ascii_case(x))
        && !s.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '_' | ',' | '+' | 'e' | 'E' | ':' | '-'))
        && !s.chars().any(char::is_control)
}

fn double(s: &str) -> String {
    let mut out = String::from('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A value written in the way the old one was, if it can be.
fn written(value: &str, old: &str, indent: usize) -> String {
    let single = |s: &str| (!s.contains(['\n', '\r', '\t'])).then(|| format!("'{}'", s.replace('\'', "''")));
    match old.as_bytes().first() {
        Some(b'"') => double(value),
        Some(b'\'') => single(value).unwrap_or_else(|| double(value)),
        Some(b'|' | b'>') if !value.trim().is_empty() && !value.starts_with([' ', '\n']) && !value.contains(['\t', '\r']) => {
            // Folded lines would be joined by spaces: written as they are.
            let ends = value.len() - value.trim_end_matches('\n').len();
            let keep = match ends {
                0 => "-",
                1 => "",
                _ => "+",
            };
            let pad = " ".repeat(indent);
            let body: Vec<String> = value.trim_end_matches('\n').lines().map(|l| if l.is_empty() { String::new() } else { format!("{pad}{l}") }).collect();
            format!("|{keep}\n{}{}", body.join("\n"), "\n".repeat(ends.saturating_sub(1)))
        }
        _ if may_be_plain(value) => value.to_string(),
        _ => double(value),
    }
}

pub fn set(language: &str, text: &str, key: &Key, value: &str, order: &[Key]) -> Result<Option<Edits>, Error> {
    let tree = Tree::parse(language, text)?;
    if let Some(e) = tree.entries.iter().find(|e| e.key == *key) {
        let old = &text[e.range.clone()];
        let depth = old.lines().skip(1).find(|l| !l.trim().is_empty()).map_or(2, |l| l.len() - l.trim_start().len());
        return Ok(Some(vec![(e.range.clone(), written(value, old, depth))]));
    }
    let full = if text.trim().is_empty() { std::iter::once(&language.to_string()).chain(key).cloned().collect() } else { tree.full(key) };
    let style = tree.entries.iter().map(|e| &text[e.range.clone()]).find(|r| !r.starts_with(['|', '>'])).unwrap_or("");
    let name = |n: &String| if may_be_plain(n) { n.clone() } else { double(n) };
    let unit = tree
        .maps
        .iter()
        .filter_map(|(k, m)| Some(m.indent - tree.maps.get(k.split_last()?.1)?.indent.min(m.indent)))
        .find(|u| *u > 0)
        .unwrap_or(2);
    let lines = |names: &[String], indent: usize| {
        let mut out = String::new();
        for (i, n) in names.iter().enumerate() {
            out.push_str(&format!("\n{}{}:", " ".repeat(indent + i * unit), name(n)));
        }
        // Quotes as the file has them, where they are needed or everywhere.
        out + " " + &written(value, style, 0)
    };
    // The deepest group that is there takes the rest of the key.
    for depth in (0..full.len()).rev() {
        let at = &full[..depth];
        if let Some((end, indent)) = tree.empty.get(at) {
            return Ok(Some(vec![(*end..*end, lines(&full[depth..], indent + unit))]));
        }
        let Some(m) = tree.maps.get(at) else { continue };
        if m.members.iter().any(|(n, _)| *n == full[depth]) {
            return Ok(None); // A text or a list where a group should be.
        }
        let there = |n: &str| m.members.iter().any(|(x, _)| x == n);
        let order: Vec<Key> = order.iter().map(|k| tree.full(k)).collect();
        let before = follows(&full, &order, there);
        let end = m.members.iter().rev().find(|(n, _)| before.is_none_or(|b| b == n)).map(|(_, e)| *e);
        let Some(end) = end else { continue };
        // After a comment on the same line.
        let line = text[end..].find('\n').map_or(text.len(), |i| end + i);
        let end = end + text[end..line].trim_end().len();
        return Ok(Some(vec![(end..end, lines(&full[depth..], m.indent))]));
    }
    if tree.maps.is_empty() {
        let gap = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
        return Ok(Some(vec![(text.len()..text.len(), format!("{gap}{}\n", &lines(&full, 0)[1..]))]));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply;

    fn key(s: &str) -> Key {
        s.split('/').map(str::to_string).collect()
    }

    fn list(s: &str) -> Vec<String> {
        Tree::parse("en", s).unwrap().entries.iter().map(|e| format!("{}={}", e.key.join("/"), e.value)).collect()
    }

    fn edit(s: &str, k: &str, v: &str, order: &[&str]) -> String {
        let order: Vec<Key> = order.iter().map(|k| key(k)).collect();
        let e = set("en", s, &key(k), v, &order).unwrap().expect("a place for it");
        let out = apply(s, &e);
        assert!(list(&out).contains(&format!("{k}={v}")), "{out}");
        out
    }

    #[test]
    fn reads() {
        let s = "---\n# c\nen:\n  a: Hello # note\n  \"b c\": \"x\\n\\u0416 \\\"q\\\"\"\n  d:\n    e: 'it''s'\n    f: |\n      two\n        lines\n\n    g: >-\n      fold\n      ed\n  h:\n  - one\n  - two: 3\n    x: y\n  - \"three\"\n  i: {a: \"}\", b: c}\n  j: &x anchored\n  k:\n  l: more\n    lines\n  u: http://x.org#y\n";
        assert_eq!(
            list(s),
            ["a=Hello", "b c=x\nЖ \"q\"", "d/e=it's", "d/f=two\n  lines\n", "d/g=fold ed", "h/0=one", "h/2=three", "l=more lines", "u=http://x.org#y"]
        );
        assert_eq!(list("a: 1\r\nb:\r\n  c: x\r\n"), ["a=1", "b/c=x"]);
        assert!(list("").is_empty() && list("# only\n").is_empty() && list("en:\n").is_empty());
        assert_eq!(list("a: \"one\n  two\n\n  three\"\n"), ["a=one two\nthree"]);
    }

    #[test]
    fn broken() {
        for s in ["a", "a: \"x", "\ta: b", "a:\n    b: c\n  d: e\n", "a: [1", "- x\n", "a: b\n c: d\nx"] {
            assert!(Tree::parse("en", s).is_err(), "{s:?}");
        }
        let deep: String = (0..5000).map(|i| format!("{}a:\n", " ".repeat(i))).collect();
        assert!(Tree::parse("en", &deep).is_err());
    }

    #[test]
    fn changes_only_the_value() {
        let s = "en:\n  a: Hello # note\n  b: 'x'\n  c: \"y\"\n  d: |\n    old\n    text\n  e: z\n";
        assert_eq!(edit(s, "a", "Bye", &[]), s.replace("Hello", "Bye"));
        assert_eq!(edit(s, "a", "yes", &[]), s.replace("Hello", "\"yes\""));
        assert_eq!(edit(s, "a", "a: b", &[]), s.replace("Hello", "\"a: b\""));
        assert_eq!(edit(s, "b", "it's", &[]), s.replace("'x'", "'it''s'"));
        assert_eq!(edit(s, "c", "1\n2", &[]), s.replace("\"y\"", "\"1\\n2\""));
        assert_eq!(edit(s, "d", "n\n\nm\n", &[]), s.replace("    old\n    text", "    n\n\n    m"));
        assert_eq!(edit(s, "d", "one", &[]), s.replace("|\n    old\n    text", "|-\n    one"));
    }

    #[test]
    fn adds_next_to_its_neighbour() {
        let s = "en:\n    a: x # note\n    m:\n        n: y\n    z: q\n";
        assert_eq!(edit(s, "b", "1st", &["a", "b", "m/n"]), s.replace("# note\n", "# note\n    b: 1st\n"));
        assert_eq!(edit(s, "o", "v", &["m/n", "o"]), s.replace("n: y\n", "n: y\n    o: v\n"));
        assert_eq!(edit(s, "m/k/l", "v", &[]), s.replace("n: y\n", "n: y\n        k:\n            l: v\n"));
        assert_eq!(edit("en:\n", "a/b", "v", &[]), "en:\n  a:\n    b: v\n");
        assert_eq!(edit("", "a", "v", &[]), "en:\n  a: v\n");
        assert_eq!(edit("a: 'x'\n", "b", "v", &[]), "a: 'x'\nb: 'v'\n");
        assert_eq!(set("en", "a: x\n", &key("a/b"), "v", &[]).unwrap(), None);
    }
}
