//! Tests that cannot run as written: a fixture that was never asked for, `parametrize` with
//! names or values that do not fit, fewer parameters than `patch` passes.

use super::facts::{decorator_name, last_part};
use super::{kids, src, walk, Context, Finding, FixKind, Path, Problem};
use crate::fixtures::BUILTIN;
use crate::signature::{definition_of, Definition, ParamKind};
use std::collections::HashSet;
use tree_sitter::{Node, Tree};

/// The fixtures a file can use.
#[derive(Default)]
pub(super) struct Fixtures {
    /// Functions of this file that are fixtures under their own name.
    here: HashSet<String>,
    /// With what they take, and those of other files.
    all: HashSet<String>,
}

impl Fixtures {
    pub(super) fn of(tree: &Tree, text: &str, cx: &Context) -> Fixtures {
        let found = crate::fixtures::fixtures(tree, text);
        // Of the module's top level only: inside a class the name is an attribute.
        let top = |b: usize| text[..b].rfind('\n').is_none_or(|i| text[i + 1..].starts_with(|c: char| !c.is_whitespace()));
        let here = found.iter().filter(|f| text.get(f.at.clone()) == Some(f.name.as_str()) && top(f.at.start)).map(|f| f.name.clone()).collect();
        let all = crate::fixtures::parameters(tree, text).into_iter().chain(cx.fixtures.iter().cloned()).chain(BUILTIN.iter().map(|b| b.to_string())).collect();
        Fixtures { here, all }
    }
}

pub(super) fn check(def: Node, path: Path, text: &str, fixtures: &Fixtures, cx: &Context, out: &mut Vec<Finding>) {
    let outer = path.last().filter(|p| p.kind() == "decorated_definition");
    let decorators: Vec<Node> = outer.map(|o| kids(*o).into_iter().filter(|k| k.kind() == "decorator").collect()).unwrap_or_default();
    let above = &path[..path.len() - usize::from(outer.is_some())];
    let method = above.len() > 1 && above[above.len() - 2].kind() == "class_definition";
    let Some(d) = definition_of(def, text) else { return };
    if !decorators.is_empty() {
        patches(&d, method, &decorators, text, out);
    }
    if !cx.tests || !(above.len() == 1 || method) {
        return;
    }
    let fixture = decorators.iter().any(|x| last_part(decorator_name(*x, text)) == "fixture");
    if fixture || d.name.starts_with("test") {
        not_requested(def, &d, fixtures, text, out);
    }
    if d.name.starts_with("test") {
        parametrize(&d, &decorators, fixtures, text, out);
    }
}

fn adding(d: &Definition, name: &str) -> Option<(FixKind, Vec<crate::signature::Edit>)> {
    Some((FixKind::AddParameter(name.to_string()), vec![crate::signature::add_param(d, name)?]))
}

