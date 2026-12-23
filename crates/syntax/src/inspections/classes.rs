//! Methods without `self`, a base's `__init__` that is not called, attributes that appear
//! after `__init__`, abstract methods left open.

use super::facts::{ancestors, decorator_name, last_part, methods, name_of, self_accesses, self_name, Access, ClassFacts, Def};
use super::{kids, src, walk, Context, Finding, FixKind, ModuleFacts, Path, Problem};
use crate::intentions::{indent_at, line_start};
use crate::signature::{Edit, ParamKind};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use tree_sitter::Node;

pub(super) fn check(class: Node, path: Path, text: &str, facts: &ModuleFacts, cx: &Context, out: &mut Vec<Finding>) {
    no_self(class, text, out);
    // The facts are about classes of the module itself.
    let top = path.iter().all(|p| matches!(p.kind(), "module" | "decorated_definition"));
    let Some(mine) = facts.class(name_of(class, text)).filter(|_| top) else { return };
    let above = ancestors(mine, cx.file, facts, cx.modules);
    if let Some(above) = &above {
        super_init(class, mine, above, text, cx, out);
        outside_init(class, mine, above, text, out);
        abstracts(class, mine, above, facts, text, out);
    }
}

fn push(out: &mut Vec<Finding>, problem: Problem, range: Range<usize>, fix: Option<(FixKind, Vec<Edit>)>) {
    out.push(Finding { problem, range, row: 0, fix });
}

