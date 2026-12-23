//! YAML read as a JSON value, over the syntax tree the editor's highlighting already uses:
//! mappings, sequences, all scalar styles, anchors, aliases and merge keys. Tags are skipped.
//! Only the first document of a file is read.

use serde_json::{Map, Value};
use std::collections::HashMap;
use syntax::{Lang, Node};

/// Deeper than this and the rest is left out.
const MAX_DEPTH: usize = 200;
/// Aliases copy what they name: a small file must not grow into gigabytes.
const MAX_VALUES: usize = 2_000_000;

pub struct Parsed {
    pub value: Value,
    /// The first line (from 0) that is not valid YAML; `value` is what could be read around it.
    pub broken: Option<usize>,
}

pub fn parse(text: &str) -> Result<Parsed, String> {
    let whole = read(text)?;
    if whole.broken.is_none() || !whole.value.is_null() {
        return Ok(whole);
    }
    // The parser gave up on all of it: read what stands above the top-level entry at fault.
    let entry = |l: &str| l.starts_with(|c: char| !c.is_whitespace() && !"#-]}".contains(c));
    let mut starts = Vec::new();
    let mut at = 0;
    for (row, l) in text.split_inclusive('\n').enumerate() {
        if entry(l) {
            starts.push((at, row));
        }
        at += l.len();
    }
    let good = starts.partition_point(|&(at, _)| read(&text[..at]).is_ok_and(|p| p.broken.is_none()));
    // The first of them stands above nothing, so it is always good.
    match good.checked_sub(1).and_then(|i| starts.get(i)) {
        Some(&(at, row)) if at > 0 => Ok(Parsed { value: read(&text[..at])?.value, broken: Some(row) }),
        _ => Ok(whole),
    }
}

fn read(text: &str) -> Result<Parsed, String> {
    let tree = syntax::parse_full(Lang::Yaml, text, None).ok_or("The YAML could not be read")?;
    let root = tree.root_node();
    let mut r = Reader { text, anchors: HashMap::new(), values: 0 };
    let value = children(root).into_iter().find(|n| n.kind() == "document").map_or(Value::Null, |d| r.content(d, 0));
    if r.values > MAX_VALUES {
        return Err("The YAML file is too large".into());
    }
    Ok(Parsed { value, broken: root.has_error().then(|| first_error(root)) })
}

fn first_error(root: Node) -> usize {
    let mut n = root;
    loop {
        if n.is_error() || n.is_missing() {
            return n.start_position().row;
        }
        let mut w = n.walk();
        let next = n.children(&mut w).find(|c| c.has_error() || c.is_missing());
        match next {
            Some(c) => n = c,
            None => return n.start_position().row,
        }
    }
}

fn children(n: Node) -> Vec<Node> {
    let mut w = n.walk();
    n.named_children(&mut w).collect()
}

struct Reader<'a> {
    text: &'a str,
    anchors: HashMap<&'a str, (Value, usize)>,
    /// Values made so far, those of aliases included.
    values: usize,
}