/// A fixture's name in a test that has no such parameter is the fixture's function.
fn not_requested(def: Node, d: &Definition, fixtures: &Fixtures, text: &str, out: &mut Vec<Finding>) {
    if fixtures.here.is_empty() {
        return;
    }
    let Some(body) = def.child_by_field_name("body") else { return };
    let mut seen: HashSet<String> = d.params.iter().map(|p| p.name.clone()).chain([d.name.clone()]).collect();
    let mut found: Vec<(String, std::ops::Range<usize>)> = Vec::new();
    walk(body, &mut |n, path| {
        if n.kind() != "identifier" || !fixtures.here.contains(src(n, text)) {
            return true;
        }
        let name = src(n, text);
        let Some(p) = path.last() else { return true };
        let is = |field: &str| p.child_by_field_name(field).is_some_and(|c| c.id() == n.id());
        let value = match p.kind() {
            "attribute" if is("attribute") => return true,
            "keyword_argument" if is("name") => return true,
            // The function itself is meant: `client.__wrapped__(…)`.
            "attribute" if p.child_by_field_name("attribute").is_some_and(|a| src(a, text).starts_with("__")) => false,
            "attribute" | "call" | "argument_list" | "subscript" | "binary_operator" | "comparison_operator" | "return_statement" | "yield" | "with_item" | "assert_statement"
            | "keyword_argument" | "interpolation" => true,
            "assignment" => is("right"),
            _ => false,
        };
        // The first place decides; an assignment before it makes the name a local one.
        if seen.insert(name.to_string()) && value {
            found.push((name.to_string(), n.byte_range()));
        }
        true
    });
    // Bound anywhere in the test: a variable of its own.
    let own = |name: &str| {
        let mut bound = false;
        walk(body, &mut |n, path| {
            if n.kind() == "identifier" && src(n, text) == name {
                let p = path.last();
                bound |= p.is_some_and(|p| {
                    let left = p.child_by_field_name("left").or(p.child_by_field_name("name")).or(p.child_by_field_name("alias")).is_some_and(|c| c.id() == n.id());
                    left && !matches!(p.kind(), "keyword_argument") && !matches!(p.kind(), "binary_operator" | "comparison_operator" | "boolean_operator")
                        || matches!(p.kind(), "pattern_list" | "tuple_pattern" | "as_pattern_target" | "global_statement" | "parameters" | "lambda_parameters" | "dotted_name")
                });
            }
            !bound
        });
        bound
    };
    for (name, range) in found {
        if !own(&name) {
            out.push(Finding { fix: adding(d, &name), problem: Problem::Fixture(name), range, row: 0 });
        }
    }
}

/// The text inside the quotes of a plain string.
fn plain<'a>(n: Node, text: &'a str) -> Option<&'a str> {
    let s = src(n, text);
    let ok = n.kind() == "string" && s.starts_with(['"', '\'']) && !s.starts_with("\"\"\"") && !s.starts_with("'''") && !s.contains('\\');
    ok.then(|| s.get(1..s.len() - 1)).flatten()
}

fn parametrize(d: &Definition, decorators: &[Node], fixtures: &Fixtures, text: &str, out: &mut Vec<Finding>) {
    // Any other decorator may take the arguments away.
    let known = |x: &Node| decorator_name(*x, text).starts_with("pytest.mark.") || decorator_name(*x, text).starts_with("mark.") || decorator_name(*x, text) == "staticmethod";
    if !decorators.iter().all(known) || d.params.iter().any(|p| matches!(p.kind, ParamKind::Star | ParamKind::DoubleStar)) {
        return;
    }
    for x in decorators.iter().filter(|x| last_part(decorator_name(**x, text)) == "parametrize") {
        let Some(args) = x.named_child(0).and_then(|c| c.child_by_field_name("arguments")).map(kids) else { continue };
        if args.iter().any(|a| matches!(a.kind(), "list_splat" | "dictionary_splat")) {
            continue;
        }
        let Some(first) = args.first().filter(|a| a.kind() != "keyword_argument") else { continue };
        let names: Option<Vec<&str>> = match first.kind() {
            "string" => plain(*first, text).map(|s| s.split(',').map(str::trim).filter(|n| !n.is_empty()).collect()),
            "list" | "tuple" => kids(*first).into_iter().map(|k| plain(k, text).map(str::trim)).collect(),
            _ => None,
        };
        let Some(names) = names.filter(|n| !n.is_empty()) else { continue };
        let indirect = args.iter().any(|a| a.child_by_field_name("name").is_some_and(|n| src(n, text) == "indirect"));
        for name in names.iter().filter(|n| !indirect && !fixtures.all.contains(**n) && !d.params.iter().any(|p| p.name == **n)) {
            // `a-b` or an f-string's leftovers are another mistake.
            if name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                out.push(Finding { problem: Problem::ParametrizeName(name.to_string()), range: first.byte_range(), row: 0, fix: adding(d, name) });
            }
        }
        // With one name the whole value is its value: `("a", [(1, 2)])`.
        let Some(rows) = args.get(1).filter(|a| names.len() > 1 && matches!(a.kind(), "list" | "tuple")) else { continue };
        for row in kids(*rows) {
            let values = match row.kind() {
                "tuple" | "list" => kids(row),
                "call" if matches!(row.child_by_field_name("function").map(|f| last_part(src(f, text))), Some("param")) => {
                    let args = row.child_by_field_name("arguments").map(kids).unwrap_or_default();
                    if args.iter().any(|a| a.kind() == "dictionary_splat") {
                        continue;
                    }
                    args.into_iter().filter(|a| a.kind() != "keyword_argument").collect()
                }
                _ => continue,
            };
            if values.len() != names.len() && !values.iter().any(|v| v.kind() == "list_splat") {
                out.push(Finding { problem: Problem::ParametrizeRow { names: names.len(), values: values.len() }, range: row.byte_range(), row: 0, fix: None });
            }
        }
    }
}

