//! Quick fixes for a name that is not known: the object it belongs to, a name that is nearly
//! the same, and the method a call expects.

use crate::inspections::{src, ModuleFacts};
use crate::intentions::{indent_at, line_start};
use crate::signature::{definition_at, definition_of, local_names, top_definition, top_names, Definition, Edit, ParamKind};
use std::collections::BTreeSet;
use tree_sitter::{Node, Tree};

fn enclosing<'t>(tree: &'t Tree, byte: usize, kind: &str) -> Option<Node<'t>> {
    let mut n = tree.root_node().descendant_for_byte_range(byte, byte);
    while let Some(c) = n {
        if c.kind() == kind {
            return Some(c);
        }
        n = c.parent();
    }
    None
}

/// The members of the class around `byte`: its names and what its methods set.
fn members(tree: &Tree, text: &str, byte: usize) -> Option<BTreeSet<String>> {
    let class = enclosing(tree, byte, "class_definition")?;
    let name = src(class.child_by_field_name("name")?, text);
    let facts = ModuleFacts::of(tree, text);
    let facts = facts.class(name)?;
    let set = facts.init.iter().flat_map(|i| i.sets.iter());
    Some(facts.names.iter().chain(&facts.attributes).chain(set).cloned().collect())
}

/// `self.` before the unknown name at `byte`, when the class has a member of that name.
pub fn add_self(tree: &Tree, text: &str, byte: usize) -> Option<(String, Edit)> {
    let id = tree.root_node().descendant_for_byte_range(byte, byte).filter(|n| n.kind() == "identifier")?;
    let method = definition_at(tree, text, byte).filter(|d| d.method)?;
    let me = method.params.first().map(|p| p.name.as_str()).filter(|n| matches!(*n, "self" | "cls"))?;
    let name = src(id, text);
    members(tree, text, byte)?.contains(name).then(|| (format!("{me}.{name}"), (id.start_byte()..id.start_byte(), format!("{me}."))))
}

/// How many letters have to be added, left out, changed or swapped with their neighbour.
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut rows = vec![(0..=b.len()).collect::<Vec<usize>>()];
    for i in 1..=a.len() {
        let mut row = vec![i];
        for j in 1..=b.len() {
            let change = rows[i - 1][j - 1] + usize::from(a[i - 1] != b[j - 1]);
            let mut best = change.min(rows[i - 1][j] + 1).min(row[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(rows[i - 2][j - 2] + 1);
            }
            row.push(best);
        }
        rows.push(row);
    }
    rows[a.len()][b.len()]
}

const BUILTINS: &str = "True False None print len range str int float bool list dict set tuple object type super isinstance enumerate zip sorted reversed open input min max sum any all abs map filter \
    getattr setattr hasattr repr round format property staticmethod classmethod Exception ValueError TypeError KeyError IndexError AttributeError RuntimeError NotImplementedError ImportError OSError";

/// Known names close enough to the unknown one at `byte` to be meant by it, the closest first.
pub fn similar_names(tree: &Tree, text: &str, byte: usize) -> Vec<String> {
    let Some(id) = tree.root_node().descendant_for_byte_range(byte, byte).filter(|n| n.kind() == "identifier") else { return Vec::new() };
    let name = src(id, text);
    let attribute = id.parent().filter(|p| p.kind() == "attribute" && p.child_by_field_name("attribute") == Some(id));
    if attribute.is_none() {
        // The words of other languages.
        if let Some(word) = [("true", "True"), ("false", "False"), ("null", "None"), ("nil", "None"), ("none", "None"), ("NULL", "None")].iter().find(|(w, _)| *w == name) {
            return vec![word.1.into()];
        }
    }
    let known: BTreeSet<String> = match attribute {
        // Only what `self` has is known here.
        Some(a) => match a.child_by_field_name("object").map(|o| src(o, text)) {
            Some("self" | "cls") => members(tree, text, byte).unwrap_or_default(),
            _ => return Vec::new(),
        },
        None => local_names(tree, text, byte).into_iter().chain(ModuleFacts::of(tree, text).names().cloned()).chain(BUILTINS.split_whitespace().map(str::to_string)).collect(),
    };
    let len = name.chars().count();
    // Every short name is close to every other one.
    let most = match len {
        0..=2 => return Vec::new(),
        3..=4 => 1,
        _ => 2,
    };
    let close = known.into_iter().filter(|k| k != name && k.chars().count().abs_diff(len) <= most && k.chars().count() > 1);
    let mut found: Vec<(usize, String)> = close.map(|k| (distance(name, &k), k)).filter(|(d, _)| *d <= most).collect();
    found.sort();
    found.into_iter().take(3).map(|(_, k)| k).collect()
}

