//! Values that cannot be what the code takes them for: the `None` of a method that changes
//! its object, a list as a dictionary key, a flag in the place of a position, the variable of
//! an outer loop after an inner one used it.

use super::{kids, src, walk, Finding, FixKind, Path, Problem};
use crate::intentions::{indent_at, line_start};
use std::collections::HashSet;
use tree_sitter::Node;

/// A built-in container whose methods return nothing when they change it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Container {
    List,
    Dict,
    Set,
}

impl Container {
    fn of_name(name: &str) -> Option<Container> {
        Some(match name {
            "list" | "List" | "typing.List" | "sorted" => Container::List,
            "dict" | "Dict" | "typing.Dict" => Container::Dict,
            "set" | "Set" | "typing.Set" => Container::Set,
            _ => return None,
        })
    }

    /// What an expression makes, when that is plain to see.
    fn of(e: Node, text: &str) -> Option<Container> {
        match e.kind() {
            "list" | "list_comprehension" => Some(Container::List),
            "dictionary" | "dictionary_comprehension" => Some(Container::Dict),
            "set" | "set_comprehension" => Some(Container::Set),
            "call" => Container::of_name(src(e.child_by_field_name("function").filter(|f| f.kind() == "identifier")?, text)),
            "parenthesized_expression" => Container::of(e.named_child(0)?, text),
            _ => None,
        }
    }

    fn returns_nothing(self, method: &str) -> bool {
        let of: &[&str] = match self {
            Container::List => &["append", "clear", "extend", "insert", "remove", "reverse", "sort"],
            Container::Dict => &["clear", "update"],
            Container::Set => &["add", "clear", "difference_update", "discard", "intersection_update", "remove", "symmetric_difference_update", "update"],
        };
        of.contains(&method)
    }
}

/// Whether `e` is `name.sort()` or another call of a method that only changes its object.
fn is_mutated(e: Node, name: &str, text: &str) -> bool {
    if e.kind() == "parenthesized_expression" {
        return e.named_child(0).is_some_and(|e| is_mutated(e, name, text));
    }
    let Some(f) = e.child_by_field_name("function").filter(|f| f.kind() == "attribute") else { return false };
    let is = |field: &str, ok: &dyn Fn(&str) -> bool| f.child_by_field_name(field).is_some_and(|n| ok(src(n, text)));
    is("object", &|o| o == name) && is("attribute", &|m| [Container::List, Container::Dict, Container::Set].iter().any(|c| c.returns_nothing(m)))
}

/// The container a name of `scope` always is: every assignment makes the same one, and
/// nothing else binds the name.
fn container_of(name: &str, scope: Node, text: &str) -> Option<Container> {
    let mut found: Option<Container> = None;
    let mut sure = true;
    let mut note = |c: Option<Container>| {
        sure &= c.is_some() && found.is_none_or(|f| Some(f) == c);
        found = c;
    };
    walk(scope, &mut |n, path| {
        if n.id() != scope.id() && matches!(n.kind(), "function_definition" | "class_definition" | "lambda") {
            // A nested function may bind it with `nonlocal`.
            let body = src(n, text);
            if body.contains("nonlocal") && body.contains(name) {
                note(None);
            }
            return false;
        }
        if n.kind() != "identifier" || src(n, text) != name {
            return true;
        }
        let Some(p) = path.last() else { return true };
        let is = |field: &str| p.child_by_field_name(field).is_some_and(|c| c.id() == n.id());
        match p.kind() {
            "assignment" if is("left") => {
                // `a = b = []` makes the list on the right end.
                let mut right = p.child_by_field_name("right");
                while let Some(r) = right.filter(|r| r.kind() == "assignment") {
                    right = r.child_by_field_name("right");
                }
                // `x = x.sort()` is the mistake looked for.
                if !right.is_some_and(|r| is_mutated(r, name, text)) {
                    note(right.and_then(|r| Container::of(r, text)));
                }
            }
            "typed_parameter" if p.named_child(0).is_some_and(|c| c.id() == n.id()) => {
                let t = p.child_by_field_name("type").map_or("", |t| src(t, text));
                note(Container::of_name(t.split('[').next().unwrap_or(t).trim()).filter(|_| !t.contains('|')));
            }
            // Read: where its value goes does not matter.
            "attribute" | "call" | "subscript" | "return_statement" | "binary_operator" | "comparison_operator" | "boolean_operator" | "not_operator" | "if_statement" | "while_statement"
            | "expression_statement" | "unary_operator" | "interpolation" | "list" | "dictionary" | "pair" | "yield" | "await" | "assert_statement" | "conditional_expression" => {}
            "argument_list" | "keyword_argument" | "augmented_assignment" => {}
            "for_statement" | "for_in_clause" if is("right") => {}
            "tuple" | "expression_list" => {}
            "assignment" if is("right") => {}
            _ => note(None),
        }
        true
    });
    found.filter(|_| sure)
}