impl<'a> Reader<'a> {
    fn src(&self, n: Node) -> &'a str {
        self.text.get(n.byte_range()).unwrap_or("")
    }

    /// The value of a node that wraps one: a document, a `block_node`, a `flow_node`.
    fn content(&mut self, n: Node, depth: usize) -> Value {
        let mut anchor = None;
        let mut value = Value::Null;
        let before = self.values;
        for c in children(n) {
            match c.kind() {
                "anchor" => anchor = Some(self.src(c).trim_start_matches('&')),
                "tag" | "comment" => {}
                _ => value = self.value(c, depth + 1),
            }
        }
        if let Some(a) = anchor {
            self.anchors.insert(a, (value.clone(), self.values - before));
        }
        value
    }

    fn value(&mut self, n: Node, depth: usize) -> Value {
        self.values += 1;
        if depth > MAX_DEPTH || self.values > MAX_VALUES {
            return Value::Null;
        }
        match n.kind() {
            "block_node" | "flow_node" => self.content(n, depth),
            "block_mapping" | "flow_mapping" => {
                let mut m = Map::new();
                for p in children(n) {
                    match p.kind() {
                        "block_mapping_pair" | "flow_pair" => self.pair(p, &mut m, depth),
                        // `{a, b: 1}`: a key without a value.
                        "flow_node" => {
                            let k = self.content(p, depth);
                            m.insert(key(k), Value::Null);
                        }
                        _ => {}
                    }
                }
                Value::Object(m)
            }
            "block_sequence" | "flow_sequence" => {
                let mut v = Vec::new();
                for i in children(n) {
                    match i.kind() {
                        "block_sequence_item" => v.push(self.content(i, depth)),
                        "flow_node" => v.push(self.content(i, depth)),
                        "flow_pair" => {
                            let mut m = Map::new();
                            self.pair(i, &mut m, depth);
                            v.push(Value::Object(m));
                        }
                        _ => {}
                    }
                }
                Value::Array(v)
            }
            "alias" => {
                let name = self.src(n).trim_start_matches('*');
                match self.anchors.get(name) {
                    Some((v, size)) if self.values + size <= MAX_VALUES => {
                        self.values += size;
                        v.clone()
                    }
                    Some(_) => {
                        self.values = MAX_VALUES + 1;
                        Value::Null
                    }
                    None => Value::Null,
                }
            }
            "plain_scalar" => plain(&fold(self.src(n))),
            "single_quote_scalar" => Value::String(fold(inner(self.src(n))).replace("''", "'")),
            "double_quote_scalar" => Value::String(escapes(&fold(inner(self.src(n))))),
            "block_scalar" => Value::String(block(self.src(n))),
            _ => Value::Null,
        }
    }

    fn pair(&mut self, p: Node, m: &mut Map<String, Value>, depth: usize) {
        let k = p.child_by_field_name("key").map_or(Value::Null, |k| self.value(k, depth + 1));
        let v = p.child_by_field_name("value").map_or(Value::Null, |v| self.value(v, depth + 1));
        let k = key(k);
        if k != "<<" {
            m.insert(k, v);
            return;
        }
        // A merge key: what the mapping has itself wins, wherever it stands.
        let from = match v {
            Value::Array(a) => a,
            v => vec![v],
        };
        for o in from {
            if let Value::Object(o) = o {
                for (k, v) in o {
                    m.entry(k).or_insert(v);
                }
            }
        }
    }
}

/// A key as JSON has it: `200:` and `true:` become text.
fn key(v: Value) -> String {
    match v {
        Value::String(s) => s,
        v => v.to_string(),
    }
}

fn inner(s: &str) -> &str {
    s.get(1..s.len().saturating_sub(1)).unwrap_or("")
}

/// A flow scalar over several lines: a line break is a space, an empty line a line break.
fn fold(s: &str) -> String {
    if !s.contains('\n') {
        return s.to_string();
    }
    let mut out = String::new();
    let mut breaks = 0;
    for (i, l) in s.lines().enumerate() {
        let l = if i == 0 { l.trim_end() } else { l.trim() };
        if i > 0 {
            breaks += 1;
        }
        if l.is_empty() && i > 0 {
            continue;
        }
        if breaks == 1 {
            // A `\` at the end of a line of a double-quoted scalar joins without a space.
            if !out.ends_with('\\') {
                out.push(' ');
            } else {
                out.pop();
            }
        } else {
            out.extend(std::iter::repeat_n('\n', breaks.max(1) - 1));
        }
        breaks = 0;
        out.push_str(l);
    }
    out
}

fn plain(s: &str) -> Value {
    let t = s.trim();
    match t {
        "" | "~" | "null" | "Null" | "NULL" => return Value::Null,
        "true" | "True" | "TRUE" => return Value::Bool(true),
        "false" | "False" | "FALSE" => return Value::Bool(false),
        _ => {}
    }
    let digits = t.trim_start_matches(['-', '+']);
    if t.len() - digits.len() <= 1 && digits.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
        if let Some(n) = digits.strip_prefix("0x").and_then(|h| i64::from_str_radix(h, 16).ok()) {
            return n.into();
        }
        if let Some(n) = digits.strip_prefix("0o").and_then(|h| i64::from_str_radix(h, 8).ok()) {
            return n.into();
        }
        let t = t.trim_start_matches('+');
        if let Ok(n) = t.parse::<i64>() {
            return n.into();
        }
        if digits.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'-' | b'+')) {
            if let Some(n) = t.parse::<f64>().ok().and_then(serde_json::Number::from_f64) {
                return Value::Number(n);
            }
        }
    }
    Value::String(t.to_string())
}

fn escapes(s: &str) -> String {
    fn code(chars: &mut std::str::Chars, digits: usize) -> char {
        let hex: String = chars.by_ref().take(digits).collect();
        u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32).unwrap_or('\u{fffd}')
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(e) = chars.next() else { break };
        out.push(match e {
            'x' => code(&mut chars, 2),
            'u' => code(&mut chars, 4),
            'U' => code(&mut chars, 8),
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '0' => '\0',
            'e' => '\u{1b}',
            'N' => '\u{85}',
            '_' => '\u{a0}',
            e => e,
        });
    }
    out
}