/// `def go(): …` in a class: it cannot be called on an object.
fn no_self(class: Node, text: &str, out: &mut Vec<Finding>) {
    let bases = class.child_by_field_name("superclasses").map_or("", |s| src(s, text));
    // zope's interfaces describe methods without `self`.
    if bases.contains("Interface") || src(class, text).contains("getattr(") {
        return;
    }
    // A class whose functions all take no object only groups them.
    let of_object = |d: &Def| d.node.child_by_field_name("parameters").is_some_and(|p| !kids(p).is_empty());
    if bases.is_empty() && !methods(class).iter().any(of_object) {
        return;
    }
    let mut plain: Vec<(Node, Node, &'static str)> = Vec::new();
    for d in methods(class) {
        let Some(params) = d.node.child_by_field_name("parameters").filter(|p| kids(*p).is_empty()) else { continue };
        let known = |x: &Node| matches!(decorator_name(*x, text), "property" | "classmethod" | "abstractmethod" | "abc.abstractmethod");
        if !d.decorators.iter().all(known) {
            continue;
        }
        let Some(at) = d.node.child_by_field_name("name") else { continue };
        let name = src(at, text);
        let cls = d.decorators.iter().any(|x| decorator_name(*x, text) == "classmethod") || matches!(name, "__new__" | "__init_subclass__" | "__class_getitem__");
        plain.push((at, params, if cls { "cls" } else { "self" }));
    }
    if plain.is_empty() {
        return;
    }
    // A function for the class body itself: called there, or wrapped after its definition.
    let mut used: HashSet<&str> = HashSet::new();
    for s in class.child_by_field_name("body").map(kids).unwrap_or_default() {
        let used = &mut used;
        walk(s, &mut |n, path| {
            if n.kind() == "identifier" && !path.last().is_some_and(|p| p.kind() == "function_definition") {
                used.insert(src(n, text));
            }
            // Methods do not see the names of the class body.
            !(n.kind() == "block" && path.last().is_some_and(|p| p.kind() == "function_definition"))
        });
    }
    for (name, params, first) in plain.into_iter().filter(|p| !used.contains(src(p.0, text))) {
        let at = params.start_byte() + 1;
        push(out, Problem::NoSelf(first), name.byte_range(), Some((FixKind::AddParameter(first.into()), vec![(at..at, first.into())])));
    }
}

/// Names of classes that stand in for others in tests.
fn is_double(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["fake", "mock", "dummy", "stub", "null", "noop"].iter().any(|w| n.contains(w))
}

/// An `__init__` that leaves out the base's one, which sets attributes that nothing here does.
fn super_init(class: Node, mine: &ClassFacts, above: &[Arc<ClassFacts>], text: &str, cx: &Context, out: &mut Vec<Finding>) {
    let Some(own) = &mine.init else { return };
    if cx.tests || is_double(&mine.name) || mine.changes_names() || above.iter().any(|c| c.changes_names()) {
        return;
    }
    let Some((base, init)) = above.iter().find_map(|c| Some((c, c.init.as_ref()?))) else { return };
    let set_here = |a: &String| own.sets.contains(a) || mine.names.contains(a) || above.iter().any(|c| c.names.contains(a));
    // Read by a method that this class has, not by one it replaced.
    let needed = |a: &String| {
        let all: Vec<&ClassFacts> = std::iter::once(mine).chain(above.iter().map(|c| &**c)).collect();
        all.iter().enumerate().any(|(i, c)| c.reads.iter().any(|(m, r)| m != "__init__" && r.contains(a) && !all[..i].iter().any(|n| n.names.contains(m))))
    };
    let Some(attribute) = init.sets.iter().find(|a| !set_here(a) && needed(a)) else { return };
    // Someone else in the class may call it, or the attribute is set in another method.
    let all = src(class, text);
    if all.contains("super(") || all.contains(".__init__") || mine.attributes.contains(attribute) || all.contains("NotImplemented") {
        return;
    }
    let Some(def) = methods(class).into_iter().find(|d| name_of(d.node, text) == "__init__") else { return };
    let Some(name) = def.node.child_by_field_name("name") else { return };
    let fix = call_super(&def, own, init, text);
    push(out, Problem::SuperInit { base: base.name.clone(), attribute: attribute.clone() }, name.byte_range(), fix);
}

/// `super().__init__(…)` first in `__init__`, when the parameters of both say what to pass.
fn call_super(def: &Def, own: &super::Init, base: &super::Init, text: &str) -> Option<(FixKind, Vec<Edit>)> {
    let has = |name: &str| own.params.iter().any(|p| p.name == name && matches!(p.kind, ParamKind::Plain | ParamKind::KeywordOnly));
    let mut args = Vec::new();
    for p in &base.params {
        match p.kind {
            ParamKind::Plain if has(&p.name) && !p.default => args.push(p.name.clone()),
            ParamKind::Plain | ParamKind::KeywordOnly if has(&p.name) => args.push(format!("{0}={0}", p.name)),
            ParamKind::Plain | ParamKind::KeywordOnly if !p.default => return None,
            _ => {}
        }
    }
    let body = def.node.child_by_field_name("body")?;
    let first = body.named_child(0)?;
    let doc = first.kind() == "expression_statement" && first.named_child(0).is_some_and(|s| s.kind() == "string");
    let next = if doc { first.next_named_sibling() } else { Some(first) };
    let call = format!("super().__init__({})", args.join(", "));
    let edit = match next {
        Some(n) if line_start(text, n.start_byte()) > def.node.start_byte() => (n.start_byte()..n.start_byte(), format!("{call}\n{}", indent_at(text, n.start_byte()))),
        Some(_) => return None,
        None => (first.end_byte()..first.end_byte(), format!("\n{}{call}", indent_at(text, first.start_byte()))),
    };
    Some((FixKind::CallSuper, vec![edit]))
}

/// Methods run before any other use of the object.
fn runs_first(name: &str) -> bool {
    matches!(
        name,
        "__init__" | "__new__" | "__post_init__" | "__attrs_post_init__" | "__enter__" | "__aenter__" | "__setstate__" | "__set_name__" | "setUp" | "asyncSetUp" | "setUpClass" | "setUpTestData"
            | "setup" | "setup_method" | "setup_class" | "set_up" | "initialize" | "initialise" | "init"
    )
}

/// An attribute that one method sets and another reads: before the first one ran it is not
/// there.
fn outside_init(class: Node, mine: &ClassFacts, above: &[Arc<ClassFacts>], text: &str, out: &mut Vec<Finding>) {
    if mine.init.is_none() || mine.slots || mine.changes_names() || above.iter().any(|c| c.slots || c.changes_names()) {
        return;
    }
    let whole = src(class, text);
    // The class knows that attributes may be missing.
    if whole.contains("AttributeError") {
        return;
    }
    // By method: what it sets (the first place) and what it reads of `self`.
    let mut sets: HashMap<&str, Vec<(String, Range<usize>)>> = HashMap::new();
    let mut reads: HashMap<&str, HashSet<String>> = HashMap::new();
    let defs = methods(class);
    for d in &defs {
        let (Some(me), Some(body)) = (self_name(d, text), d.node.child_by_field_name("body")) else { continue };
        let name = name_of(d.node, text);
        self_accesses(body, me, text, |a, how, at| match how {
            Access::Set => sets.entry(name).or_default().push((a.to_string(), at)),
            Access::Read => {
                reads.entry(name).or_default().insert(a.to_string());
            }
        });
    }
    // What `__init__` calls, directly and further on, runs first too.
    // And so may what a base class calls: it may do so in its own `__init__`.
    let from_above = |n: &str| above.iter().any(|c| c.uses(n));
    let mut first: HashSet<&str> = defs.iter().map(|d| name_of(d.node, text)).filter(|n| runs_first(n) || from_above(n)).collect();
    let mut todo: Vec<&str> = first.iter().copied().collect();
    while let Some(m) = todo.pop() {
        // `self.size = 1` calls the setter of a property.
        let set = sets.get(m).into_iter().flatten().map(|(a, _)| a);
        for called in reads.get(m).into_iter().flatten().chain(set) {
            if let Some((name, _)) = sets.get_key_value(called.as_str()) {
                if first.insert(name) {
                    todo.push(name);
                }
            } else if let Some((name, _)) = reads.get_key_value(called.as_str()) {
                if first.insert(name) {
                    todo.push(name);
                }
            }
        }
    }
    let known: HashSet<&str> = first.iter().filter_map(|m| sets.get(m)).flatten().map(|(a, _)| a.as_str()).collect();
    let above_has = |a: &str| above.iter().any(|c| c.names.contains(a) || c.attributes.contains(a));
    let mut seen: HashSet<&str> = HashSet::new();
    for d in &defs {
        let method = name_of(d.node, text);
        for (a, at) in sets.get(method).into_iter().flatten().filter(|_| !first.contains(method)) {
            let elsewhere = || reads.iter().any(|(m, r)| *m != method && r.contains(a));
            // scikit-learn's `fit` sets names that end with `_`; a name in quotes is looked for.
            let expected = || a.ends_with('_') || whole.contains(&format!("\"{a}\"")) || whole.contains(&format!("'{a}'"));
            let set_by_all = || sets.iter().any(|(m, s)| *m != method && s.iter().any(|(x, _)| x == a) && reads.get(m).is_some_and(|r| r.contains(method)));
            if known.contains(a.as_str()) || mine.names.contains(a) || above_has(a) || !elsewhere() || expected() || set_by_all() || !seen.insert(a) {
                continue;
            }
            push(out, Problem::OutsideInit { attribute: a.clone(), method: method.to_string() }, at.clone(), declare(&defs, a, text));
        }
    }
}

/// `self.x = None` at the end of `__init__`.
fn declare(defs: &[Def], attribute: &str, text: &str) -> Option<(FixKind, Vec<Edit>)> {
    let init = defs.iter().find(|d| name_of(d.node, text) == "__init__")?;
    let me = self_name(init, text)?;
    let last = kids(init.node.child_by_field_name("body")?).pop()?;
    // A body on the line of the `def`, or one that ends by leaving.
    if line_start(text, last.start_byte()) <= init.node.start_byte() || matches!(last.kind(), "return_statement" | "raise_statement") {
        return None;
    }
    // Behind a comment on the last line.
    let end = text[last.end_byte()..].find('\n').map_or(text.len(), |i| last.end_byte() + i);
    let end = if text[..end].ends_with('\r') { end - 1 } else { end };
    let set = format!("{me}.{attribute}");
    Some((FixKind::Declare(set.clone()), vec![(end..end, format!("\n{}{set} = None", indent_at(text, last.start_byte())))]))
}

/// Whether the file calls the class.
fn is_created(class: Node, name: &str, text: &str) -> bool {
    let mut root = class;
    while let Some(p) = root.parent() {
        root = p;
    }
    let mut found = false;
    walk(root, &mut |n, _| {
        found |= n.kind() == "call" && n.child_by_field_name("function").is_some_and(|f| src(f, text) == name);
        !found
    });
    found
}

fn is_abc(c: &ClassFacts) -> bool {
    c.metaclass.as_deref().is_some_and(|m| last_part(m) == "ABCMeta")
}

/// A class that inherits abstract methods and is meant to be complete: it writes some of them,
/// or the file creates one.
fn abstracts(class: Node, mine: &ClassFacts, above: &[Arc<ClassFacts>], facts: &ModuleFacts, text: &str, out: &mut Vec<Finding>) {
    let marked = mine.metaclass.is_some() || mine.bases.iter().any(|b| matches!(last_part(b), "ABC" | "Protocol"));
    let n = mine.name.trim_start_matches('_');
    let by_name = ["Abstract", "Base"].iter().any(|w| n.starts_with(w)) || ["Base", "Mixin", "ABC", "Interface", "Protocol"].iter().any(|w| n.ends_with(w));
    if marked || by_name || !mine.abstracts.is_empty() || mine.decorated || facts.is_base(&mine.name) || is_double(&mine.name) {
        return;
    }
    // `ABC` itself is one of the classes left out of `above`.
    let abc = |c: &ClassFacts| is_abc(c) || c.bases.iter().any(|b| last_part(b) == "ABC");
    if above.iter().any(|c| c.decorated) || !above.iter().any(|c| abc(c)) {
        return;
    }
    let mut open: Vec<String> = Vec::new();
    for (i, c) in above.iter().enumerate() {
        let nearer = |m: &String| mine.names.contains(m) || above[..i].iter().any(|n| n.names.contains(m));
        open.extend(c.abstracts.iter().filter(|m| !nearer(m)).cloned());
    }
    let writes_some = || above.iter().any(|c| c.abstracts.iter().any(|m| mine.names.contains(m)));
    if let Some(name) = class.child_by_field_name("name").filter(|_| !open.is_empty() && (writes_some() || is_created(class, &mine.name, text))) {
        push(out, Problem::Abstract(open), name.byte_range(), None);
    }
}
