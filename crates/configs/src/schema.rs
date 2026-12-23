//! A JSON Schema (drafts 4 to 2020-12, the parts files use in practice): what is wrong in a
//! file, what may be typed at a place, and what a key means. A schema may come from the
//! network: its depth, its loops and the work it asks for are limited. A part that is not
//! understood allows everything.

use crate::caret::{Caret, Place};
use crate::tree::{Node, Step, Value};
use serde_json::Value as Json;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;

/// References and combinations followed inside one another.
const MAX_DEPTH: usize = 32;
/// Steps of one check: a schema whose combinations multiply stops here, with no problems.
const FUEL: u32 = 400_000;
const MAX_PROBLEMS: usize = 200;

pub struct Schema {
    root: Json,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub range: Range<usize>,
    pub what: What,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    UnknownKey(String),
    /// The key is there already.
    RepeatedKey(String),
    MissingKey(String),
    /// The types it may have, `string or array`.
    Type(String),
    /// The values it may have.
    Values(Vec<String>),
    Pattern(String),
    Least(f64),
    Most(f64),
    /// Outdated, with what the schema says about it.
    Deprecated(String, String),
}

/// Something that can be typed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub text: String,
    /// The types of a key's value.
    pub types: Vec<&'static str>,
    pub doc: String,
    pub required: bool,
    /// The value is no string: it stands without quotes.
    pub bare: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    pub name: String,
    pub types: Vec<&'static str>,
    pub doc: String,
    pub values: Vec<String>,
    pub default: Option<String>,
    pub deprecated: bool,
}

const TYPES: [&str; 7] = ["string", "number", "integer", "boolean", "array", "object", "null"];

fn types_of(s: &Json) -> Vec<&'static str> {
    let named = |n: &str| TYPES.iter().find(|t| **t == n).copied();
    match s.get("type") {
        Some(Json::String(t)) => named(t).into_iter().collect(),
        Some(Json::Array(a)) => a.iter().filter_map(|t| named(t.as_str()?)).collect(),
        _ => Vec::new(),
    }
}

/// A value as it is written: strings without quotes.
fn shown(v: &Json) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_string)
}

fn doc_of(s: &Json) -> &str {
    ["markdownDescription", "description", "title"].iter().find_map(|k| s.get(k)?.as_str()).unwrap_or_default()
}

fn is_deprecated(s: &Json) -> bool {
    s.get("deprecated") == Some(&Json::Bool(true)) || s.get("deprecationMessage").is_some()
}

fn same(v: &Value, j: &Json) -> bool {
    match (v, j) {
        (Value::Null, Json::Null) => true,
        (Value::Bool(a), Json::Bool(b)) => a == b,
        (Value::Number(a), Json::Number(b)) => b.as_f64() == Some(*a),
        (Value::Text(a), Json::String(b)) => a == b,
        (Value::Seq(a), Json::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(&a.value, b)),
        (Value::Unknown, _) => true,
        _ => false,
    }
}

/// `${NAME}`, `${{ expression }}`: known only when the file is used.
fn is_template(v: &Value) -> bool {
    matches!(v, Value::Text(t) if t.contains("${"))
}

impl Schema {
    pub fn new(root: Json) -> Option<Schema> {
        root.is_object().then_some(Schema { root })
    }

    pub fn title(&self) -> Option<&str> {
        self.root.get("title")?.as_str()
    }

    /// What `$ref` names: only inside this schema.
    fn target(&self, to: &str) -> Option<&Json> {
        let inside = to.strip_prefix('#')?;
        if let Some(anchor) = Some(inside).filter(|i| !i.is_empty() && !i.starts_with('/')) {
            let defs = ["$defs", "definitions"].iter().filter_map(|d| self.root.get(d)?.as_object()).flat_map(|d| d.values());
            return defs.into_iter().find(|d| ["$anchor", "$id", "id"].iter().any(|k| d.get(k).and_then(Json::as_str).is_some_and(|a| a.trim_start_matches('#') == anchor)));
        }
        let pointer = inside.replace("%24", "$").replace("%25", "%");
        self.root.pointer(&pointer)
    }