/// The method that `self.go(1, x)` at `byte` calls, after the method the call is in.
pub fn create_method(tree: &Tree, text: &str, byte: usize) -> Option<(String, Edit)> {
    let id = tree.root_node().descendant_for_byte_range(byte, byte).filter(|n| n.kind() == "identifier")?;
    let attribute = id.parent().filter(|p| p.kind() == "attribute")?;
    let call = attribute.parent().filter(|c| c.kind() == "call" && c.child_by_field_name("function") == Some(attribute))?;
    let me = src(attribute.child_by_field_name("object")?, text);
    let name = src(attribute.child_by_field_name("attribute")?, text);
    let d = definition_at(tree, text, byte).filter(|d| d.method)?;
    if d.params.first().map(|p| p.name.as_str()) != Some(me) || !matches!(me, "self" | "cls") {
        return None;
    }
    let mut function = enclosing(tree, byte, "function_definition")?;
    if function.child_by_field_name("name").map(|n| src(n, text)) != Some(d.name.as_str()) {
        return None;
    }
    if let Some(outer) = function.parent().filter(|p| p.kind() == "decorated_definition") {
        function = outer;
    }
    let mut params = vec![me.to_string()];
    params.extend(crate::intentions::call_params(call, text)?);
    let indent = indent_at(text, function.start_byte());
    let unit = if indent.contains('\t') { "\t" } else { "    " };
    let decorator = if me == "cls" { format!("{indent}@classmethod\n") } else { String::new() };
    let awaited = call.parent().is_some_and(|p| p.kind() == "await");
    let def = format!("{decorator}{indent}{}def {name}({}):\n{indent}{unit}pass\n", if awaited { "async " } else { "" }, params.join(", "));
    let end = function.end_byte();
    let edit = match text[end..].find('\n') {
        Some(i) => (end + i + 1..end + i + 1, format!("\n{def}")),
        None => (text.len()..text.len(), format!("\n\n{def}")),
    };
    debug_assert!(edit.0.start == line_start(text, edit.0.start) || edit.0.start == text.len());
    Some((name.to_string(), edit))
}

/// The function that `call` calls, when this file says which: one of the module, a class of
/// the module by its `__init__`, or a method of the class around the call. With whether the
/// first parameter is filled by the object.
fn callee(tree: &Tree, text: &str, call: Node) -> Option<(Definition, bool)> {
    let f = call.child_by_field_name("function")?;
    let method = |class: Node, name: &str| {
        let body = class.child_by_field_name("body")?;
        let mut w = body.walk();
        let found = body.named_children(&mut w).find(|d| d.kind() == "function_definition" && d.child_by_field_name("name").is_some_and(|n| src(n, text) == name))?;
        definition_of(found, text)
    };
    if f.kind() == "attribute" {
        let object = src(f.child_by_field_name("object")?, text);
        let class = enclosing(tree, call.start_byte(), "class_definition").filter(|_| object == "self")?;
        return Some((method(class, src(f.child_by_field_name("attribute")?, text))?, true));
    }
    let name = src(Some(f).filter(|f| f.kind() == "identifier")?, text);
    if local_names(tree, text, call.start_byte()).contains(name) || top_names(tree, text).iter().filter(|n| *n == name).count() > 1 {
        return None;
    }
    let d = top_definition(tree, text, name)?;
    if d.class {
        let class = enclosing(tree, d.name_range.start, "class_definition")?;
        return Some((method(class, "__init__")?, true));
    }
    // Decorators may change what the function takes.
    (!text[d.range.clone()].starts_with('@')).then_some((d, false))
}

