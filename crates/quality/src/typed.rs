//! How much of a project has type annotations: by folder and file, the functions whose
//! annotations would help most, how it changes over time, and annotations that can be told
//! from the code.

use crate::facts::{Facts, Kind, MODULE};
use crate::project::{is_test_path, Project};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::Path;
use tree_sitter::Node;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Func {
    /// `Class.method`.
    pub name: String,
    pub line: usize,
    pub col: usize,
    pub typed: bool,
    /// Places in the project that read its name.
    pub uses: usize,
}

/// A folder or a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// "" for the project.
    pub rel: String,
    pub depth: usize,
    pub typed: usize,
    pub total: usize,
    /// Untyped functions weighed by their uses: the places that give the most first.
    pub weight: usize,
    pub is_file: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Folders before what is in them, the ones that give the most first.
    pub entries: Vec<Entry>,
    /// The functions of a file, untyped and most used first.
    pub functions: HashMap<String, Vec<Func>>,
}

impl Report {
    pub fn total(&self) -> (usize, usize) {
        self.entries.first().map_or((0, 0), |e| (e.typed, e.total))
    }
}

/// `self`, and everything else has an annotation; `__init__` returns nothing anyway.
fn is_typed(facts: &Facts, i: usize) -> bool {
    let d = &facts.defs[i];
    let bare = d.decorators.iter().any(|x| x.name == "staticmethod");
    let own = usize::from(d.kind == Kind::Method && !bare);
    d.params.iter().skip(own).all(|p| p.typed) && (d.returns || d.name == "__init__")
}

/// Tests are left out: nobody reads their annotations.
pub fn measure(p: &Project) -> Report {
    let mut uses: HashMap<&str, usize> = HashMap::new();
    for f in &p.files {
        for u in &f.facts.uses {
            *uses.entry(f.facts.name(u.name)).or_default() += 1;
        }
    }
    let mut report = Report::default();
    let mut sums: BTreeMap<String, Entry> = BTreeMap::new();
    for f in p.files.iter().filter(|f| !is_test_path(&f.rel)) {
        let facts = &f.facts;
        let mut list: Vec<Func> = Vec::new();
        for (i, d) in facts.defs.iter().enumerate() {
            let outer = d.kind == Kind::Function && d.parent == MODULE || d.kind == Kind::Method;
            if !outer || d.decorators.iter().any(|x| x.name.ends_with("overload")) {
                continue;
            }
            list.push(Func { name: facts.qualified(i), line: d.line, col: d.col, typed: is_typed(facts, i), uses: uses.get(d.name.as_str()).copied().unwrap_or(0) });
        }
        if list.is_empty() {
            continue;
        }
        let typed = list.iter().filter(|x| x.typed).count();
        let weight: usize = list.iter().filter(|x| !x.typed).map(|x| 1 + x.uses).sum();
        let mut at = Some(f.rel.as_str());
        while let Some(rel) = at {
            let is_file = rel == f.rel;
            let depth = if rel.is_empty() { 0 } else { 1 + rel.matches('/').count() };
            let e = sums.entry(rel.to_string()).or_insert(Entry { rel: rel.to_string(), depth, typed: 0, total: 0, weight: 0, is_file });
            e.typed += typed;
            e.total += list.len();
            e.weight += weight;
            at = (!rel.is_empty()).then(|| crate::project::folder(rel));
        }
        list.sort_by_key(|f| (f.typed, std::cmp::Reverse(f.uses), f.line));
        report.functions.insert(f.rel.clone(), list);
    }
    let mut children: HashMap<&str, Vec<&Entry>> = HashMap::new();
    for e in sums.values().filter(|e| !e.rel.is_empty()) {
        children.entry(crate::project::folder(&e.rel)).or_default().push(e);
    }
    let mut stack: Vec<&Entry> = sums.get("").into_iter().collect();
    while let Some(e) = stack.pop() {
        report.entries.push(e.clone());
        let mut inside = children.remove(e.rel.as_str()).unwrap_or_default();
        // The last one pushed comes out first.
        inside.sort_by(|a, b| (a.weight, &b.rel).cmp(&(b.weight, &a.rel)));
        stack.extend(inside);
    }
    report
}

/// One measurement a day.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Days since 1970.
    pub day: u64,
    pub typed: usize,
    pub total: usize,
}

/// A bit over a year.
const MAX_SNAPSHOTS: usize = 400;

pub fn today() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86_400)
}