/// How many arguments a `patch` decorator passes; `None` when it cannot be told.
fn passes(d: Node, text: &str) -> Option<usize> {
    let name = decorator_name(d, text);
    let args = d.named_child(0)?.child_by_field_name("arguments").map(kids)?;
    if args.iter().any(|a| matches!(a.kind(), "list_splat" | "dictionary_splat")) {
        return None;
    }
    let given = args.iter().filter(|a| a.kind() != "keyword_argument").count();
    let new = args.iter().any(|a| a.child_by_field_name("name").filter(|_| a.kind() == "keyword_argument").is_some_and(|n| src(n, text) == "new"));
    let place = match name {
        "patch" | "mock.patch" | "unittest.mock.patch" => 1,
        "patch.object" | "mock.patch.object" | "unittest.mock.patch.object" => 2,
        "patch.dict" | "mock.patch.dict" | "unittest.mock.patch.dict" => return Some(0),
        n if n.starts_with("pytest.mark.") => return Some(0),
        _ => return None,
    };
    Some(usize::from(!new && given <= place))
}

/// Each `patch` passes the object it puts in place, from the lowest one up.
fn patches(d: &Definition, method: bool, decorators: &[Node], text: &str, out: &mut Vec<Finding>) {
    let Some(counts) = decorators.iter().map(|x| passes(*x, text)).collect::<Option<Vec<_>>>() else { return };
    let total: usize = counts.iter().sum();
    if total == 0 || d.params.iter().any(|p| p.kind == ParamKind::Star) {
        return;
    }
    let taken = d.params.iter().filter(|p| p.kind == ParamKind::Plain).count().saturating_sub(usize::from(method));
    if taken >= total {
        return;
    }
    // The missing ones are of the upper decorators.
    let mut lower: Vec<&Node> = decorators.iter().zip(&counts).filter(|(_, n)| **n == 1).map(|(x, _)| x).collect();
    lower.reverse();
    let named: Vec<String> = lower[taken..]
        .iter()
        .filter_map(|x| {
            let args = kids(x.named_child(0)?.child_by_field_name("arguments")?);
            let target = args.iter().rev().filter(|a| a.kind() == "string").find_map(|a| plain(*a, text))?;
            let last = last_part(target);
            (!last.is_empty() && last.chars().all(|c| c.is_alphanumeric() || c == '_')).then(|| format!("mock_{}", last.trim_start_matches('_').to_lowercase()))
        })
        .collect();
    let new: HashSet<&String> = named.iter().collect();
    let clear = named.len() == total - taken && new.len() == named.len() && !d.params.iter().any(|p| new.contains(&p.name));
    let fix = clear.then(|| adding(d, &named.join(", "))).flatten();
    out.push(Finding { problem: Problem::PatchArguments { patches: total, parameters: taken }, range: d.name_range.clone(), row: 0, fix });
}