/// `area(2, 3)` → `area(width=2, height=3)`: the names of the arguments that can have one.
pub fn name_arguments(tree: &Tree, text: &str, byte: usize) -> Option<Vec<Edit>> {
    let mut n = tree.root_node().descendant_for_byte_range(byte, byte)?;
    // On the called name or between the brackets, not deep in an argument.
    let call = loop {
        match n.kind() {
            "call" => break n,
            "block" | "module" | "lambda" => return None,
            _ => n = n.parent()?,
        }
    };
    let (d, bound) = callee(tree, text, call)?;
    let list = call.child_by_field_name("arguments").filter(|a| a.kind() == "argument_list")?;
    let mut w = list.walk();
    let args: Vec<Node> = list.named_children(&mut w).filter(|a| a.kind() != "comment").collect();
    if args.iter().any(|a| matches!(a.kind(), "list_splat" | "dictionary_splat")) || d.params.iter().any(|p| p.kind == ParamKind::Star) {
        return None;
    }
    // Before `/` a parameter has no name for callers.
    let unnamed = d.params.iter().position(|p| p.kind == ParamKind::Separator && p.name == "/").unwrap_or(0);
    let plain = d.params.iter().enumerate().filter(|(_, p)| p.kind == ParamKind::Plain).skip(usize::from(bound));
    let given: Vec<&Node> = args.iter().take_while(|a| a.kind() != "keyword_argument").collect();
    let params: Vec<(usize, &str)> = plain.map(|(i, p)| (i, p.name.as_str())).collect();
    if given.len() > params.len() {
        return None;
    }
    let edits: Vec<Edit> = given.iter().zip(&params).filter(|(_, (i, _))| *i >= unnamed).map(|(a, (_, name))| (a.start_byte()..a.start_byte(), format!("{name}="))).collect();
    // A generator without brackets of its own can only stand alone.
    (!edits.is_empty() && !given.iter().any(|a| a.kind() == "named_expression")).then_some(edits)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLASS: &str = "class Shop:\n    rate = 2\n\n    def __init__(self):\n        self.items = []\n\n    def total(self):\n        return count(items, rate, ites)\n\n    def count(self): ...\n\n    @staticmethod\n    def make():\n        return items\n";

    fn tree(t: &str) -> Tree {
        crate::parse_full(crate::Lang::Python, t, None).unwrap()
    }

    fn apply(text: &str, e: Edit) -> String {
        let mut t = text.to_string();
        t.replace_range(e.0, &e.1);
        t
    }

    #[test]
    fn missing_self() {
        let t = tree(CLASS);
        let at = |s: &str| CLASS.find(s).unwrap();
        assert_eq!(apply(CLASS, add_self(&t, CLASS, at("items, ")).unwrap().1), CLASS.replace("count(items", "count(self.items"));
        assert_eq!(add_self(&t, CLASS, at("count(")).unwrap().0, "self.count");
        assert_eq!(add_self(&t, CLASS, at("rate, ")).unwrap().0, "self.rate");
        assert!(add_self(&t, CLASS, at("ites")).is_none() && add_self(&t, CLASS, CLASS.rfind("items").unwrap()).is_none());
        let c = "class A:\n    x = 1\n    @classmethod\n    def f(cls):\n        return x\n\ndef f(self):\n    return x\n";
        assert_eq!(add_self(&tree(c), c, c.find("x\n\n").unwrap()).unwrap().0, "cls.x");
        assert!(add_self(&tree(c), c, c.rfind('x').unwrap()).is_none());
    }

    #[test]
    fn similar() {
        let of = |t: &str, at: &str| similar_names(&tree(t), t, t.find(at).unwrap());
        assert_eq!(of("def f(value, other):\n    return vlaue\n", "vlaue"), ["value"]);
        assert_eq!(of("import requests\nreqests.get()\n", "reqests"), ["requests"]);
        assert_eq!(of("x = true\n", "true"), ["True"]);
        assert_eq!(of("x = pritn\n", "pritn"), ["print"]);
        assert_eq!(of("class A:\n    def __init__(self):\n        self.height = 1\n    def f(self):\n        return self.hieght\n", "hieght"), ["height"]);
        assert!(of("ab = 1\nx = ac\n", "ac").is_empty() && of("total = 1\nx = window\n", "window").is_empty());
        // What another object has is not known.
        assert!(of("height = 1\nx = a.hieght\n", "hieght").is_empty());
        assert!(similar_names(&tree(""), "", 0).is_empty());
        assert_eq!([distance("abc", "acb"), distance("", "ab"), distance("жук", "жак")], [1, 2, 1]);
    }

    #[test]
    fn new_method() {
        let t = "class A:\n    @deco\n    def f(self, x):\n        self.go(1, x, key=2)\n\n    def g(self): ...\n";
        let (name, e) = create_method(&tree(t), t, t.find("go").unwrap()).unwrap();
        assert_eq!(name, "go");
        assert_eq!(apply(t, e), "class A:\n    @deco\n    def f(self, x):\n        self.go(1, x, key=2)\n\n    def go(self, param, x, key):\n        pass\n\n    def g(self): ...\n");
        let t = "class A:\n\tasync def f(self):\n\t\tawait self.go()";
        assert_eq!(apply(t, create_method(&tree(t), t, t.find("go").unwrap()).unwrap().1), "class A:\n\tasync def f(self):\n\t\tawait self.go()\n\n\tasync def go(self):\n\t\tpass\n");
        for (t, at) in [("def f(self):\n    self.go()\n", "go"), ("class A:\n    def f(self):\n        other.go()\n", "go"), ("class A:\n    def f(self):\n        self.go\n", "go")] {
            assert!(create_method(&tree(t), t, t.find(at).unwrap()).is_none(), "{t}");
        }
    }

    #[test]
    fn argument_names() {
        let f = |t: &str, at: &str| {
            let edits = name_arguments(&tree(t), t, t.rfind(at).unwrap())?;
            Some(edits.into_iter().rev().fold(t.to_string(), |t, e| apply(&t, e)).lines().last().unwrap().to_string())
        };
        assert_eq!(f("def area(width, height=1, *, unit='m'): ...\narea(2, h(3), unit='x')\n", "area(").unwrap(), "area(width=2, height=h(3), unit='x')");
        assert_eq!(f("def f(a, /, b): ...\nf(1, 2)\n", "f(").unwrap(), "f(1, b=2)");
        assert_eq!(f("class P:\n    def __init__(self, x): ...\nP(1)\n", "P(").unwrap(), "P(x=1)");
        assert_eq!(f("class P:\n    def go(self, x): ...\n    def f(self):\n        self.go(1)\n", "go(").unwrap(), "        self.go(x=1)");
        for t in ["def f(*a): ...\nf(1)\n", "def f(a): ...\nf(*x)\n", "def f(a): ...\nf(a=1)\n", "def f(a): ...\nf(1, 2)\n", "@deco\ndef f(a): ...\nf(1)\n", "f(1)\n", "def f(a): ...\nf = g\nf(1)\n"] {
            assert!(f(t, "f(").is_none(), "{t}");
        }
    }
}