    /// The schemas that apply together or as alternatives to what `s` describes, itself first.
    fn all<'a>(&'a self, s: &'a Json, depth: usize, out: &mut Vec<&'a Json>) {
        if depth > MAX_DEPTH || out.len() > 400 || out.iter().any(|o| std::ptr::eq(*o, s)) {
            return;
        }
        out.push(s);
        if let Some(t) = s.get("$ref").and_then(Json::as_str).and_then(|r| self.target(r)) {
            self.all(t, depth + 1, out);
        }
        for k in ["allOf", "anyOf", "oneOf"] {
            for part in s.get(k).and_then(Json::as_array).into_iter().flatten() {
                self.all(part, depth + 1, out);
            }
        }
        for k in ["then", "else"] {
            if let Some(part) = s.get(k) {
                self.all(part, depth + 1, out);
            }
        }
    }

    /// The schemas of what is at `path`.
    fn at<'a>(&'a self, path: &[Step]) -> Vec<&'a Json> {
        let mut now = Vec::new();
        self.all(&self.root, 0, &mut now);
        for step in path {
            let mut next = Vec::new();
            for s in now {
                match step {
                    Step::Key(k) => {
                        for part in key_schemas(s, k, &mut |p, k| regex::Regex::new(p).ok().map(|r| r.is_match(k))).0 {
                            self.all(part, 0, &mut next);
                        }
                    }
                    Step::Index(i) => {
                        if let Some(part) = item_schema(s, *i) {
                            self.all(part, 0, &mut next);
                        }
                    }
                }
            }
            now = next;
        }
        now
    }

    // --- Problems -------------------------------------------------------------------------

    pub fn check(&self, file: &Node) -> Vec<Problem> {
        let run = Run { schema: self, fuel: Cell::new(FUEL), patterns: RefCell::default() };
        let mut out = Vec::new();
        run.check(&self.root, file, 0, &mut out);
        if run.fuel.get() == 0 {
            out.clear();
        }
        repeated(file, &mut out);
        out.sort_by_key(|p| (p.range.start, p.range.end));
        out.dedup();
        out.truncate(MAX_PROBLEMS);
        out
    }

    // --- Completion and descriptions ------------------------------------------------------

    pub fn complete(&self, at: &Caret) -> Vec<Item> {
        let here = self.at(&at.path);
        let mut out: Vec<Item> = Vec::new();
        let mut add = |i: Item| match out.iter_mut().find(|o| o.text == i.text) {
            Some(o) => {
                o.required |= i.required;
                if o.doc.is_empty() {
                    o.doc = i.doc;
                }
            }
            None => out.push(i),
        };
        if let Place::Key { present, .. } = &at.place {
            for s in &here {
                let required = |k: &str| s.get("required").and_then(Json::as_array).is_some_and(|r| r.iter().any(|n| n == k));
                for (k, v) in s.get("properties").and_then(Json::as_object).into_iter().flatten() {
                    let about = self.about_all(k, v);
                    if !present.contains(k) && !about.deprecated {
                        add(Item { text: k.clone(), types: about.types, doc: about.doc, required: required(k), bare: false });
                    }
                }
            }
            // A list's item may be a value as well as a map.
            if !matches!(at.path.last(), Some(Step::Index(_))) {
                return out;
            }
        }
        for s in &here {
            for v in values(s) {
                add(Item { text: shown(v), doc: String::new(), bare: !v.is_string(), ..Default::default() });
            }
            if types_of(s).contains(&"boolean") {
                add(Item { text: "true".into(), bare: true, ..Default::default() });
                add(Item { text: "false".into(), bare: true, ..Default::default() });
            }
            if let Some(d) = s.get("default").filter(|d| !d.is_object() && !d.is_array()) {
                add(Item { text: shown(d), bare: !d.is_string(), ..Default::default() });
            }
            for e in s.get("examples").and_then(Json::as_array).into_iter().flatten().filter(|e| e.is_string()) {
                add(Item { text: shown(e), ..Default::default() });
            }
        }
        out
    }

    fn about_all(&self, name: &str, s: &Json) -> About {
        let mut parts = Vec::new();
        self.all(s, 0, &mut parts);
        about(name, &parts)
    }

    /// What the value at `path` is about.
    pub fn about(&self, path: &[Step]) -> Option<About> {
        let name = path.iter().rev().find_map(|s| if let Step::Key(k) = s { Some(k.as_str()) } else { None })?;
        let a = about(name, &self.at(path));
        (!a.doc.is_empty() || !a.types.is_empty() || !a.values.is_empty()).then_some(a)
    }
}