/// `|` keeps the lines, `>` folds them; `-` drops the last line break, `+` keeps them all.
fn block(s: &str) -> String {
    let (head, body) = s.split_once('\n').unwrap_or((s, ""));
    let head = head.split('#').next().unwrap_or("");
    let lines: Vec<&str> = body.lines().collect();
    let indent = lines.iter().find(|l| !l.trim().is_empty()).map_or(0, |l| l.len() - l.trim_start_matches(' ').len());
    let lines: Vec<&str> = lines.into_iter().map(|l| l.get(indent..).unwrap_or("").trim_end_matches('\r')).collect();
    let mut out = String::new();
    if head.starts_with('>') {
        let own = |l: &str| l.is_empty() || l.starts_with([' ', '\t']);
        for (i, l) in lines.iter().enumerate() {
            out.push_str(l);
            match lines.get(i + 1) {
                // Between two lines of text: a space. The first of the empty lines after a
                // line of text ends that line; the others are line breaks.
                Some(next) if !own(l) && !own(next) => out.push(' '),
                Some(next) if !own(l) && next.is_empty() && lines[i + 1..].iter().find(|l| !l.is_empty()).is_some_and(|l| !own(l)) => {}
                _ => out.push('\n'),
            }
        }
    } else {
        for l in &lines {
            out.push_str(l);
            out.push('\n');
        }
    }
    if !head.contains('+') {
        let kept = out.trim_end_matches('\n').len();
        out.truncate(kept);
        if !head.contains('-') && !out.is_empty() {
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn yaml(t: &str) -> Value {
        let p = parse(t).unwrap();
        assert_eq!(p.broken, None, "{t}");
        p.value
    }

    #[test]
    fn mappings_sequences_and_scalars() {
        let t = "openapi: 3.0.0 # comment\ninfo:\n  title: \"Pets \\u00e9\"\n  version: '1.0'\npaths:\n  /pets/{id}:\n    get:\n      tags: [a, 'b c', 3]\n      responses:\n        200:\n          x: {a: 1, b: , c: [ ]}\nlist:\n- 1\n- -2.5\n- true\n- ~\n- k: v\n  l: w\n-\n  - nested\n";
        assert_eq!(
            yaml(t),
            json!({
                "openapi": "3.0.0", "info": {"title": "Pets é", "version": "1.0"},
                "paths": {"/pets/{id}": {"get": {"tags": ["a", "b c", 3], "responses": {"200": {"x": {"a": 1, "b": null, "c": []}}}}}},
                "list": [1, -2.5, true, null, {"k": "v", "l": "w"}, ["nested"]],
            })
        );
    }

    // Empty lines at the end of a `|+` text are not part of its node, and are left out.
    #[test]
    fn text_over_lines() {
        let t = "a: |\n  one\n    two\n\n  three\nb: >-\n  one\n  two\n\n  three\nc: plain\n  goes on\nd: |+\n  x\n\ne: \"q\n  r\"\nf: Привіт 😀\n";
        assert_eq!(yaml(t), json!({"a": "one\n  two\n\nthree\n", "b": "one two\nthree", "c": "plain goes on", "d": "x\n", "e": "q r", "f": "Привіт 😀"}));
        assert_eq!(yaml("a: |\r\n  one\r\n  two\r\nb: 1\r\n"), json!({"a": "one\ntwo\n", "b": 1}));
    }

    #[test]
    fn anchors_and_merges() {
        let t = "base: &b\n  x: 1\n  y: 2\nuse:\n  <<: *b\n  y: 3\nsame: *b\nunknown: *nope\n";
        assert_eq!(yaml(t), json!({"base": {"x": 1, "y": 2}, "use": {"x": 1, "y": 3}, "same": {"x": 1, "y": 2}, "unknown": null}));
    }

    #[test]
    fn an_alias_bomb_is_refused() {
        let mut t = "a0: &a0 [x, x, x, x, x, x, x, x, x, x]\n".to_string();
        for i in 1..12 {
            let refs = vec![format!("*a{}", i - 1); 10].join(", ");
            t.push_str(&format!("a{i}: &a{i} [{refs}]\n"));
        }
        assert!(parse(&t).is_err());
    }

    #[test]
    fn broken_and_empty() {
        assert_eq!(yaml(""), Value::Null);
        let p = parse("a: 1\nb: [1, 2\nc: }\n").unwrap();
        assert_eq!((p.value, p.broken), (json!({"a": 1}), Some(1)));
        let deep = "[".repeat(5000) + &"]".repeat(5000);
        let _ = parse(&deep);
    }
}
