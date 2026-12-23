//! The values of a JSON, YAML or TOML file with their places in the text.

use std::ops::Range;
use syntax::Lang;
use tree_sitter::Node as Ts;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Json,
    Yaml,
    Toml,
}

impl Format {
    pub fn of(lang: Lang) -> Option<Format> {
        match lang {
            Lang::Json => Some(Format::Json),
            Lang::Yaml => Some(Format::Yaml),
            Lang::Toml => Some(Format::Toml),
            _ => None,
        }
    }

    fn lang(self) -> Lang {
        match self {
            Format::Json => Lang::Json,
            Format::Yaml => Lang::Yaml,
            Format::Toml => Lang::Toml,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    Seq(Vec<Node>),
    Map(Vec<Pair>),
    /// An alias, a tagged value, a date: it may be anything.
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub range: Range<usize>,
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pair {
    pub key: String,
    pub key_range: Range<usize>,
    pub value: Node,
    /// The same key was there before.
    pub repeated: bool,
}

/// A step from a value into one of its parts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Key(String),
    Index(usize),
}

impl Node {
    pub fn get(&self, key: &str) -> Option<&Node> {
        self.pair(key).map(|p| &p.value)
    }

    pub fn pair(&self, key: &str) -> Option<&Pair> {
        self.pairs().iter().find(|p| p.key == key)
    }

    pub fn pairs(&self) -> &[Pair] {
        match &self.value {
            Value::Map(p) => p,
            _ => &[],
        }
    }

    pub fn items(&self) -> &[Node] {
        match &self.value {
            Value::Seq(s) => s,
            _ => &[],
        }
    }

    pub fn text(&self) -> Option<&str> {
        match &self.value {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }

    /// The path to what is at `byte`, and whether that is a key (else a value).
    pub fn at(&self, byte: usize) -> Option<(Vec<Step>, bool)> {
        let mut path = Vec::new();
        let mut n = self;
        loop {
            match &n.value {
                Value::Map(pairs) => {
                    if let Some(p) = pairs.iter().find(|p| (p.key_range.start..=p.key_range.end).contains(&byte)) {
                        path.push(Step::Key(p.key.clone()));
                        return Some((path, true));
                    }
                    let p = pairs.iter().rev().find(|p| (p.value.range.start..=p.value.range.end).contains(&byte))?;
                    path.push(Step::Key(p.key.clone()));
                    n = &p.value;
                }
                Value::Seq(items) => {
                    let i = items.iter().position(|v| (v.range.start..=v.range.end).contains(&byte))?;
                    path.push(Step::Index(i));
                    n = &items[i];
                }
                _ => return (n.range.start..=n.range.end).contains(&byte).then_some((path, false)),
            }
        }
    }
}

/// The file's value; `None` when it is broken, empty, or several documents.
pub fn parse(format: Format, text: &str) -> Option<Node> {
    let tree = syntax::parse_full(format.lang(), text, None)?;
    let root = tree.root_node();
    if root.has_error() {
        return None;
    }
    match format {
        Format::Json => json(kids(root).into_iter().next()?, text),
        Format::Yaml => {
            let docs = kids(root);
            let [doc] = docs[..] else { return None };
            kids(doc).into_iter().find(|k| matches!(k.kind(), "block_node" | "flow_node")).map(|n| yaml(n, text))
        }
        Format::Toml => Some(toml(root, text)),
    }
}

/// Named children, comments left out.
fn kids(n: Ts) -> Vec<Ts> {
    let mut c = n.walk();
    n.named_children(&mut c).filter(|k| k.kind() != "comment").collect()
}

fn src<'a>(n: Ts, text: &'a str) -> &'a str {
    text.get(n.byte_range()).unwrap_or_default()
}

fn number(s: &str) -> Value {
    s.replace('_', "").parse().map_or(Value::Unknown, Value::Number)
}

/// The text of a string in double quotes: JSON's escapes, the others stay as they are.
fn unquoted(s: &str) -> String {
    serde_json::from_str(s).unwrap_or_else(|_| s.get(1..s.len().saturating_sub(1)).unwrap_or_default().to_string())
}

fn map(pairs: Vec<(String, Range<usize>, Node)>) -> Value {
    let mut out: Vec<Pair> = Vec::with_capacity(pairs.len());
    let mut seen = std::collections::HashSet::new();
    for (key, key_range, value) in pairs {
        let repeated = !seen.insert(key.clone());
        out.push(Pair { key, key_range, value, repeated });
    }
    Value::Map(out)
}

fn json(n: Ts, text: &str) -> Option<Node> {
    let s = src(n, text);
    let value = match n.kind() {
        "object" => map(kids(n)
            .into_iter()
            .filter_map(|p| {
                let (k, v) = (p.child_by_field_name("key")?, p.child_by_field_name("value")?);
                Some((unquoted(src(k, text)), k.byte_range(), json(v, text)?))
            })
            .collect()),
        "array" => Value::Seq(kids(n).into_iter().filter_map(|k| json(k, text)).collect()),
        "string" => Value::Text(unquoted(s)),
        "number" => number(s),
        "true" | "false" => Value::Bool(s == "true"),
        "null" => Value::Null,
        _ => return None,
    };
    Some(Node { range: n.byte_range(), value })
}

fn yaml(n: Ts, text: &str) -> Node {
    let range = n.byte_range();
    let done = |value| Node { range: range.clone(), value };
    let mut inner = n;
    // `block_node` and `flow_node` wrap the value, after an anchor and a tag.
    while matches!(inner.kind(), "block_node" | "flow_node" | "plain_scalar") {
        let parts = kids(inner);
        if parts.iter().any(|k| k.kind() == "tag") {
            return done(Value::Unknown);
        }
        match parts.into_iter().find(|k| k.kind() != "anchor") {
            Some(k) => inner = k,
            None => return done(Value::Null),
        }
    }
    let s = src(inner, text);
    let pair = |p: Ts| {
        let k = p.child_by_field_name("key")?;
        let key = match yaml(k, text).value {
            Value::Text(t) => t,
            _ => src(k, text).to_string(),
        };
        let end = p.end_byte();
        let value = p.child_by_field_name("value").map_or(Node { range: end..end, value: Value::Null }, |v| yaml(v, text));
        Some((key, k.byte_range(), value))
    };
    let value = match inner.kind() {
        "block_mapping" | "flow_mapping" => map(kids(inner).into_iter().filter_map(pair).collect()),
        "block_sequence" => Value::Seq(
            kids(inner)
                .into_iter()
                .map(|i| kids(i).into_iter().next().map_or(Node { range: i.end_byte()..i.end_byte(), value: Value::Null }, |v| yaml(v, text)))
                .collect(),
        ),
        "flow_sequence" => Value::Seq(kids(inner).into_iter().map(|k| yaml(k, text)).collect()),
        "flow_pair" => map(pair(inner).into_iter().collect()),
        "double_quote_scalar" => Value::Text(unquoted(s)),
        "single_quote_scalar" => Value::Text(s.get(1..s.len().saturating_sub(1)).unwrap_or_default().replace("''", "'")),
        "string_scalar" | "block_scalar" => Value::Text(s.to_string()),
        "integer_scalar" | "float_scalar" => match number(s) {
            // `0o755`, `0x1f`, `.inf`.
            Value::Unknown => Value::Number(0.),
            v => v,
        },
        "boolean_scalar" => Value::Bool(s.eq_ignore_ascii_case("true")),
        "null_scalar" => Value::Null,
        _ => Value::Unknown,
    };
    done(value)
}

/// The names of a TOML key, `a."b.c".d`.
fn toml_key(k: Ts, text: &str, out: &mut Vec<(String, Range<usize>)>) {
    match k.kind() {
        "dotted_key" => kids(k).into_iter().for_each(|p| toml_key(p, text, out)),
        "quoted_key" => {
            let s = src(k, text);
            let name = if s.starts_with('"') { unquoted(s) } else { s.trim_matches('\'').to_string() };
            out.push((name, k.byte_range()));
        }
        _ => out.push((src(k, text).to_string(), k.byte_range())),
    }
}

fn toml_value(n: Ts, text: &str) -> Node {
    let s = src(n, text);
    let value = match n.kind() {
        "string" if s.starts_with("\"\"\"") || s.starts_with("'''") => Value::Text(s.get(3..s.len().saturating_sub(3)).unwrap_or_default().to_string()),
        "string" if s.starts_with('"') => Value::Text(unquoted(s)),
        "string" => Value::Text(s.trim_matches('\'').to_string()),
        "integer" | "float" => match number(s) {
            Value::Unknown => Value::Number(0.),
            v => v,
        },
        "boolean" => Value::Bool(s == "true"),
        "array" => Value::Seq(kids(n).into_iter().map(|k| toml_value(k, text)).collect()),
        "inline_table" => {
            let mut at = Node { range: n.byte_range(), value: Value::Map(Vec::new()) };
            kids(n).into_iter().for_each(|p| toml_pair(p, text, &mut at));
            return at;
        }
        _ => Value::Unknown,
    };
    Node { range: n.byte_range(), value }
}

fn toml_pair(p: Ts, text: &str, into: &mut Node) {
    let parts = kids(p);
    let [k, v] = parts[..] else { return };
    let mut keys = Vec::new();
    toml_key(k, text, &mut keys);
    let Some(((name, range), before)) = keys.split_last() else { return };
    let Some(at) = toml_table(into, before, v.end_byte(), false) else { return };
    if let Value::Map(pairs) = &mut at.value {
        let repeated = pairs.iter().any(|p| p.key == *name);
        pairs.push(Pair { key: name.clone(), key_range: range.clone(), value: toml_value(v, text), repeated });
    }
}

/// The table at `keys` under `at`, made when it is not there; for `[[…]]` a new one at the end
/// of the list. `None` when something else has the name.
fn toml_table<'a>(at: &'a mut Node, keys: &[(String, Range<usize>)], end: usize, list: bool) -> Option<&'a mut Node> {
    let mut at = at;
    for (i, (name, range)) in keys.iter().enumerate() {
        let new_item = list && i + 1 == keys.len();
        let Value::Map(pairs) = &mut at.value else { return None };
        let k = match pairs.iter().position(|p| p.key == *name) {
            Some(k) => k,
            None => {
                let value = if new_item { Value::Seq(Vec::new()) } else { Value::Map(Vec::new()) };
                pairs.push(Pair { key: name.clone(), key_range: range.clone(), value: Node { range: range.start..end, value }, repeated: false });
                pairs.len() - 1
            }
        };
        at = &mut pairs[k].value;
        at.range.end = at.range.end.max(end);
        if matches!(at.value, Value::Seq(_)) {
            let Value::Seq(items) = &mut at.value else { return None };
            if new_item {
                items.push(Node { range: range.start..end, value: Value::Map(Vec::new()) });
            }
            at = items.last_mut()?;
            at.range.end = at.range.end.max(end);
        }
    }
    Some(at)
}