fn about(name: &str, parts: &[&Json]) -> About {
    let mut out = About { name: name.to_string(), ..Default::default() };
    for s in parts {
        if out.doc.is_empty() {
            out.doc = doc_of(s).to_string();
        }
        for t in types_of(s) {
            if !out.types.contains(&t) {
                out.types.push(t);
            }
        }
        for v in values(s).into_iter().map(shown) {
            if !out.values.contains(&v) {
                out.values.push(v);
            }
        }
        out.default = out.default.take().or_else(|| s.get("default").map(shown));
    }
    out.deprecated = parts.first().is_some_and(|s| is_deprecated(s));
    out
}

fn values(s: &Json) -> Vec<&Json> {
    s.get("enum").and_then(Json::as_array).into_iter().flatten().chain(s.get("const")).collect()
}

fn item_schema(s: &Json, i: usize) -> Option<&Json> {
    let tuple = s.get("prefixItems").or_else(|| s.get("items").filter(|i| i.is_array())).and_then(Json::as_array);
    match tuple {
        Some(t) => t.get(i).or_else(|| s.get("additionalItems").or_else(|| s.get("items").filter(|i| i.is_object()))),
        None => s.get("items"),
    }
}

/// The schemas for the value of `key` in a map that `s` alone describes, and whether `s`
/// forbids the key. `matches` is `None` for a pattern of another dialect: such a key may be
/// allowed, and nothing is known about its value.
fn key_schemas<'a>(s: &'a Json, key: &str, matches: &mut dyn FnMut(&str, &str) -> Option<bool>) -> (Vec<&'a Json>, bool) {
    let mut out: Vec<&Json> = s.get("properties").and_then(|p| p.get(key)).into_iter().collect();
    let mut unsure = false;
    for (p, v) in s.get("patternProperties").and_then(Json::as_object).into_iter().flatten() {
        match matches(p, key) {
            Some(true) => out.push(v),
            Some(false) => {}
            None => unsure = true,
        }
    }
    if out.is_empty() && !unsure {
        match s.get("additionalProperties") {
            Some(Json::Bool(false)) => return (out, true),
            Some(v) if v.is_object() => out.push(v),
            _ => {}
        }
    }
    (out, false)
}

struct Run<'a> {
    schema: &'a Schema,
    fuel: Cell<u32>,
    patterns: RefCell<HashMap<String, Option<regex::Regex>>>,
}

fn problem(range: &Range<usize>, what: What) -> Problem {
    Problem { range: range.clone(), what }
}

