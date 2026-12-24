//! JSON, YAML and TOML into each other, and XML into them. What the other format cannot hold
//! is counted, so that it can be said before anything is written.

use crate::{Format, Job, Kind, Node, Source, Tree, PAGE};
use configs::tree as parsed;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

/// Texts nested deeper are refused.
const MAX_DEPTH: usize = 90;
/// Texts up to this size are converted.
pub const MAX_BYTES: usize = 64 << 20;

/// Something the result does not have as the source did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Loss {
    Comments,
    /// TOML has no null: such keys are left out.
    Nulls,
    /// `!tag` of YAML.
    Tags,
    /// `&anchor` and `*alias`: the values are written out.
    Anchors,
    /// Of several documents of YAML only the first is read.
    Documents,
    /// The last value of a repeated key stays.
    RepeatedKeys,
    /// Dates become text.
    Dates,
    /// Integers of more than 64 bits, more digits than a number keeps.
    Numbers,
    /// Infinity and NaN become text.
    NotFinite,
    /// The order of text and elements of XML that are mixed.
    Mixed,
    /// `<?…?>` and `<!DOCTYPE …>`.
    Instructions,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Converted {
    pub text: String,
    pub losses: Vec<(Loss, usize)>,
}

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Null,
    Bool(bool),
    /// Digits as written, in the way JSON writes them.
    Number(String),
    NotFinite(&'static str),
    Text(String),
    Date(String),
    Seq(Vec<Value>),
    Map(Vec<(String, Value)>),
}

#[derive(Default)]
struct Losses(BTreeMap<Loss, usize>);

impl Losses {
    fn add(&mut self, l: Loss, n: usize) {
        if n > 0 {
            *self.0.entry(l).or_default() += n;
        }
    }
}

/// `Err`: the text has an error, or the other format cannot hold it at all.
pub fn convert(text: &str, from: Format, to: Format) -> Result<Converted, String> {
    if text.len() > MAX_BYTES {
        return Err(format!("Texts up to {} MB are converted", MAX_BYTES >> 20));
    }
    let mut lost = Losses::default();
    let v = match from {
        Format::Json | Format::JsonLines | Format::Xml => read_tree(text, from, &mut lost)?,
        Format::Yaml => read_yaml(text, &mut lost)?,
        Format::Toml => read_toml(text, &mut lost)?,
    };
    let text = match to {
        Format::Json => {
            let mut out = String::new();
            json(&v, 0, &mut lost, &mut out);
            out.push('\n');
            out
        }
        Format::JsonLines => {
            let Value::Seq(items) = &v else { return Err("JSON Lines needs a list at the top".into()) };
            let mut out = String::new();
            for v in items {
                let mut one = String::new();
                json(v, 0, &mut lost, &mut one);
                out.push_str(format::json::format(&one, format::json::Style::Lines)?.trim_end());
                out.push('\n');
            }
            out
        }
        Format::Yaml => {
            let mut out = String::new();
            yaml(&v, 0, false, &mut out);
            out
        }
        Format::Toml => {
            let Value::Map(m) = &v else { return Err("TOML needs keys at the top, and this has none there".into()) };
            let mut out = String::new();
            toml(m, &mut Vec::new(), &mut lost, &mut out);
            out
        }
        Format::Xml => return Err("Nothing is converted into XML".into()),
    };
    Ok(Converted { text, losses: lost.0.into_iter().collect() })
}

// --- Reading ---------------------------------------------------------------------------------

fn put(m: &mut Vec<(String, Value)>, places: &mut HashMap<String, usize>, k: String, v: Value, lost: &mut Losses) {
    match places.get(&k) {
        Some(&i) => {
            lost.add(Loss::RepeatedKeys, 1);
            m[i].1 = v;
        }
        None => {
            places.insert(k.clone(), m.len());
            m.push((k, v));
        }
    }
}