/// How the value of an expression is used where a `None` gives the mistake away.
fn is_used<'t>(n: Node<'t>, path: Path<'t, '_>, text: &str, method: &str) -> bool {
    let mut at = n;
    for p in path.iter().rev() {
        let is = |field: &str| p.child_by_field_name(field).is_some_and(|c| c.id() == at.id());
        match p.kind() {
            "parenthesized_expression" => at = *p,
            // `_ = names.append(x)` says that the value is not wanted.
            "assignment" => return is("right") && !p.child_by_field_name("left").is_some_and(|l| src(l, text).starts_with('_')),
            // `return seen.add(x)` leaves a function that returns nothing.
            "return_statement" => return matches!(method, "sort" | "reverse" | "shuffle"),
            "for_statement" | "for_in_clause" => return is("right"),
            "attribute" => return is("object"),
            "subscript" => return is("value"),
            "argument_list" => {
                let call = path.iter().rev().skip_while(|q| q.id() != p.id()).nth(1);
                let callee = call.and_then(|c| c.child_by_field_name("function")).map_or("", |f| src(f, text));
                return matches!(callee, "len" | "list" | "tuple" | "set" | "sorted" | "sum" | "max" | "min" | "enumerate" | "zip" | "reversed") || callee.ends_with(".join");
            }
            _ => return false,
        }
    }
    false
}

pub(super) fn check_call(n: Node, path: Path, text: &str, patterns: &HashSet<String>, out: &mut Vec<Finding>) {
    let Some(f) = n.child_by_field_name("function").filter(|f| f.kind() == "attribute") else { return };
    let (Some(object), Some(method)) = (f.child_by_field_name("object"), f.child_by_field_name("attribute").map(|m| src(m, text))) else { return };
    match method {
        "append" | "clear" | "extend" | "insert" | "remove" | "reverse" | "sort" | "update" | "add" | "discard" | "difference_update" | "intersection_update" | "symmetric_difference_update"
            if is_used(n, path, text, method) =>
        {
            let made = if object.kind() == "identifier" {
                let scope = path.iter().rev().find(|p| matches!(p.kind(), "function_definition" | "class_definition" | "lambda" | "module"));
                scope.and_then(|s| container_of(src(object, text), *s, text))
            } else {
                Container::of(object, text)
            };
            if made.is_some_and(|c| c.returns_nothing(method)) {
                none_result(n, object, path, text, out);
            }
        }
        "shuffle" if src(object, text) == "random" && is_used(n, path, text, method) => {
            let list = n.child_by_field_name("arguments").and_then(|a| kids(a).into_iter().next()).filter(|a| a.kind() == "identifier");
            match list {
                Some(list) => none_result(n, list, path, text, out),
                None => out.push(Finding { problem: Problem::NoneResult(callee(n, text)), range: n.byte_range(), row: 0, fix: None }),
            }
        }
        "search" | "match" | "fullmatch" | "findall" | "finditer" | "sub" | "subn" | "split" => regex_flag(n, object, method, text, patterns, out),
        _ => {}
    }
}

/// `items.sort()`, whatever the arguments.
fn callee(call: Node, text: &str) -> String {
    format!("{}()", call.child_by_field_name("function").map_or("", |f| src(f, text)).split_whitespace().collect::<Vec<_>>().join(" "))
}