/// Adds today's measurement and returns all of them, the oldest first.
pub fn record(root: &Path, now: Snapshot) -> std::io::Result<Vec<Snapshot>> {
    let file = project::state_file(root, "typed-history.json");
    let old: Vec<Snapshot> = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let all = with(old.clone(), now);
    if all != old {
        crate::save_state(root, &file, &all)?;
    }
    Ok(all)
}

fn with(mut all: Vec<Snapshot>, now: Snapshot) -> Vec<Snapshot> {
    all.retain(|s| s.day != now.day);
    all.push(now);
    all.drain(..all.len().saturating_sub(MAX_SNAPSHOTS));
    all
}

/// The type of a literal, when it says it all.
pub(crate) fn literal(n: Node, text: &str) -> Option<&'static str> {
    Some(match n.kind() {
        "integer" => "int",
        "float" => "float",
        "true" | "false" => "bool",
        "none" => "None",
        "concatenated_string" => literal(n.named_child(0)?, text)?,
        "string" => {
            let s = text.get(n.byte_range())?;
            let prefix = s.split(['"', '\'']).next().unwrap_or("");
            if prefix.contains(['b', 'B']) { "bytes" } else { "str" }
        }
        "unary_operator" => literal(n.child_by_field_name("argument")?, text).filter(|t| matches!(*t, "int" | "float"))?,
        "parenthesized_expression" => literal(n.named_child(0)?, text)?,
        _ => return None,
    })
}

/// One type for everything seen: `int | None`; None when that says nothing.
fn joined(mut seen: Vec<&'static str>, unions: bool) -> Option<String> {
    seen.sort();
    seen.dedup();
    if seen.contains(&"float") {
        // An int is fine where a float is expected.
        seen.retain(|t| *t != "int");
    }
    let none = seen.contains(&"None");
    seen.retain(|t| *t != "None");
    match seen[..] {
        [t] if !none => Some(t.to_string()),
        [t] if unions => Some(format!("{t} | None")),
        _ => None,
    }
}

/// Annotations for the function whose name is on `line`: parameters from their defaults and
/// from literals in the calls of `callers` (texts of files), as insertions into `text`.
/// `unions`: `X | None` can be written (Python 3.10).
pub fn infer_params(text: &str, line: usize, callers: &[String], unions: bool) -> Vec<(Range<usize>, String)> {
    let Some(tree) = syntax::parse_full(syntax::Lang::Python, text, None) else { return Vec::new() };
    let facts = Facts::of(&tree, text);
    let Some(d) = facts.defs.iter().find(|d| d.line == line && matches!(d.kind, Kind::Function | Kind::Method)) else { return Vec::new() };
    let own = usize::from(d.kind == Kind::Method && !d.decorators.iter().any(|x| x.name == "staticmethod"));
    let params: Vec<_> = d.params.iter().skip(own).collect();
    let mut seen: Vec<Vec<&'static str>> = vec![Vec::new(); params.len()];
    // A value that is not a literal: its type is not known, so the others do not decide.
    let mut unknown = vec![false; params.len()];
    for (i, p) in params.iter().enumerate() {
        if let Some(r) = &p.default {
            match tree.root_node().descendant_for_byte_range(r.start, r.end).and_then(|n| literal(n, text)) {
                Some(t) => seen[i].push(t),
                None => unknown[i] = true,
            }
        }
    }
    let called = if d.name == "__init__" && d.parent != MODULE { &facts.defs[d.parent as usize].name } else { &d.name };
    for t in callers.iter().filter(|t| t.contains(called.as_str())) {
        let Some(tree) = syntax::parse_full(syntax::Lang::Python, t, None) else { continue };
        calls(&tree, t, called, |pos, name, value| {
            let i = match name {
                Some(n) => params.iter().position(|p| p.name == n && !p.star),
                None => (pos < params.len() && !params[..=pos].iter().any(|p| p.star)).then_some(pos),
            };
            if let Some(i) = i {
                match literal(value, t) {
                    Some(x) => seen[i].push(x),
                    None => unknown[i] = true,
                }
            }
        });
    }
    let mut out = Vec::new();
    for (i, p) in params.iter().enumerate().filter(|(_, p)| !p.typed && !p.star) {
        let only_default = p.default.is_some() && seen[i].len() == 1 && seen[i][0] != "None";
        if unknown[i] && !only_default {
            continue;
        }
        let Some(t) = joined(std::mem::take(&mut seen[i]), unions) else { continue };
        match &p.default {
            Some(r) => out.push((p.end..r.start, format!(": {t} = "))),
            None => out.push((p.end..p.end, format!(": {t}"))),
        }
    }
    out
}