fn read_tree(text: &str, format: Format, lost: &mut Losses) -> Result<Value, String> {
    let tree = Tree::read(Source::Text(text.into()), format, &Job::default()).ok_or("Cancelled")??;
    if let Some(p) = tree.problems.first.first() {
        let line = text.as_bytes()[..p.at.min(text.len())].iter().filter(|c| **c == b'\n').count() + 1;
        return Err(format!("Line {line}: {}", p.message));
    }
    if tree.stats.depth > MAX_DEPTH {
        return Err(format!("Nested deeper than {MAX_DEPTH} levels"));
    }
    if tree.root().count == 0 {
        return Err("The text is empty".into());
    }
    if format == Format::Xml {
        let mut m = Vec::new();
        for c in tree.page(tree.root(), 0) {
            match c.kind {
                Kind::Element => m.push((tree.key(&c).unwrap_or_default(), element(&tree, &c, lost))),
                Kind::Comment => lost.add(Loss::Comments, 1),
                Kind::Instruction => lost.add(Loss::Instructions, 1),
                _ => lost.add(Loss::Mixed, 1),
            }
        }
        return Ok(Value::Map(m));
    }
    lost.add(Loss::Comments, tree.stats.comments);
    Ok(json_value(&tree, &tree.top(), lost))
}

fn children<'a>(tree: &'a Tree, n: &'a Node) -> impl Iterator<Item = Node> + 'a {
    (0..n.count.div_ceil(PAGE)).flat_map(|p| tree.page(n, p))
}

/// As deep as [`MAX_DEPTH`].
fn json_value(tree: &Tree, n: &Node, lost: &mut Losses) -> Value {
    match n.kind {
        Kind::Object => {
            let (mut m, mut places) = (Vec::new(), HashMap::new());
            for c in children(tree, n) {
                put(&mut m, &mut places, tree.key(&c).unwrap_or_default(), json_value(tree, &c, lost), lost);
            }
            Value::Map(m)
        }
        Kind::Array | Kind::Root => Value::Seq(children(tree, n).map(|c| json_value(tree, &c, lost)).collect()),
        Kind::Bool => Value::Bool(tree.value(n, 8).0 == "true"),
        Kind::Null | Kind::Missing => Value::Null,
        Kind::Number => number(&tree.value(n, usize::MAX).0),
        _ => Value::Text(tree.value(n, usize::MAX).0),
    }
}

/// A number of JSON5, YAML or TOML in the way of JSON, its digits kept.
fn number(raw: &str) -> Value {
    let t = raw.replace('_', "");
    let (sign, digits) = match t.strip_prefix('-') {
        Some(d) => ("-", d),
        None => ("", t.strip_prefix('+').unwrap_or(&t)),
    };
    match digits.trim_start_matches('.').to_ascii_lowercase().as_str() {
        "inf" | "infinity" => return Value::NotFinite(if sign == "-" { "-inf" } else { "inf" }),
        "nan" => return Value::NotFinite("nan"),
        _ => {}
    }
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(d) = digits.to_ascii_lowercase().strip_prefix(prefix) {
            return u128::from_str_radix(d, radix).map_or(Value::Text(raw.into()), |n| Value::Number(format!("{sign}{n}")));
        }
    }
    // `.5`, `5.`, `007`.
    let (mantissa, exponent) = digits.split_at(digits.find(['e', 'E']).unwrap_or(digits.len()));
    let (whole, part) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if !whole.bytes().chain(part.bytes()).all(|c| c.is_ascii_digit()) || (whole.is_empty() && part.is_empty()) {
        return Value::Text(raw.into());
    }
    let whole = Some(whole.trim_start_matches('0')).filter(|w| !w.is_empty()).unwrap_or("0");
    let point = if mantissa.contains('.') { format!(".{}", if part.is_empty() { "0" } else { part }) } else { String::new() };
    Value::Number(format!("{sign}{whole}{point}{exponent}"))
}