fn none_result(call: Node, object: Node, path: Path, text: &str, out: &mut Vec<Finding>) {
    // The call on a line before the statement; what used its result takes the object.
    let split = || {
        let s = path.iter().rev().find(|p| matches!(p.kind(), "expression_statement" | "return_statement" | "for_statement"))?;
        let start = s.start_byte();
        let begins_line = text[line_start(text, start)..start].trim().is_empty();
        let name = src(object, text);
        if object.kind() != "identifier" || !begins_line {
            return None;
        }
        // `items = items.sort()` is the call alone.
        let whole = s.named_child(0).filter(|a| a.kind() == "assignment" && a.child_by_field_name("left").is_some_and(|l| src(l, text) == name));
        if let Some(a) = whole.filter(|a| a.child_by_field_name("right").is_some_and(|r| r.id() == call.id())) {
            return Some(vec![(a.byte_range(), src(call, text).to_string())]);
        }
        Some(vec![(start..start, format!("{}\n{}", src(call, text), indent_at(text, start))), (call.byte_range(), name.to_string())])
    };
    out.push(Finding { problem: Problem::NoneResult(callee(call, text)), range: call.byte_range(), row: 0, fix: split().map(|e| (FixKind::SplitCall, e)) });
}

/// The names given a compiled pattern in the file: `WORD = re.compile(…)`, also `self.word`.
pub(super) fn compiled_patterns(root: Node, text: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    if !text.contains("re.compile(") {
        return out;
    }
    walk(root, &mut |n, _| {
        if n.kind() == "assignment" {
            let made = n.child_by_field_name("right").filter(|r| r.kind() == "call").and_then(|c| c.child_by_field_name("function")).is_some_and(|f| src(f, text) == "re.compile");
            if made {
                out.extend(n.child_by_field_name("left").map(|l| src(l, text).to_string()));
            }
        }
        true
    });
    out
}

/// The name of a flag of `re`, or one of several joined by `|`.
fn flag(n: Node, text: &str) -> bool {
    match n.kind() {
        "attribute" => {
            let s = src(n, text);
            s.strip_prefix("re.").is_some_and(|f| {
                matches!(f, "A" | "ASCII" | "DEBUG" | "I" | "IGNORECASE" | "L" | "LOCALE" | "M" | "MULTILINE" | "S" | "DOTALL" | "U" | "UNICODE" | "X" | "VERBOSE")
            })
        }
        "binary_operator" => n.child_by_field_name("left").is_some_and(|l| flag(l, text)) && n.child_by_field_name("right").is_some_and(|r| flag(r, text)),
        _ => false,
    }
}

/// `WORD.search(text, re.I)`: the methods of a compiled pattern take positions there.
fn regex_flag(call: Node, object: Node, method: &str, text: &str, patterns: &HashSet<String>, out: &mut Vec<Finding>) {
    let compiled = match object.kind() {
        "call" => object.child_by_field_name("function").is_some_and(|f| src(f, text) == "re.compile"),
        _ => patterns.contains(src(object, text)),
    };
    let first = if matches!(method, "sub" | "subn") { 2 } else { 1 };
    let args = call.child_by_field_name("arguments").map(kids).unwrap_or_default();
    let given = args.into_iter().take_while(|a| !matches!(a.kind(), "keyword_argument" | "list_splat" | "dictionary_splat")).skip(first).find(|a| flag(*a, text));
    if let Some(a) = given.filter(|_| compiled) {
        out.push(Finding { problem: Problem::RegexFlag(src(a, text).to_string()), range: a.byte_range(), row: 0, fix: None });
    }
}

/// The Python type of a display or comprehension that cannot be hashed.
fn unhashable(n: Node) -> Option<&'static str> {
    match n.kind() {
        "list" | "list_comprehension" => Some("list"),
        "dictionary" | "dictionary_comprehension" => Some("dict"),
        "set" | "set_comprehension" => Some("set"),
        "parenthesized_expression" => unhashable(n.named_child(0)?),
        "tuple" => kids(n).into_iter().find_map(unhashable),
        _ => None,
    }
}

pub(super) fn check_items(n: Node, path: Path, text: &str, out: &mut Vec<Finding>) {
    let items: Vec<Node> = kids(n).into_iter().filter_map(|k| if k.kind() == "pair" { k.child_by_field_name("key") } else { (n.kind() == "set").then_some(k) }).collect();
    for item in items {
        let Some(kind) = unhashable(item) else { continue };
        // `{{ name }}` is a template's placeholder in a file that is not Python yet.
        if n.kind() == "set" && item.start_byte() == n.start_byte() + 1 && matches!(kind, "set" | "dict") {
            continue;
        }
        // The error is what is tested or expected.
        let expected = path.iter().any(|p| match p.kind() {
            "with_statement" => src(*p, text).split('\n').next().is_some_and(|l| l.contains("raises") || l.contains("assertRaises")),
            "try_statement" => src(*p, text).contains("TypeError"),
            _ => false,
        });
        if !expected {
            out.push(Finding { problem: Problem::Unhashable(kind), range: item.byte_range(), row: 0, fix: hashable(item, text) });
        }
    }
}