/// Every argument of every call of `name` or `x.name`: its position, its keyword, its value.
fn calls<'t>(tree: &'t tree_sitter::Tree, text: &str, name: &str, mut found: impl FnMut(usize, Option<&str>, Node<'t>)) {
    let mut c = tree.walk();
    loop {
        let n = c.node();
        if n.kind() == "call" {
            let f = n.child_by_field_name("function").and_then(|f| text.get(f.byte_range())).unwrap_or("");
            if f == name || f.strip_suffix(name).is_some_and(|r| r.ends_with('.')) {
                if let Some(args) = n.child_by_field_name("arguments").filter(|a| a.kind() == "argument_list") {
                    let mut pos = 0;
                    for a in args.named_children(&mut args.walk()) {
                        match a.kind() {
                            "comment" => {}
                            "keyword_argument" => {
                                if let (Some(k), Some(v)) = (a.child_by_field_name("name"), a.child_by_field_name("value")) {
                                    found(0, text.get(k.byte_range()), v);
                                }
                            }
                            // What follows `*args` has no known position.
                            "list_splat" | "dictionary_splat" => pos = usize::MAX / 2,
                            _ => {
                                found(pos, None, a);
                                pos += 1;
                            }
                        }
                    }
                }
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::project;

    #[test]
    fn shares_by_folder_and_the_most_useful_first() {
        let p = project(&[
            ("a/x.py", "def f(a: int) -> int: ...\ndef g(a): ...\nclass C:\n    def __init__(self, a: int): ...\n    def m(self): ...\n    @staticmethod\n    def s(a) -> int: ...\n"),
            ("b/y.py", "def hot(a): ...\nhot(1)\ndef u():\n    hot(2)\n    def inner(z): ...\n"),
            ("tests/test_x.py", "def test_a(): ...\n"),
            ("empty.py", "X = 1\n"),
        ]);
        let r = measure(&p);
        assert_eq!(r.total(), (2, 7));
        assert_eq!(r.entries.iter().map(|e| (e.rel.as_str(), e.depth, e.typed, e.total)).collect::<Vec<_>>(), [
            ("", 0, 2, 7),
            ("b", 1, 0, 2),
            ("b/y.py", 2, 0, 2),
            ("a", 1, 2, 5),
            ("a/x.py", 2, 2, 5)
        ]);
        assert_eq!(r.functions["b/y.py"].iter().map(|f| (f.name.as_str(), f.uses)).collect::<Vec<_>>(), [("hot", 2), ("u", 0)]);
        assert_eq!(measure(&project(&[])).total(), (0, 0));
    }

    fn inferred(text: &str, line: usize, callers: &[&str]) -> String {
        let mut edits = infer_params(text, line, &callers.iter().map(|s| s.to_string()).collect::<Vec<_>>(), true);
        edits.reverse();
        let mut s = text.to_string();
        for (r, t) in edits {
            s.replace_range(r, &t);
        }
        s
    }

    #[test]
    fn annotations_from_defaults_and_calls() {
        assert_eq!(inferred("def f(a, b=1, c = 'x', d=None, *e, g=-1.5): ...\n", 0, &[]), "def f(a, b: int = 1, c: str = 'x', d=None, *e, g: float = -1.5): ...\n");
        let calls = ["f(1, 'a')\nm.f(2.5, b=None)\n", "f(3, b='z', c=x)\n"];
        assert_eq!(inferred("def f(a, b, c): ...\n", 0, &calls), "def f(a: float, b: str | None, c): ...\n");
        assert_eq!(inferred("class K:\n    def __init__(self, n, *, q): ...\n", 1, &["K(1, q=b'x')\nK(*a, 5)\n"]), "class K:\n    def __init__(self, n: int, *, q: bytes): ...\n");
        assert_eq!(inferred("def f(a: int, b): ...\n", 0, &["f(1, 2)\nf(1, 'x')\n"]), "def f(a: int, b): ...\n");
        assert_eq!(inferred("def ф(я): ...\n", 0, &["ф('ж')"]), "def ф(я: str): ...\n");
    }

    #[test]
    fn one_measurement_a_day() {
        let s = |day, typed| Snapshot { day, typed, total: 10 };
        assert_eq!(with(with(vec![s(1, 1)], s(2, 2)), s(2, 3)), [s(1, 1), s(2, 3)]);
        assert_eq!(with((0..MAX_SNAPSHOTS as u64).map(|d| s(d, 1)).collect(), s(900, 1)).len(), MAX_SNAPSHOTS);
    }
}