/// As `xmltodict` has it: attributes are `@name`, text beside them `#text`, elements of one
/// name a list.
fn element(tree: &Tree, n: &Node, lost: &mut Losses) -> Value {
    let mut m: Vec<(String, Value)> = Vec::new();
    let mut lists: HashMap<String, (usize, bool)> = HashMap::new();
    let mut text = String::new();
    let (mut pieces, mut elements) = (0, 0);
    for c in children(tree, n) {
        match c.kind {
            Kind::Attribute => m.push((format!("@{}", tree.key(&c).unwrap_or_default()), Value::Text(tree.value(&c, usize::MAX).0))),
            Kind::Element => {
                elements += 1;
                let (k, v) = (tree.key(&c).unwrap_or_default(), element(tree, &c, lost));
                match lists.get_mut(&k) {
                    None => {
                        lists.insert(k.clone(), (m.len(), false));
                        m.push((k, v));
                    }
                    Some((at, list)) => {
                        if !*list {
                            let first = std::mem::replace(&mut m[*at].1, Value::Null);
                            m[*at].1 = Value::Seq(vec![first]);
                            *list = true;
                        }
                        if let Value::Seq(s) = &mut m[*at].1 {
                            s.push(v);
                        }
                    }
                }
            }
            Kind::Text | Kind::CData => {
                pieces += 1;
                text.push_str(&tree.value(&c, usize::MAX).0);
            }
            Kind::Comment => lost.add(Loss::Comments, 1),
            _ => lost.add(Loss::Instructions, 1),
        }
    }
    if pieces > 0 && elements > 0 {
        lost.add(Loss::Mixed, 1);
    }
    match (m.is_empty(), pieces) {
        (true, 0) => Value::Null,
        (true, _) => Value::Text(text),
        (false, 0) => Value::Map(m),
        (false, _) => {
            m.push(("#text".into(), Value::Text(text)));
            Value::Map(m)
        }
    }
}

/// Looks at every node of a syntax tree, without recursion.
fn each_node(lang: syntax::Lang, text: &str, mut f: impl FnMut(&str, &str)) {
    let Some(tree) = syntax::parse_full(lang, text, None) else { return };
    let mut c = tree.walk();
    loop {
        let n = c.node();
        f(n.kind(), text.get(n.byte_range()).unwrap_or_default());
        if c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                return;
            }
        }
    }
}

/// Whether a reader that keeps numbers in 64 bits changes this one.
fn is_rounded(raw: &str) -> bool {
    match number(raw) {
        Value::Number(n) if n.contains(['.', 'e', 'E']) => {
            let digits = n.split(['e', 'E']).next().unwrap_or_default().chars().filter(char::is_ascii_digit).collect::<String>();
            digits.trim_start_matches('0').trim_end_matches('0').len() > 17 || !n.parse::<f64>().is_ok_and(f64::is_finite)
        }
        Value::Number(n) => n.parse::<i64>().is_err(),
        _ => false,
    }
}

fn read_yaml(text: &str, lost: &mut Losses) -> Result<Value, String> {
    if crate::tree::nesting(text) > MAX_DEPTH {
        return Err(format!("Nested deeper than {MAX_DEPTH} levels"));
    }
    let p = http_client::yaml::parse(text)?;
    if let Some(line) = p.broken {
        return Err(format!("Line {}: the YAML has an error", line + 1));
    }
    let mut documents = 0;
    each_node(syntax::Lang::Yaml, text, |kind, src| match kind {
        "comment" => lost.add(Loss::Comments, 1),
        "tag" => lost.add(Loss::Tags, 1),
        "alias" => lost.add(Loss::Anchors, 1),
        "document" => documents += 1,
        "integer_scalar" | "float_scalar" if is_rounded(src) => lost.add(Loss::Numbers, 1),
        _ => {}
    });
    if documents > 1 {
        lost.add(Loss::Documents, documents - 1);
    }
    // A repeated key: the reader has already taken the last value.
    if let Some(n) = parsed::parse(parsed::Format::Yaml, text) {
        let mut left = vec![&n];
        while let Some(n) = left.pop() {
            lost.add(Loss::RepeatedKeys, n.pairs().iter().filter(|p| p.repeated).count());
            left.extend(n.pairs().iter().map(|p| &p.value).chain(n.items()));
        }
    }
    Ok(from_serde(p.value))
}