fn hashable(item: Node, text: &str) -> Option<(FixKind, Vec<crate::signature::Edit>)> {
    let s = src(item, text);
    // A comment would swallow the bracket put after it.
    if s.contains('#') || s.len() < 2 {
        return None;
    }
    let inner = s[1..s.len() - 1].trim();
    match item.kind() {
        // What is inside must fit as well.
        "list" if kids(item).into_iter().all(|k| unhashable(k).is_none()) => {
            let one = kids(item).len() == 1 && !inner.ends_with(',');
            Some((FixKind::Tuple, vec![(item.byte_range(), format!("({inner}{})", if one { "," } else { "" }))]))
        }
        "list_comprehension" => Some((FixKind::Tuple, vec![(item.byte_range(), format!("tuple({inner})"))])),
        "set" | "set_comprehension" => Some((FixKind::FrozenSet, vec![(item.byte_range(), format!("frozenset({s})"))])),
        _ => None,
    }
}

/// The names a `for` gives values to.
fn targets<'t>(n: Node<'t>, text: &str) -> Vec<(Node<'t>, String)> {
    let mut out = Vec::new();
    let mut stack: Vec<Node> = n.child_by_field_name("left").into_iter().collect();
    while let Some(t) = stack.pop() {
        match t.kind() {
            "identifier" => out.push((t, src(t, text).to_string())),
            "pattern_list" | "tuple_pattern" | "list_pattern" | "list_splat_pattern" => stack.extend(kids(t)),
            _ => {}
        }
    }
    out
}

/// A loop inside another with the same variable, which is read again after the inner one.
pub(super) fn check_loop(inner: Node, path: Path, text: &str, out: &mut Vec<Finding>) {
    let mine: Vec<_> = targets(inner, text).into_iter().filter(|(_, n)| !n.starts_with('_')).collect();
    if mine.is_empty() {
        return;
    }
    // After a `break` the variable is what was looked for.
    let mut leaves = false;
    walk(inner, &mut |n, _| {
        leaves |= n.kind() == "break_statement";
        !leaves
    });
    if leaves {
        return;
    }
    let function = path.iter().rposition(|p| matches!(p.kind(), "function_definition" | "class_definition" | "lambda")).unwrap_or(0);
    for outer in path[function..].iter().rev().filter(|p| p.kind() == "for_statement") {
        let Some(body) = outer.child_by_field_name("body").filter(|b| b.start_byte() <= inner.start_byte() && inner.end_byte() <= b.end_byte()) else { continue };
        let theirs = targets(*outer, text);
        for (node, name) in mine.iter().filter(|(_, n)| theirs.iter().any(|(_, t)| t == n)) {
            if read_after(body, inner, name, text) {
                out.push(Finding { problem: Problem::LoopVariable(name.clone()), range: node.byte_range(), row: 0, fix: None });
            }
        }
        // Loops further out than the nearest are not looked at twice.
        break;
    }
}

/// Whether what follows `inner` in `body` reads `name` before giving it a new value.
fn read_after(body: Node, inner: Node, name: &str, text: &str) -> bool {
    let mut first: Option<bool> = None;
    walk(body, &mut |n, path| {
        if first.is_some() || n.end_byte() <= inner.end_byte() {
            return n.end_byte() > inner.end_byte() && first.is_none();
        }
        if n.kind() == "identifier" && src(n, text) == name && n.start_byte() >= inner.end_byte() {
            let Some(p) = path.last() else { return true };
            let is = |field: &str| p.child_by_field_name(field).is_some_and(|c| c.id() == n.id());
            // `x.name` and `f(name=…)` are other names; a branch the inner loop is not in
            // (`else` of an `if` around it) runs without it.
            if p.kind() == "attribute" && is("attribute") || p.kind() == "keyword_argument" && is("name") {
                return true;
            }
            let other_branch = path.iter().any(|q| matches!(q.kind(), "else_clause" | "elif_clause" | "except_clause"));
            first = Some(!other_branch && !matches!(p.kind(), "assignment" | "for_statement" | "for_in_clause" | "pattern_list" | "as_pattern_target") || p.kind() == "assignment" && is("right"));
        }
        true
    });
    first == Some(true)
}