impl Run<'_> {
    /// Whether `text` matches; `None` for a pattern of another dialect.
    fn matches(&self, pattern: &str, text: &str) -> Option<bool> {
        let mut known = self.patterns.borrow_mut();
        let r = known.entry(pattern.to_string()).or_insert_with(|| regex::RegexBuilder::new(pattern).size_limit(1 << 20).build().ok());
        r.as_ref().map(|r| r.is_match(text))
    }

    fn check(&self, s: &Json, n: &Node, depth: usize, out: &mut Vec<Problem>) {
        let left = self.fuel.get();
        if left == 0 || depth > MAX_DEPTH || matches!(n.value, Value::Unknown) {
            return;
        }
        self.fuel.set(left - 1);
        if let Some(t) = s.get("$ref").and_then(Json::as_str).and_then(|r| self.schema.target(r)) {
            self.check(t, n, depth + 1, out);
        }
        let types = types_of(s);
        if !types.is_empty() && !types.iter().any(|t| has_type(&n.value, t)) {
            out.push(problem(&n.range, What::Type(types.join(" or "))));
            return;
        }
        if !is_template(&n.value) {
            let values = values(s);
            if !values.is_empty() && !values.iter().any(|v| same(&n.value, v)) {
                out.push(problem(&n.range, What::Values(values.into_iter().map(shown).collect())));
            }
            self.check_scalar(s, n, out);
        }
        for part in s.get("allOf").and_then(Json::as_array).into_iter().flatten() {
            self.check(part, n, depth + 1, out);
        }
        for k in ["anyOf", "oneOf"] {
            if let Some(parts) = s.get(k).and_then(Json::as_array) {
                self.check_one(parts, n, depth, out);
            }
        }
        match &n.value {
            Value::Map(pairs) => {
                // A merged map may bring any key.
                let merged = pairs.iter().any(|p| p.key == "<<");
                for r in s.get("required").and_then(Json::as_array).into_iter().flatten().filter_map(Json::as_str) {
                    if !merged && !pairs.iter().any(|p| p.key == r) {
                        out.push(problem(&n.range, What::MissingKey(r.into())));
                    }
                }
                for p in pairs.iter().filter(|p| p.key != "<<") {
                    let (parts, forbidden) = key_schemas(s, &p.key, &mut |pattern, key| self.matches(pattern, key));
                    if forbidden {
                        out.push(problem(&p.key_range, What::UnknownKey(p.key.clone())));
                    }
                    for part in parts {
                        if is_deprecated(part) {
                            let why = part.get("deprecationMessage").and_then(Json::as_str).unwrap_or(doc_of(part));
                            out.push(problem(&p.key_range, What::Deprecated(p.key.clone(), why.into())));
                        }
                        self.check(part, &p.value, depth + 1, out);
                    }
                }
            }
            Value::Seq(items) => {
                for (i, item) in items.iter().enumerate() {
                    if let Some(part) = item_schema(s, i) {
                        self.check(part, item, depth + 1, out);
                    }
                }
            }
            _ => {}
        }
    }

    fn check_scalar(&self, s: &Json, n: &Node, out: &mut Vec<Problem>) {
        match &n.value {
            Value::Text(t) => {
                if let Some(p) = s.get("pattern").and_then(Json::as_str) {
                    if self.matches(p, t) == Some(false) {
                        out.push(problem(&n.range, What::Pattern(p.into())));
                    }
                }
            }
            Value::Number(x) => {
                if let Some(m) = s.get("minimum").and_then(Json::as_f64).filter(|m| x < m) {
                    out.push(problem(&n.range, What::Least(m)));
                }
                if let Some(m) = s.get("maximum").and_then(Json::as_f64).filter(|m| x > m) {
                    out.push(problem(&n.range, What::Most(m)));
                }
            }
            _ => {}
        }
    }

    /// One of `parts` has to fit. When none does, the problems of the one that fits best are
    /// told: the right type and the fewest of them.
    fn check_one(&self, parts: &[Json], n: &Node, depth: usize, out: &mut Vec<Problem>) {
        let mut best: Option<(bool, Vec<Problem>)> = None;
        let (mut types, mut values) = (Vec::new(), Vec::new());
        let mut simple = true;
        for part in parts {
            let mut found = Vec::new();
            self.check(part, n, depth + 1, &mut found);
            if !found.iter().any(|p| !matches!(p.what, What::Deprecated(..))) {
                return out.extend(found);
            }
            let mut wrong_kind = false;
            for p in found.iter().filter(|p| p.range == n.range) {
                match &p.what {
                    What::Type(t) => {
                        wrong_kind = true;
                        types.extend(t.split(" or ").map(str::to_string));
                    }
                    What::Values(v) => values.extend(v.clone()),
                    _ => simple = false,
                }
            }
            simple &= found.iter().all(|p| p.range == n.range);
            let better = best.as_ref().is_none_or(|(w, b)| (wrong_kind, found.len()) < (*w, b.len()));
            if better {
                best = Some((wrong_kind, found));
            }
        }
        let Some((wrong_kind, found)) = best else { return };
        let unique = |v: Vec<String>| v.into_iter().fold(Vec::new(), |mut all: Vec<String>, x| {
            if !all.contains(&x) {
                all.push(x);
            }
            all
        });
        // Every part says the same kind of thing: say it once, with all they allow.
        if wrong_kind {
            out.push(problem(&n.range, What::Type(unique(types).join(" or "))));
        } else if simple && !values.is_empty() {
            out.push(problem(&n.range, What::Values(unique(values))));
        } else {
            out.extend(found);
        }
    }
}