fn from_serde(v: serde_json::Value) -> Value {
    use serde_json::Value as J;
    match v {
        J::Null => Value::Null,
        J::Bool(b) => Value::Bool(b),
        J::Number(n) => Value::Number(n.to_string()),
        // `.inf` and `.nan` come as text, and so they go.
        J::String(s) => Value::Text(s),
        J::Array(a) => Value::Seq(a.into_iter().map(from_serde).collect()),
        J::Object(o) => Value::Map(o.into_iter().map(|(k, v)| (k, from_serde(v))).collect()),
    }
}

fn read_toml(text: &str, lost: &mut Losses) -> Result<Value, String> {
    if crate::tree::nesting(text) > MAX_DEPTH {
        return Err(format!("Nested deeper than {MAX_DEPTH} levels"));
    }
    let n = parsed::parse(parsed::Format::Toml, text).ok_or("The TOML has an error")?;
    each_node(syntax::Lang::Toml, text, |kind, _| {
        if kind == "comment" {
            lost.add(Loss::Comments, 1);
        }
    });
    Ok(toml_value(n, text, lost))
}

fn toml_value(n: parsed::Node, text: &str, lost: &mut Losses) -> Value {
    let raw = text.get(n.range).unwrap_or_default();
    match n.value {
        parsed::Value::Null => Value::Null,
        parsed::Value::Bool(b) => Value::Bool(b),
        parsed::Value::Number(_) => number(raw),
        parsed::Value::Text(_) => Value::Text(toml_string(raw)),
        parsed::Value::Unknown => Value::Date(raw.to_string()),
        parsed::Value::Seq(s) => Value::Seq(s.into_iter().map(|v| toml_value(v, text, lost)).collect()),
        parsed::Value::Map(m) => {
            let (mut out, mut places) = (Vec::new(), HashMap::new());
            for p in m {
                let v = toml_value(p.value, text, lost);
                put(&mut out, &mut places, p.key, v, lost);
            }
            Value::Map(out)
        }
    }
}

/// A string of TOML without its quotes and escapes.
pub(crate) fn toml_string(raw: &str) -> String {
    let first_line = |s: &str| s.strip_prefix("\r\n").or(s.strip_prefix('\n')).unwrap_or(s).to_string();
    if let Some(s) = raw.strip_prefix("'''").and_then(|s| s.strip_suffix("'''")) {
        return first_line(s);
    }
    if let Some(s) = raw.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        return s.to_string();
    }
    let s = match raw.strip_prefix("\"\"\"").and_then(|s| s.strip_suffix("\"\"\"")) {
        Some(s) => first_line(s),
        None => raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(raw).to_string(),
    };
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(e) = chars.next() else { break };
        match e {
            'u' | 'U' => {
                let hex: String = chars.by_ref().take(if e == 'u' { 4 } else { 8 }).collect();
                out.push(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32).unwrap_or('\u{fffd}'));
            }
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            'b' => out.push('\u{8}'),
            'f' => out.push('\u{c}'),
            'e' => out.push('\u{1b}'),
            // At the end of a line: up to the next word.
            c if c.is_whitespace() => while chars.next_if(|c| c.is_whitespace()).is_some() {},
            c => out.push(c),
        }
    }
    out
}

/// A scalar of YAML as text, whatever way it is written.
pub(crate) fn yaml_scalar(raw: &str) -> String {
    match http_client::yaml::parse(raw).map(|p| p.value) {
        Ok(serde_json::Value::String(s)) => s,
        _ => raw.to_string(),
    }
}

// --- Writing ---------------------------------------------------------------------------------

fn quoted(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

fn indent(depth: usize, out: &mut String) {
    out.extend(std::iter::repeat_n("  ", depth));
}

fn json(v: &Value, depth: usize, lost: &mut Losses, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(n),
        Value::NotFinite(s) => {
            lost.add(Loss::NotFinite, 1);
            out.push_str(&quoted(s));
        }
        Value::Text(s) => out.push_str(&quoted(s)),
        Value::Date(s) => {
            lost.add(Loss::Dates, 1);
            out.push_str(&quoted(s));
        }
        Value::Seq(s) if s.is_empty() => out.push_str("[]"),
        Value::Map(m) if m.is_empty() => out.push_str("{}"),
        Value::Seq(s) => {
            out.push('[');
            for (i, v) in s.iter().enumerate() {
                out.push_str(if i > 0 { ",\n" } else { "\n" });
                indent(depth + 1, out);
                json(v, depth + 1, lost, out);
            }
            out.push('\n');
            indent(depth, out);
            out.push(']');
        }
        Value::Map(m) => {
            out.push('{');
            for (i, (k, v)) in m.iter().enumerate() {
                out.push_str(if i > 0 { ",\n" } else { "\n" });
                indent(depth + 1, out);
                let _ = write!(out, "{}: ", quoted(k));
                json(v, depth + 1, lost, out);
            }
            out.push('\n');
            indent(depth, out);
            out.push('}');
        }
    }
}