fn toml(root: Ts, text: &str) -> Node {
    let mut out = Node { range: root.byte_range(), value: Value::Map(Vec::new()) };
    for n in kids(root) {
        if n.kind() == "pair" {
            toml_pair(n, text, &mut out);
            continue;
        }
        let parts = kids(n);
        let Some((head, pairs)) = parts.split_first() else { continue };
        let mut keys = Vec::new();
        toml_key(*head, text, &mut keys);
        let Some(at) = toml_table(&mut out, &keys, n.end_byte(), n.kind() == "table_array_element") else { continue };
        for p in pairs {
            toml_pair(*p, text, at);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(n: &Node) -> String {
        match &n.value {
            Value::Null => "null".into(),
            Value::Bool(b) => b.to_string(),
            Value::Number(x) => x.to_string(),
            Value::Text(t) => format!("{t:?}"),
            Value::Seq(s) => format!("[{}]", s.iter().map(show).collect::<Vec<_>>().join(" ")),
            Value::Map(m) => format!("{{{}}}", m.iter().map(|p| format!("{}:{}", p.key, show(&p.value))).collect::<Vec<_>>().join(" ")),
            Value::Unknown => "?".into(),
        }
    }

    #[test]
    fn json_values() {
        let t = "// note\r\n{\"a\\n\": [1, -2.5e3, true, null], \"й\": {\"🙂\": \"x\\ty\"}}";
        assert_eq!(show(&parse(Format::Json, t).unwrap()), "{a\n:[1 -2500 true null] й:{🙂:\"x\\ty\"}}");
        assert_eq!(parse(Format::Json, "{\"a\": }"), None);
        assert_eq!(parse(Format::Json, ""), None);
    }

    #[test]
    fn yaml_values() {
        let t = "# c\na: 1\nb:\n  - x: yes\n    y: 'it''s'\n  - &n [q, \"w\", 1.5]\n  - *n\nc: |\n  text\nd:\ne: !reset []\nf: {g: true, h}\n\"on\": ~\n";
        assert_eq!(show(&parse(Format::Yaml, t).unwrap()), "{a:1 b:[{x:\"yes\" y:\"it's\"} [\"q\" \"w\" 1.5] ?] c:\"|\\n  text\" d:null e:? f:{g:true} on:null}");
        assert_eq!(parse(Format::Yaml, "a: 1\n---\nb: 2\n"), None);
        assert_eq!(parse(Format::Yaml, "a: [\n"), None);
    }

    #[test]
    fn toml_values() {
        let t = "top = 1\n[a.b]\nc.d = 'x'\n\"e f\" = [1, {g = true}]\n[[a.l]]\nn = 1\n[[a.l]]\nn = 1979-05-27\n[a.l.sub]\nz = \"\\\"\"\n";
        assert_eq!(show(&parse(Format::Toml, t).unwrap()), "{top:1 a:{b:{c:{d:\"x\"} e f:[1 {g:true}]} l:[{n:1} {n:? sub:{z:\"\\\"\"}}]}}");
        // Not valid, but no reason to fall over.
        assert!(parse(Format::Toml, "a = 1\n[a.b]\nc = 1\n").is_some());
    }

    #[test]
    fn repeated_keys_and_places() {
        let t = "a: 1\nb:\n  - c: x\na: 2\n";
        let n = parse(Format::Yaml, t).unwrap();
        assert_eq!(n.pairs().iter().map(|p| p.repeated).collect::<Vec<_>>(), [false, false, true]);
        let at = |s: &str| n.at(t.find(s).unwrap()).unwrap();
        assert_eq!(at("c:"), (vec![Step::Key("b".into()), Step::Index(0), Step::Key("c".into())], true));
        assert_eq!(at("x\n"), (vec![Step::Key("b".into()), Step::Index(0), Step::Key("c".into())], false));
    }
}