fn has_type(v: &Value, t: &str) -> bool {
    if is_template(v) {
        return true;
    }
    match v {
        Value::Null => t == "null",
        Value::Bool(_) => t == "boolean",
        Value::Number(n) => t == "number" || t == "integer" && n.fract() == 0.,
        Value::Text(_) => t == "string",
        Value::Seq(_) => t == "array",
        Value::Map(_) => t == "object",
        Value::Unknown => true,
    }
}

fn repeated(n: &Node, out: &mut Vec<Problem>) {
    match &n.value {
        Value::Map(pairs) => {
            for p in pairs {
                if p.repeated && p.key != "<<" {
                    out.push(problem(&p.key_range, What::RepeatedKey(p.key.clone())));
                }
                repeated(&p.value, out);
            }
        }
        Value::Seq(items) => items.iter().for_each(|i| repeated(i, out)),
        _ => {}
    }
}

/// Keys that stand twice in a map, in a file without a schema.
pub fn repeated_keys(file: &Node) -> Vec<Problem> {
    let mut out = Vec::new();
    repeated(file, &mut out);
    out.truncate(MAX_PROBLEMS);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::{parse, Format};
    use serde_json::json;

    fn schema() -> Schema {
        Schema::new(json!({
            "title": "Thing",
            "type": "object",
            "required": ["name"],
            "additionalProperties": false,
            "properties": {
                "name": {"type": "string", "description": "What it is called", "pattern": "^[a-z]+$"},
                "size": {"type": "integer", "minimum": 1, "maximum": 9},
                "mode": {"enum": ["fast", "slow"], "default": "slow"},
                "on": {"anyOf": [{"type": "boolean"}, {"$ref": "#/definitions/events"}]},
                "old": {"type": "string", "deprecated": true, "description": "Use name"},
                "tree": {"$ref": "#"},
                "either": {"oneOf": [{"type": "object", "required": ["a"], "properties": {"a": {"const": 1}}}, {"type": "object", "properties": {"b": {"type": "null"}}, "additionalProperties": false}]}
            },
            "patternProperties": {"^x-": {}},
            "definitions": {"events": {"type": "array", "items": {"enum": ["push", "pull"]}}}
        }))
        .unwrap()
    }

    fn problems(yaml: &str) -> Vec<(String, What)> {
        let n = parse(Format::Yaml, yaml).unwrap();
        schema().check(&n).into_iter().map(|p| (yaml[p.range].lines().next().unwrap_or_default().to_string(), p.what)).collect()
    }

    #[test]
    fn what_is_wrong() {
        assert_eq!(problems("name: abc\nx-any: [1]\nsize: 3\nmode: fast\non: [push]\ntree: {name: q}\neither: {a: 1}\n"), vec![]);
        assert_eq!(problems("size: 1\n"), [("size: 1".into(), What::MissingKey("name".into()))]);
        assert_eq!(
            problems("name: A1\nsize: 20\nmode: warp\nold: x\n"),
            [
                ("A1".into(), What::Pattern("^[a-z]+$".into())),
                ("20".into(), What::Most(9.)),
                ("warp".into(), What::Values(vec!["fast".into(), "slow".into()])),
                ("old".into(), What::Deprecated("old".into(), "Use name".into())),
            ]
        );
        assert_eq!(problems("name: 5\n"), [("5".into(), What::Type("string".into()))]);
        assert_eq!(problems("name: a\non: 5\n"), [("5".into(), What::Type("boolean or array".into()))]);
        assert_eq!(problems("name: a\non: [push, pop]\n"), [("pop".into(), What::Values(vec!["push".into(), "pull".into()]))]);
        assert_eq!(problems("name: a\ntree:\n  name: b\n  nam: c\n"), [("nam".into(), What::UnknownKey("nam".into()))]);
        assert_eq!(problems("name: a\nname: b\n"), [("name".into(), What::RepeatedKey("name".into()))]);
        assert_eq!(problems("name: a\nsize: ${SIZE}\nmode: ${{ x }}\n"), vec![]);
        assert_eq!(problems("a: &a {name: q}\n"), [("a".into(), What::UnknownKey("a".into())), ("a: &a {name: q}".into(), What::MissingKey("name".into()))]);
    }

    #[test]
    fn a_pattern_of_another_dialect_forbids_nothing() {
        let s = Schema::new(json!({"patternProperties": {"(?!a)b": {"type": "null"}}, "additionalProperties": false})).unwrap();
        assert!(s.check(&parse(Format::Yaml, "b: 1\nc: 2\n").unwrap()).is_empty());
    }

    #[test]
    fn completion() {
        let s = schema();
        let names = |marked: &str| {
            let b = marked.find('¦').unwrap();
            let c = crate::caret::caret(Format::Yaml, &marked.replace('¦', ""), b).unwrap();
            s.complete(&c).into_iter().map(|i| i.text).collect::<Vec<_>>()
        };
        assert_eq!(names("name: x\n¦"), ["size", "mode", "on", "tree", "either"]);
        assert_eq!(names("mode: ¦"), ["fast", "slow"]);
        assert_eq!(names("on: ¦"), ["true", "false"]);
        assert_eq!(names("on:\n  - ¦"), ["push", "pull"]);
        assert_eq!(names("tree:\n  tree:\n    na¦"), ["name", "size", "mode", "on", "tree", "either"]);
        assert_eq!(names("either:\n  ¦"), ["a", "b"]);
    }

    #[test]
    fn descriptions() {
        let s = schema();
        let about = |p: &[&str]| s.about(&p.iter().map(|k| Step::Key(k.to_string())).collect::<Vec<_>>());
        assert_eq!(about(&["tree", "name"]).unwrap().doc, "What it is called");
        assert_eq!(about(&["mode"]).unwrap().default.as_deref(), Some("slow"));
        assert_eq!(about(&["nothing"]), None);
    }

    #[test]
    fn hostile_schemas_end() {
        let loops = Schema::new(json!({"$ref": "#", "allOf": [{"$ref": "#"}, {"$ref": "#"}], "anyOf": [{"$ref": "#"}, {"$ref": "#"}]})).unwrap();
        let n = parse(Format::Json, "{\"a\": [1, 2]}").unwrap();
        assert!(loops.check(&n).is_empty());
        assert!(loops.complete(&Caret { path: vec![Step::Key("a".into())], place: Place::Value, start: 0, quoted: false }).is_empty());
        assert!(Schema::new(json!([1])).is_none());
        let odd = Schema::new(json!({"type": 5, "properties": [], "required": "x", "enum": {}, "items": 3, "$ref": "http://x/y"})).unwrap();
        assert!(odd.check(&n).is_empty());
    }
}