/// A text as YAML has it on one line: without quotes when every reader takes it for a text.
pub(crate) fn yaml_text(s: &str) -> String {
    let word = ["true", "false", "null", "yes", "no", "on", "off", "y", "n", "~", "=", "<<", ".inf", "-.inf", "+.inf", ".nan"].iter().any(|w| s.eq_ignore_ascii_case(w));
    let first = s.chars().next();
    let plain = first.is_some_and(|c| c.is_alphabetic() || matches!(c, '_' | '/' | '.' | '(' | '$'))
        && !word
        && !s.ends_with([' ', ':'])
        && !s.contains(": ")
        && !s.contains(" #")
        && !s.contains(|c: char| c.is_control() || matches!(c, '[' | ']' | '{' | '}' | ',' | '"' | '\u{85}' | '\u{2028}' | '\u{2029}' | '\u{feff}'))
        && !s.starts_with(|c: char| c == '.' && s.len() > 1 && s.as_bytes()[1].is_ascii_digit());
    // `3.10` and `2025-12-23` would be a number and a date.
    let digits = first.is_some_and(|c| c.is_ascii_digit()) && s.contains(|c: char| c.is_alphabetic()) && s.chars().all(|c| c.is_alphanumeric() || c == ' ' || c == '-') && {
        let t = s.to_ascii_lowercase();
        !t.starts_with("0x") && !t.starts_with("0o") && t.parse::<f64>().is_err() && !s.contains('T') && !s.ends_with(' ')
    };
    if plain || digits {
        s.to_string()
    } else {
        quoted(s)
    }
}

/// `|` with the lines of a text below it, when they come back as they were.
fn yaml_block(s: &str, depth: usize) -> Option<String> {
    let body = s.strip_suffix('\n').unwrap_or(s);
    let fits = body.contains('\n') && !body.ends_with('\n') && !body.starts_with([' ', '\n', '\t']) && !s.contains(|c: char| c.is_control() && c != '\n' && c != '\t' || matches!(c, '\u{85}' | '\u{2028}' | '\u{2029}'));
    if !fits || body.lines().any(|l| l.ends_with([' ', '\t'])) {
        return None;
    }
    let mut out = String::from(if s.ends_with('\n') { "|" } else { "|-" });
    for l in body.split('\n') {
        out.push('\n');
        if !l.is_empty() {
            indent(depth, &mut out);
            out.push_str(l);
        }
    }
    Some(out)
}

/// `inline`: the text goes on behind `- `; else a new line has begun.
fn yaml(v: &Value, depth: usize, inline: bool, out: &mut String) {
    let scalar = |v: &Value, depth: usize| match v {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.clone(),
        Value::NotFinite(s) => s.replacen("inf", ".inf", 1).replacen("nan", ".nan", 1),
        Value::Text(s) => yaml_block(s, depth).unwrap_or_else(|| yaml_text(s)),
        Value::Date(s) => s.clone(),
        Value::Seq(_) => "[]".into(),
        Value::Map(_) => "{}".into(),
    };
    let nested = |v: &Value| matches!(v, Value::Seq(s) if !s.is_empty()) || matches!(v, Value::Map(m) if !m.is_empty());
    match v {
        Value::Seq(s) if !s.is_empty() => {
            for (i, v) in s.iter().enumerate() {
                if i > 0 || !inline {
                    indent(depth, out);
                }
                out.push_str("- ");
                if nested(v) {
                    yaml(v, depth + 1, true, out);
                } else {
                    out.push_str(&scalar(v, depth + 1));
                    out.push('\n');
                }
            }
        }
        Value::Map(m) if !m.is_empty() => {
            for (i, (k, v)) in m.iter().enumerate() {
                if i > 0 || !inline {
                    indent(depth, out);
                }
                out.push_str(&yaml_text(k));
                out.push(':');
                if nested(v) {
                    out.push('\n');
                    yaml(v, depth + 1, false, out);
                } else {
                    out.push(' ');
                    out.push_str(&scalar(v, depth + 1));
                    out.push('\n');
                }
            }
        }
        v => {
            out.push_str(&scalar(v, depth + 1));
            out.push('\n');
        }
    }
}

pub(crate) fn toml_text(s: &str) -> String {
    // The escapes of JSON are escapes of TOML too; this character is not one of JSON.
    quoted(s).replace('\u{7f}', "\\u007F")
}

fn toml_key(k: &str) -> String {
    let bare = !k.is_empty() && k.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'));
    if bare {
        k.to_string()
    } else {
        toml_text(k)
    }
}

fn toml_inline(v: &Value, lost: &mut Losses) -> String {
    match v {
        // Counted by the caller, which leaves it out.
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) if !n.contains(['.', 'e', 'E']) && n.parse::<i64>().is_err() => {
            lost.add(Loss::Numbers, 1);
            toml_text(n)
        }
        Value::Number(n) => n.clone(),
        Value::NotFinite(s) => s.to_string(),
        Value::Text(s) => toml_text(s),
        Value::Date(s) => s.clone(),
        Value::Seq(s) => {
            let there: Vec<&Value> = s.iter().filter(|v| **v != Value::Null).collect();
            lost.add(Loss::Nulls, s.len() - there.len());
            let items: Vec<String> = there.into_iter().map(|v| toml_inline(v, lost)).collect();
            if items.iter().map(|i| i.len() + 2).sum::<usize>() > 100 {
                return format!("[\n{}]", items.iter().map(|i| format!("  {i},\n")).collect::<String>());
            }
            format!("[{}]", items.join(", "))
        }
        Value::Map(m) => {
            let there: Vec<&(String, Value)> = m.iter().filter(|p| p.1 != Value::Null).collect();
            lost.add(Loss::Nulls, m.len() - there.len());
            let items: Vec<String> = there.into_iter().map(|(k, v)| format!("{} = {}", toml_key(k), toml_inline(v, lost).replace('\n', ""))).collect();
            if items.is_empty() {
                "{}".into()
            } else {
                format!("{{ {} }}", items.join(", "))
            }
        }
    }
}

fn toml(m: &[(String, Value)], path: &mut Vec<String>, lost: &mut Losses, out: &mut String) {
    let tables = |v: &Value| matches!(v, Value::Seq(s) if !s.is_empty() && s.iter().all(|v| matches!(v, Value::Map(_))));
    for (k, v) in m {
        match v {
            Value::Null => lost.add(Loss::Nulls, 1),
            Value::Map(_) => {}
            v if tables(v) => {}
            v => {
                let _ = writeln!(out, "{} = {}", toml_key(k), toml_inline(v, lost));
            }
        }
    }
    let head = |path: &[String], brackets: [&str; 2], out: &mut String| {
        if !out.is_empty() {
            out.push('\n');
        }
        let _ = writeln!(out, "{}{}{}", brackets[0], path.join("."), brackets[1]);
    };
    for (k, v) in m {
        path.push(toml_key(k));
        match v {
            Value::Map(inner) => {
                // A table with tables only needs no line of its own.
                if inner.is_empty() || inner.iter().any(|(_, v)| !matches!(v, Value::Map(_)) && !tables(v)) {
                    head(path, ["[", "]"], out);
                }
                toml(inner, path, lost, out);
            }
            Value::Seq(s) if tables(v) => {
                for item in s {
                    head(path, ["[[", "]]"], out);
                    if let Value::Map(inner) = item {
                        toml(inner, path, lost, out);
                    }
                }
            }
            _ => {}
        }
        path.pop();
    }
}
