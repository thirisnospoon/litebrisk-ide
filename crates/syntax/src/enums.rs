//! A set of text or number values made an `Enum`: the values of a `Literal[...]`, a group of
//! constants, or literals one variable is compared with. What is found are proposals: the
//! caller shows them, and [`EnumPlan::edits`] writes the class and the chosen places.
//!
//! The members are equal to the old values (`StrEnum`, `IntEnum`, or a mixed-in type), so code
//! that is not changed goes on working. Where a value goes straight into JSON, a database or
//! the like, `.value` is written.

use crate::classes::{is_identifier, Edit};
use crate::intentions::{indent_at, line_start, src};
use crate::scope::{is_binding, name_refs_of};
use crate::Lang;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueKind {
    Text,
    Integer,
    Float,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EnumValue {
    pub member: String,
    /// The literal as written.
    pub code: String,
    /// The constant that has it now.
    pub constant: Option<String>,
    /// What two literals of the same value have in common.
    value: String,
    /// The comment after the constant.
    comment: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnumPart {
    /// This member instead of its value.
    Member(usize),
    /// The class instead of the `Literal[...]`.
    Class,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EnumUse {
    pub range: Range<usize>,
    pub part: EnumPart,
    /// The call it goes into, when that takes values out of the program.
    pub leaves: Option<String>,
    /// Written before the class name: `consts.` in `consts.STATUS_NEW`.
    prefix: String,
}

impl EnumUse {
    fn new(range: Range<usize>, part: EnumPart, leaves: Option<String>) -> Self {
        EnumUse { range, part, leaves, prefix: String::new() }
    }

    pub fn replacement(&self, plan: &EnumPlan, class: &str) -> String {
        match self.part {
            EnumPart::Class => class.to_string(),
            EnumPart::Member(i) => format!("{}{class}.{}{}", self.prefix, plan.values[i].member, if self.leaves.is_some() { ".value" } else { "" }),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Place {
    /// These whole lines become the class.
    Instead(Range<usize>),
    /// The class goes in front of this line.
    Before(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct EnumPlan {
    /// A name for the class.
    pub name: String,
    /// The name is in use already and has to stay.
    pub name_fixed: bool,
    pub kind: ValueKind,
    pub values: Vec<EnumValue>,
    pub uses: Vec<EnumUse>,
    /// Constants that have to stay besides the class.
    pub kept: BTreeSet<usize>,
    /// Where the variable itself goes out of the program, and into which call.
    pub leaving: Vec<(usize, String)>,
    place: Place,
}

// --- Literals -------------------------------------------------------------------------------

/// A plain literal: its kind, and its value in one spelling.
fn literal(n: Node, text: &str) -> Option<(ValueKind, String)> {
    let s = src(n, text);
    match n.kind() {
        "string" => {
            let body = s.trim_start_matches(['r', 'R', 'u', 'U']);
            let quote = body.chars().next().filter(|q| matches!(q, '"' | '\''))?;
            let inner = body.strip_prefix(quote)?.strip_suffix(quote)?;
            let plain = !inner.contains(['\\', '\n', quote]);
            plain.then(|| (ValueKind::Text, inner.to_string()))
        }
        "integer" => integer(s).map(|i| (ValueKind::Integer, i.to_string())),
        "float" => s.replace('_', "").parse::<f64>().ok().map(|f| (ValueKind::Float, f.to_string())),
        "unary_operator" if s.starts_with('-') => {
            let (k, v) = literal(n.child_by_field_name("argument")?, text).filter(|(k, v)| *k != ValueKind::Text && !v.starts_with('-'))?;
            Some((k, format!("-{v}")))
        }
        _ => None,
    }
}

fn integer(s: &str) -> Option<i64> {
    let s = s.replace('_', "").to_ascii_lowercase();
    match s.get(..2) {
        Some("0x") => i64::from_str_radix(&s[2..], 16).ok(),
        Some("0o") => i64::from_str_radix(&s[2..], 8).ok(),
        Some("0b") => i64::from_str_radix(&s[2..], 2).ok(),
        _ => s.parse().ok(),
    }
}

/// `in progress` → `IN_PROGRESS`, `inProgress` → `IN_PROGRESS`, `404` → `VALUE_404`.
fn member_name(value: &str) -> String {
    let mut out = String::new();
    let mut lower = false;
    for c in value.chars() {
        if c.is_alphanumeric() {
            if c.is_uppercase() && lower {
                out.push('_');
            }
            lower = c.is_lowercase() || c.is_ascii_digit();
            out.extend(c.to_uppercase());
        } else {
            lower = false;
            if !out.ends_with('_') && !out.is_empty() {
                out.push('_');
            }
        }
    }
    let out = out.trim_end_matches('_');
    match (value.is_empty(), out) {
        (true, _) => "EMPTY".into(),
        (_, "") => "VALUE".into(),
        _ if value.starts_with('-') && out.starts_with(|c: char| c.is_ascii_digit()) => format!("MINUS_{out}"),
        _ if is_identifier(out) => out.into(),
        _ => format!("VALUE_{out}"),
    }
}

/// `order_status` → `OrderStatus`.
fn class_name(name: &str) -> String {
    let words = name.split('_').filter(|w| !w.is_empty());
    let out: String = words
        .map(|w| {
            let shouted = w.chars().all(|c| !c.is_lowercase());
            let mut c = w.chars();
            let first: String = c.next().into_iter().flat_map(char::to_uppercase).collect();
            first + &if shouted { c.as_str().to_lowercase() } else { c.as_str().to_string() }
        })
        .collect();
    if is_identifier(&out) {
        out
    } else {
        "Value".into()
    }
}

#[derive(Default)]
struct Values {
    kind: Option<ValueKind>,
    list: Vec<EnumValue>,
}

impl Values {
    /// The index of the value, added when it is new; `None` for one of another kind.
    fn add(&mut self, n: Node, text: &str) -> Option<usize> {
        let (kind, value) = literal(n, text)?;
        if *self.kind.get_or_insert(kind) != kind {
            return None;
        }
        if let Some(i) = self.find(&value) {
            return Some(i);
        }
        let base = member_name(&value);
        let mut member = base.clone();
        for i in 2.. {
            if !self.list.iter().any(|v| v.member == member) {
                break;
            }
            member = format!("{base}_{i}");
        }
        self.list.push(EnumValue { member, code: src(n, text).to_string(), constant: None, value, comment: String::new() });
        Some(self.list.len() - 1)
    }

    fn find(&self, value: &str) -> Option<usize> {
        self.list.iter().position(|v| v.value == value)
    }
}

// --- Walking --------------------------------------------------------------------------------

fn kids(n: Node) -> Vec<Node> {
    let mut c = n.walk();
    n.named_children(&mut c).filter(|k| k.kind() != "comment").collect()
}

fn every<'t>(n: Node<'t>, f: &mut dyn FnMut(Node<'t>)) {
    let mut stack = vec![n];
    while let Some(n) = stack.pop() {
        f(n);
        let mut c = n.walk();
        stack.extend(n.named_children(&mut c));
    }
}

fn up<'t>(n: Node<'t>, kinds: &[&str]) -> Option<Node<'t>> {
    let mut n = Some(n);
    while let Some(x) = n {
        if kinds.contains(&x.kind()) {
            return Some(x);
        }
        n = x.parent();
    }
    None
}

/// The parts of an expression that can be its value.
fn values_of<'t>(n: Node<'t>, text: &str, out: &mut Vec<Node<'t>>) {
    match n.kind() {
        "parenthesized_expression" => kids(n).into_iter().for_each(|k| values_of(k, text, out)),
        "conditional_expression" => {
            if let [a, _, b] = kids(n)[..] {
                values_of(a, text, out);
                values_of(b, text, out);
            }
        }
        "boolean_operator" => kids(n).into_iter().for_each(|k| values_of(k, text, out)),
        _ if literal(n, text).is_some() => out.push(n),
        _ => {}
    }
}

const OUTSIDE: &[&str] = &[
    "dump", "dumps", "execute", "executemany", "executescript", "fetch", "fetchrow", "fetchval", "writerow", "writerows", "insert_one", "insert_many",
    "update_one", "update_many", "jsonify", "JsonResponse", "JSONResponse", "send_json", "to_json", "packb",
];

/// The call that takes what is at `n` out of the program: `json.dumps(...)`,
/// `cursor.execute(...)`, `post(json=...)`.
fn leaves(n: Node, text: &str) -> Option<String> {
    let mut cur = n;
    let mut json_argument = false;
    while let Some(p) = cur.parent() {
        match p.kind() {
            "keyword_argument" => json_argument = p.child_by_field_name("name").is_some_and(|k| src(k, text) == "json"),
            "call" if p.child_by_field_name("arguments").is_some_and(|a| a.id() == cur.id()) => {
                let f = src(p.child_by_field_name("function")?, text);
                let last = f.rsplit('.').next().unwrap_or(f);
                // What another function makes of it is not this value any more.
                return (OUTSIDE.contains(&last) || json_argument).then(|| f.to_string());
            }
            // Only the outcome of a comparison goes on.
            "comparison_operator" | "subscript" | "lambda" | "block" | "module" => return None,
            _ => {}
        }
        cur = p;
    }
    None
}

// --- Variables ------------------------------------------------------------------------------

/// A variable or attribute whose values the enum has.
#[derive(Debug)]
enum Var {
    /// Where the name stands.
    Name(HashSet<usize>),
    /// `self.status` in this class or function.
    Attribute(String, Range<usize>),
}

impl Var {
    fn is(&self, n: Node, text: &str) -> bool {
        match self {
            Var::Name(at) => n.kind() == "identifier" && at.contains(&n.start_byte()),
            Var::Attribute(name, within) => n.kind() == "attribute" && within.contains(&n.start_byte()) && src(n, text) == name,
        }
    }

    fn of(tree: &Tree, text: &str, n: Node) -> Option<Var> {
        match n.kind() {
            "identifier" => name_refs_of(Lang::Python, tree, text, n.start_byte()).map(|r| Var::Name(r.ranges.iter().map(|r| r.start).collect())),
            "attribute" => {
                let own = src(n, text).starts_with("self.");
                let scope = if own { up(n, &["class_definition"]) } else { up(n, &["function_definition"]) };
                Some(Var::Attribute(src(n, text).to_string(), scope.map_or(0..text.len(), |s| s.byte_range())))
            }
            _ => None,
        }
    }
}

fn is_word(op: &str) -> bool {
    matches!(op, "==" | "!=" | "in" | "not in")
}

/// The two sides of `a == b`, `a in (…)`, and the operator.
fn sides<'t>(n: Node<'t>, text: &str) -> Option<(Node<'t>, String, Node<'t>)> {
    let [a, b] = kids(n)[..] else { return None };
    let op = text[a.end_byte()..b.start_byte()].split_whitespace().collect::<Vec<_>>().join(" ");
    is_word(&op).then_some((a, op, b))
}

/// The literals a comparison compares `var` with.
fn compared<'t>(n: Node<'t>, text: &str, is_var: &dyn Fn(Node) -> bool) -> Vec<Node<'t>> {
    let Some((a, op, b)) = sides(n, text) else { return Vec::new() };
    if op.ends_with("in") {
        let list = is_var(a) && matches!(b.kind(), "tuple" | "list" | "set");
        return if list { kids(b).into_iter().filter(|k| literal(*k, text).is_some()).collect() } else { Vec::new() };
    }
    let (var, value) = if is_var(a) { (a, b) } else { (b, a) };
    (is_var(var) && literal(value, text).is_some()).then_some(value).into_iter().collect()
}

/// The literals of `case "a" | "b":`.
fn case_literals<'t>(m: Node<'t>, text: &str) -> Vec<Node<'t>> {
    fn pattern<'t>(n: Node<'t>, text: &str, out: &mut Vec<Node<'t>>) {
        match n.kind() {
            "case_pattern" | "union_pattern" | "as_pattern" => kids(n).into_iter().for_each(|k| pattern(k, text, out)),
            _ if literal(n, text).is_some() => out.push(n),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clause in m.child_by_field_name("body").map(kids).unwrap_or_default().into_iter().filter(|c| c.kind() == "case_clause") {
        kids(clause).into_iter().filter(|k| k.kind() == "case_pattern").for_each(|k| pattern(k, text, &mut out));
    }
    out
}

/// Literals that are compared with or given to one of `vars`.
fn literals_of<'t>(root: Node<'t>, text: &str, vars: &[Var]) -> Vec<Node<'t>> {
    let is_var = |n: Node| vars.iter().any(|v| v.is(n, text));
    let mut out = Vec::new();
    every(root, &mut |n| match n.kind() {
        "comparison_operator" => out.extend(compared(n, text, &is_var)),
        "match_statement" if n.child_by_field_name("subject").is_some_and(is_var) => out.extend(case_literals(n, text)),
        "assignment" if n.child_by_field_name("left").is_some_and(is_var) => {
            if let Some(v) = n.child_by_field_name("right") {
                values_of(v, text, &mut out);
            }
        }
        _ => {}
    });
    out
}

/// Where the variables themselves go out of the program.
fn leaving(root: Node, text: &str, vars: &[Var]) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    every(root, &mut |n| {
        if vars.iter().any(|v| v.is(n, text)) {
            out.extend(leaves(n, text).map(|f| (n.start_byte(), f)));
        }
    });
    out.sort();
    out.dedup();
    out
}

fn member_uses(nodes: Vec<Node>, text: &str, values: &Values) -> Vec<EnumUse> {
    let known = nodes.into_iter().filter_map(|n| Some((n, values.find(&literal(n, text).filter(|l| Some(l.0) == values.kind)?.1)?)));
    known.map(|(n, i)| EnumUse::new(n.byte_range(), EnumPart::Member(i), leaves(n, text))).collect()
}

fn sorted(mut uses: Vec<EnumUse>) -> Vec<EnumUse> {
    uses.sort_by_key(|u| u.range.start);
    uses.dedup_by_key(|u| u.range.start);
    uses
}

/// The line the class can stand on so that everything at `uses` comes after it.
fn before_all(tree: &Tree, text: &str, uses: &[EnumUse]) -> Place {
    let first = uses.iter().map(|u| u.range.start).min().unwrap_or(0);
    let mut c = tree.root_node().walk();
    let mut at = first;
    let mut comments: Option<(usize, usize)> = None;
    for k in tree.root_node().named_children(&mut c) {
        let row = k.start_position().row;
        if k.kind() == "comment" && k.start_position().column == 0 {
            // Comments right above belong to what follows.
            comments = match comments {
                Some((from, last)) if last + 1 == row => Some((from, row)),
                _ => Some((k.start_byte(), row)),
            };
            continue;
        }
        if k.end_byte() > first {
            at = comments.filter(|(_, last)| last + 1 == row).map_or(k.start_byte(), |c| c.0);
            break;
        }
        comments = None;
    }
    Place::Before(line_start(text, at))
}

// --- The three sources ----------------------------------------------------------------------

/// The enum that the values at `byte` can become.
pub fn enum_plan(tree: &Tree, text: &str, byte: usize) -> Option<EnumPlan> {
    let n = tree.root_node().descendant_for_byte_range(byte, byte)?;
    let mut cur = Some(n);
    while let Some(n) = cur {
        match n.kind() {
            "subscript" if is_literal_type(n, text) => return from_literal(tree, text, n),
            "comparison_operator" | "match_statement" => {
                // Not from somewhere in the body of the match.
                let head = n.child_by_field_name("body").is_none_or(|b| byte < b.start_byte()) || up_case(tree, byte, n);
                if let Some(p) = head.then(|| from_comparisons(tree, text, n)).flatten() {
                    return Some(p);
                }
            }
            "assignment" => {
                let right = n.child_by_field_name("right");
                if let Some(l) = right.filter(|r| is_literal_type(*r, text)) {
                    return from_literal(tree, text, l);
                }
                return from_constants(tree, text, n);
            }
            "generic_type" if is_literal_type(n, text) => return from_literal(tree, text, n),
            "function_definition" | "class_definition" | "module" => return None,
            _ => {}
        }
        cur = n.parent();
    }
    None
}

/// The caret is in a pattern of this `match`.
fn up_case(tree: &Tree, byte: usize, of: Node) -> bool {
    let n = tree.root_node().descendant_for_byte_range(byte, byte);
    let pattern = n.and_then(|n| up(n, &["case_pattern", "block", "module"])).filter(|p| p.kind() == "case_pattern");
    pattern.and_then(|p| up(p, &["match_statement"])).is_some_and(|m| m.id() == of.id())
}

/// `Literal[...]`, also `typing.Literal[...]`.
fn is_literal_type(n: Node, text: &str) -> bool {
    let s = src(n, text);
    matches!(n.kind(), "subscript" | "generic_type") && s.split('[').next().is_some_and(|h| h.trim().rsplit('.').next() == Some("Literal"))
}

/// The literals in the brackets, when nothing else is there.
fn literal_values<'t>(n: Node<'t>, text: &str) -> Option<Vec<Node<'t>>> {
    let mut out = Vec::new();
    let mut other = false;
    fn walk<'t>(n: Node<'t>, text: &str, out: &mut Vec<Node<'t>>, other: &mut bool) {
        for k in kids(n) {
            if literal(k, text).is_some() {
                out.push(k);
            } else if matches!(k.kind(), "type_parameter" | "type" | "tuple") {
                walk(k, text, out, other);
            } else {
                *other = true;
            }
        }
    }
    // The name in front of the bracket is the first child.
    for k in kids(n).into_iter().skip(1) {
        if literal(k, text).is_some() {
            out.push(k);
        } else {
            walk(k, text, &mut out, &mut other);
        }
    }
    (!other).then_some(out)
}

/// The type is the target itself, `target | None` or `Optional[target]`.
fn type_is(t: Node, text: &str, target: &dyn Fn(Node) -> bool) -> bool {
    if target(t) {
        return true;
    }
    match t.kind() {
        "type" | "binary_operator" | "union_type" => kids(t).into_iter().any(|k| type_is(k, text, target)),
        "subscript" | "generic_type" if src(t, text).split('[').next().is_some_and(|h| matches!(h.trim().rsplit('.').next(), Some("Optional" | "Final" | "ClassVar"))) => {
            kids(t).into_iter().skip(1).any(|k| type_is(k, text, target))
        }
        "type_parameter" => kids(t).into_iter().any(|k| type_is(k, text, target)),
        _ => false,
    }
}

/// Where a function or class is named, and its parameters of the type: names and places.
type Called = (HashSet<usize>, Vec<(String, Option<usize>)>);

fn from_literal(tree: &Tree, text: &str, n: Node) -> Option<EnumPlan> {
    let mut values = Values::default();
    for v in literal_values(n, text)? {
        values.add(v, text)?;
    }
    if values.list.len() < 2 {
        return None;
    }
    let root = tree.root_node();
    let stmt = n.parent().filter(|p| p.kind() == "assignment" && p.child_by_field_name("right").is_some_and(|r| r.id() == n.id()));
    let alias = stmt.and_then(|s| {
        let name = s.child_by_field_name("left").filter(|l| l.kind() == "identifier")?;
        let top = s.parent()?.parent().is_some_and(|m| m.kind() == "module");
        top.then_some((s, name))
    });
    let mut same: Vec<Node> = Vec::new();
    every(root, &mut |k| {
        if is_literal_type(k, text) {
            let set: Option<BTreeSet<String>> = literal_values(k, text).and_then(|v| v.into_iter().map(|l| literal(l, text).map(|l| l.1)).collect());
            if set.is_some_and(|s| s.len() == values.list.len() && s.iter().all(|v| values.find(v).is_some())) {
                same.push(k);
            }
        }
    });
    let mut alias_refs = HashSet::new();
    if let Some((_, name)) = alias {
        for r in name_refs_of(Lang::Python, tree, text, name.start_byte())?.ranges {
            let at = root.descendant_for_byte_range(r.start, r.end)?;
            // `get_args(Mode)` and the like need the Literal.
            if r.start != name.start_byte() && up(at, &["type", "call", "expression_statement"]).is_none_or(|p| p.kind() != "type") {
                return None;
            }
            alias_refs.insert(r.start);
        }
    }
    let target = |t: Node| same.iter().any(|s| s.id() == t.id()) || t.kind() == "identifier" && alias_refs.contains(&t.start_byte());

    let mut vars = Vec::new();
    let mut given: Vec<Node> = Vec::new();
    let mut called: Vec<Called> = Vec::new();
    every(root, &mut |k| match k.kind() {
        "typed_parameter" | "typed_default_parameter" if k.child_by_field_name("type").is_some_and(|t| type_is(t, text, &target)) => {
            if let Some(name) = k.child_by_field_name("name").or_else(|| k.named_child(0)).filter(|n| n.kind() == "identifier") {
                vars.extend(Var::of(tree, text, name));
            }
            if let Some(v) = k.child_by_field_name("value") {
                values_of(v, text, &mut given);
            }
        }
        "assignment" if k.child_by_field_name("type").is_some_and(|t| type_is(t, text, &target)) => {
            let Some(left) = k.child_by_field_name("left") else { return };
            match (up(k, &["class_definition", "function_definition"]).filter(|c| c.kind() == "class_definition"), left.kind()) {
                (Some(class), "identifier") => vars.push(Var::Attribute(format!("self.{}", src(left, text)), class.byte_range())),
                _ => vars.extend(Var::of(tree, text, left)),
            }
            if let Some(v) = k.child_by_field_name("right") {
                values_of(v, text, &mut given);
            }
        }
        "function_definition" => {
            if k.child_by_field_name("return_type").is_some_and(|t| type_is(t, text, &target)) {
                if let Some(b) = k.child_by_field_name("body") {
                    returned(b, text, &mut given);
                }
            }
            let params = k.child_by_field_name("parameters").map(kids).unwrap_or_default();
            let typed = params.iter().enumerate().filter(|(_, p)| p.child_by_field_name("type").is_some_and(|t| type_is(t, text, &target)));
            let typed: Vec<_> = typed.filter_map(|(i, p)| Some((src(p.child_by_field_name("name").or_else(|| p.named_child(0))?, text).to_string(), Some(i)))).collect();
            let is_method = up(k, &["class_definition"]).is_some();
            if let Some(name) = k.child_by_field_name("name").filter(|_| !typed.is_empty() && !is_method) {
                called.extend(name_refs_of(Lang::Python, tree, text, name.start_byte()).map(|r| (r.ranges.iter().map(|r| r.start).collect(), typed)));
            }
        }
        "class_definition" => {
            // The fields of a dataclass or model are its keyword arguments.
            let fields = k.child_by_field_name("body").map(kids).unwrap_or_default();
            let fields = fields.into_iter().filter_map(|s| s.named_child(0)).filter(|a| a.kind() == "assignment");
            let typed: Vec<_> = fields
                .filter(|a| a.child_by_field_name("type").is_some_and(|t| type_is(t, text, &target)))
                .filter_map(|a| Some((src(a.child_by_field_name("left")?, text).to_string(), None)))
                .collect();
            if let Some(name) = k.child_by_field_name("name").filter(|_| !typed.is_empty()) {
                called.extend(name_refs_of(Lang::Python, tree, text, name.start_byte()).map(|r| (r.ranges.iter().map(|r| r.start).collect(), typed)));
            }
        }
        _ => {}
    });
    every(root, &mut |k| {
        if k.kind() != "call" {
            return;
        }
        let Some((_, params)) = k.child_by_field_name("function").and_then(|f| called.iter().find(|(at, _)| f.kind() == "identifier" && at.contains(&f.start_byte()))) else {
            return;
        };
        for (i, a) in k.child_by_field_name("arguments").map(kids).unwrap_or_default().into_iter().enumerate() {
            let (value, wanted) = match a.kind() {
                "keyword_argument" => {
                    let name = a.child_by_field_name("name").map(|n| src(n, text)).unwrap_or_default();
                    (a.child_by_field_name("value"), params.iter().any(|(p, _)| p == name))
                }
                // Nobody knows how many a `*` stands for.
                "list_splat" => break,
                _ => (Some(a), params.iter().any(|(_, at)| *at == Some(i))),
            };
            if let Some(v) = value.filter(|_| wanted) {
                values_of(v, text, &mut given);
            }
        }
    });
    given.extend(literals_of(root, text, &vars));
    let mut uses = member_uses(given, text, &values);
    uses.extend(same.iter().filter(|s| s.id() != n.id() || alias.is_none()).map(|s| EnumUse::new(s.byte_range(), EnumPart::Class, None)));
    let uses = sorted(uses);
    let (name, place) = match alias {
        Some((s, name)) => (src(name, text).to_string(), Place::Instead(lines_of(text, s.byte_range()))),
        None => (class_name(&owner_name(n, text)?), before_all(tree, text, &uses)),
    };
    let leaving = leaving(root, text, &vars);
    Some(EnumPlan { name, name_fixed: alias.is_some(), kind: values.kind?, values: values.list, uses, kept: BTreeSet::new(), leaving, place })
}

/// The values of a function's own `return`s.
fn returned<'t>(n: Node<'t>, text: &str, out: &mut Vec<Node<'t>>) {
    for k in kids(n) {
        match k.kind() {
            "function_definition" | "class_definition" | "lambda" => {}
            "return_statement" => kids(k).into_iter().for_each(|v| values_of(v, text, out)),
            _ => returned(k, text, out),
        }
    }
}

/// What a type is written for: a parameter, a variable, or a function's result.
fn owner_name(n: Node, text: &str) -> Option<String> {
    let owner = up(n.parent()?, &["typed_parameter", "typed_default_parameter", "assignment", "function_definition", "module"])?;
    let name = match owner.kind() {
        "assignment" => owner.child_by_field_name("left")?,
        "typed_parameter" => owner.named_child(0)?,
        _ => owner.child_by_field_name("name")?,
    };
    let name = src(name, text).rsplit('.').next().unwrap_or_default();
    Some(name.trim_start_matches("get_").to_string())
}

/// Whole lines, the last line's end included.
fn lines_of(text: &str, r: Range<usize>) -> Range<usize> {
    line_start(text, r.start)..text[r.end..].find('\n').map_or(text.len(), |i| r.end + i + 1)
}

/// `NAME = "value"` at the top of the module: the statement, the name, the literal.
fn constant<'t>(stmt: Node<'t>, text: &str) -> Option<(Node<'t>, Node<'t>, Node<'t>)> {
    let a = stmt.named_child(0).filter(|a| stmt.kind() == "expression_statement" && stmt.named_child_count() == 1 && a.kind() == "assignment")?;
    let name = a.child_by_field_name("left").filter(|l| l.kind() == "identifier")?;
    let value = a.child_by_field_name("right").filter(|v| literal(*v, text).is_some())?;
    let shouted = src(name, text).chars().all(|c| !c.is_lowercase()) && src(name, text).chars().any(char::is_alphabetic);
    // `A = 1; B = 2` on one line stays as it is.
    let alone = text[line_start(text, stmt.start_byte())..stmt.start_byte()].is_empty() && {
        let after = text[stmt.end_byte()..].split('\n').next().unwrap_or_default().trim();
        after.is_empty() || after.starts_with('#')
    };
    (shouted && alone).then_some((stmt, name, value))
}

fn from_constants(tree: &Tree, text: &str, assignment: Node) -> Option<EnumPlan> {
    let stmt = assignment.parent()?;
    let root = tree.root_node();
    if stmt.parent()?.id() != root.id() {
        return None;
    }
    let (_, name, value) = constant(stmt, text)?;
    let kind = literal(value, text)?.0;
    let first_word = |n: &str| n.trim_start_matches('_').split('_').next().unwrap_or_default().to_string();
    let word = first_word(src(name, text));
    let all = kids(root);
    let here = all.iter().position(|s| s.id() == stmt.id())?;
    let fits = |i: usize| constant(all[i], text).filter(|(_, n, v)| first_word(src(*n, text)) == word && literal(*v, text).is_some_and(|l| l.0 == kind));
    let from = (0..=here).rev().take_while(|i| fits(*i).is_some()).last()?;
    let group: Vec<_> = (from..all.len()).map_while(fits).collect();
    if group.len() < 2 {
        return None;
    }
    // The words all names begin with; what is left has to be a name too.
    let names: Vec<Vec<&str>> = group.iter().map(|(_, n, _)| src(*n, text).trim_start_matches('_').split('_').collect()).collect();
    let mut common = (0..).take_while(|i| names.iter().all(|n| n.len() > i + 1 && n[*i] == names[0][*i])).count();
    let rest = |common: usize| names.iter().map(|n| n[common..].join("_")).collect::<Vec<_>>();
    let prefix = names[0][..common].join("_");
    while common > 1 && !rest(common).iter().all(|m| is_identifier(m)) {
        common -= 1;
    }
    if common == 0 || prefix.is_empty() {
        return None;
    }
    let mut list: Vec<EnumValue> = Vec::new();
    for ((s, n, v), member) in group.iter().zip(rest(common)) {
        let value = literal(*v, text)?.1;
        // Two names of one value would be one member with an alias.
        if list.iter().any(|x| x.value == value) {
            return None;
        }
        let comment = text[s.end_byte()..].split('\n').next().unwrap_or_default().trim_end().to_string();
        let member = if is_identifier(&member) { member } else { format!("VALUE_{member}") };
        list.push(EnumValue { member, code: src(*v, text).into(), constant: Some(src(*n, text).into()), value, comment });
    }
    let mut uses = Vec::new();
    let mut kept = BTreeSet::new();
    for (i, (_, n, _)) in group.iter().enumerate() {
        for r in name_refs_of(Lang::Python, tree, text, n.start_byte())?.ranges {
            if r.start == n.start_byte() {
                continue;
            }
            let at = root.descendant_for_byte_range(r.start, r.end)?;
            if is_binding(at) || up(at, &["global_statement", "delete_statement"]).is_some() {
                return None;
            }
            uses.push(EnumUse::new(r, EnumPart::Member(i), leaves(at, text)));
        }
        // Named as text, in `__all__` or for `getattr`.
        let name = src(*n, text);
        if text.contains(&format!("\"{name}\"")) || text.contains(&format!("'{name}'")) {
            kept.insert(i);
        }
    }
    let place = Place::Instead(lines_of(text, group[0].0.start_byte()..group.last()?.0.end_byte()));
    Some(EnumPlan { name: class_name(&prefix), name_fixed: false, kind, values: list, uses: sorted(uses), kept, leaving: Vec::new(), place })
}

fn from_comparisons(tree: &Tree, text: &str, n: Node) -> Option<EnumPlan> {
    let var = match n.kind() {
        "match_statement" => n.child_by_field_name("subject")?,
        _ => {
            let (a, op, b) = sides(n, text)?;
            if op.ends_with("in") || literal(b, text).is_some() {
                a
            } else {
                b
            }
        }
    };
    let whole = src(var, text);
    // Names and values that are Python's own.
    if whole.starts_with("__") || whole.starts_with("sys.") || whole.starts_with("os.") {
        return None;
    }
    let vars = [Var::of(tree, text, var)?];
    let root = tree.root_node();
    let mut found = literals_of(root, text, &vars);
    found.sort_by_key(|f| f.start_byte());
    let mut values = Values::default();
    for f in &found {
        values.add(*f, text)?;
    }
    let least = if values.kind? == ValueKind::Text { 2 } else { 3 };
    if values.list.len() < least {
        return None;
    }
    let uses = sorted(member_uses(found, text, &values));
    let name = class_name(whole.rsplit('.').next().unwrap_or(whole));
    let place = before_all(tree, text, &uses);
    Some(EnumPlan { name, name_fixed: false, kind: values.kind?, values: values.list, uses, kept: BTreeSet::new(), leaving: leaving(root, text, &vars), place })
}

// --- Writing --------------------------------------------------------------------------------

impl EnumPlan {
    /// The class of the standard library it is made from, and the type mixed in.
    fn base(&self, python: (u32, u32)) -> (&'static str, &'static str) {
        match self.kind {
            ValueKind::Text if python >= (3, 11) => ("StrEnum", ""),
            ValueKind::Text => ("Enum", "str, "),
            ValueKind::Integer => ("IntEnum", ""),
            ValueKind::Float => ("Enum", "float, "),
        }
    }

    /// The import the class needs.
    pub fn import(&self, python: (u32, u32)) -> String {
        format!("from enum import {}", self.base(python).0)
    }

    pub fn class(&self, name: &str, python: (u32, u32)) -> String {
        let (base, mixed) = self.base(python);
        let mut out = format!("class {name}({mixed}{base}):\n");
        for v in &self.values {
            out += &format!("    {} = {}{}\n", v.member, v.code, v.comment);
        }
        // Printed as the value, as before: newer Pythons do so by themselves.
        let own = match self.kind {
            ValueKind::Text if python < (3, 11) => Some("str.__str__"),
            ValueKind::Integer if python < (3, 11) => Some("int.__repr__"),
            ValueKind::Float => Some("float.__repr__"),
            _ => None,
        };
        if let Some(f) = own {
            out += &format!("\n    __str__ = {f}\n");
        }
        out
    }

    /// The edits of the file: the class named `name`, the import (`None` when it is there), and
    /// the chosen uses. `kept` are constants other files go on using.
    pub fn edits(&self, text: &str, name: &str, python: (u32, u32), import: Option<Edit>, chosen: &[bool], kept: &BTreeSet<usize>) -> Vec<Edit> {
        let mut kept: BTreeSet<usize> = self.kept.union(kept).copied().collect();
        let mut out = Vec::new();
        for (u, yes) in self.uses.iter().zip(chosen) {
            match (yes, u.part) {
                (true, _) => out.push((u.range.clone(), u.replacement(self, name))),
                (false, EnumPart::Member(i)) => {
                    kept.insert(i);
                }
                _ => {}
            }
        }
        let mut class = self.class(name, python);
        let aliases: Vec<String> = kept.iter().filter_map(|i| Some(format!("{} = {name}.{}\n", self.values[*i].constant.as_ref()?, self.values[*i].member))).collect();
        if !aliases.is_empty() {
            class += &format!("\n\n{}", aliases.concat());
        }
        let r = match &self.place {
            Place::Instead(r) => r.clone(),
            Place::Before(at) => *at..*at,
        };
        // Two empty lines around it.
        let blank = |lines: &str| lines.split('\n').take_while(|l| l.trim().is_empty()).count();
        let above = text[..r.start].trim_end_matches([' ', '\t']);
        let have = above.len() - above.trim_end_matches(['\n', '\r']).len();
        let mut lead = if above.trim().is_empty() && import.is_none() { 0 } else { 3usize.saturating_sub(have) };
        // `import` comes to the very place, or below it: the class needs it first.
        let import = import.map(|(at, line)| (if at.start > r.start { r.start..r.start } else { at }, line));
        if let Some((_, line)) = import.as_ref().filter(|(at, _)| at.start == r.start) {
            lead = 3usize.saturating_sub(line.len() - line.trim_end_matches('\n').len());
        }
        let below = &text[r.end..];
        let tail = if below.trim().is_empty() { 0 } else { 2usize.saturating_sub(blank(below)) };
        out.push((r, format!("{}{class}{}", "\n".repeat(lead), "\n".repeat(tail))));
        out.splice(0..0, import);
        out
    }
}

// --- Constants in other files -----------------------------------------------------------------

/// The names of one `from m import …`.
#[derive(Clone, Debug, PartialEq)]
struct ImportNames {
    range: Range<usize>,
    /// As written, and the constant it is.
    names: Vec<(String, Option<usize>)>,
}

/// Another file that uses constants of a plan.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnumElsewhere {
    pub uses: Vec<EnumUse>,
    imports: Vec<ImportNames>,
    /// Constants this file needs by their old name.
    kept: BTreeSet<usize>,
}

/// The uses of a plan's constants in another file. `is_module` tells whether a module, as it is
/// written after `from` or `import`, is the one with the constants; `None` when nothing is there.
pub fn enum_elsewhere(tree: &Tree, text: &str, plan: &EnumPlan, is_module: &dyn Fn(&str) -> bool) -> Option<EnumElsewhere> {
    let constants: BTreeMap<&str, usize> = plan.values.iter().enumerate().filter_map(|(i, v)| Some((v.constant.as_deref()?, i))).collect();
    if !constants.keys().any(|c| text.contains(c)) {
        // `from m import *` alone uses none of them.
        return None;
    }
    let root = tree.root_node();
    let mut out = EnumElsewhere::default();
    // Names the module has here: `consts`, `pkg.consts`.
    let mut modules: Vec<(String, usize)> = Vec::new();
    let mut star = false;
    every(root, &mut |n| match n.kind() {
        "import_from_statement" => {
            let Some(module) = n.child_by_field_name("module_name") else { return };
            let from = src(module, text);
            let mut c = n.walk();
            let names: Vec<Node> = n.children_by_field_name("name", &mut c).collect();
            if is_module(from) {
                if names.is_empty() {
                    star = true;
                    return;
                }
                let list: Vec<_> = names.iter().map(|k| (src(*k, text).to_string(), constants.get(src(*k, text)).copied())).collect();
                for k in names.iter().filter(|k| k.kind() == "aliased_import") {
                    out.kept.extend(k.child_by_field_name("name").and_then(|n| constants.get(src(n, text))));
                }
                if let (true, [first, ..], Some(last)) = (list.iter().any(|l| l.1.is_some()), &names[..], names.last()) {
                    let range = first.start_byte()..last.end_byte();
                    if text[range.clone()].contains('#') {
                        // The comments would be lost: this one stays.
                        out.kept.extend(list.iter().filter_map(|l| l.1));
                    } else {
                        out.imports.push(ImportNames { range, names: list });
                    }
                }
                return;
            }
            for k in names {
                let (name, bound) = match k.kind() {
                    "aliased_import" => (k.child_by_field_name("name"), k.child_by_field_name("alias")),
                    _ => (Some(k), Some(k)),
                };
                let (Some(name), Some(bound)) = (name, bound) else { continue };
                let dot = if from.ends_with('.') { "" } else { "." };
                if is_module(&format!("{from}{dot}{}", src(name, text))) {
                    modules.push((src(bound, text).to_string(), bound.start_byte()));
                }
            }
        }
        "import_statement" => {
            let mut c = n.walk();
            for k in n.children_by_field_name("name", &mut c) {
                let (name, bound) = match k.kind() {
                    "aliased_import" => (k.child_by_field_name("name"), k.child_by_field_name("alias")),
                    _ => (Some(k), Some(k)),
                };
                if let (Some(name), Some(bound)) = (name, bound) {
                    if is_module(src(name, text)) {
                        modules.push((src(bound, text).to_string(), bound.start_byte()));
                    }
                }
            }
        }
        _ => {}
    });
    if star {
        out.kept.extend(constants.values());
    }
    let imports = std::mem::take(&mut out.imports);
    for import in &imports {
        for (name, i) in import.names.iter().filter_map(|(n, i)| Some((n, (*i)?))) {
            let at = import.range.start + text[import.range.clone()].match_indices(name.as_str()).map(|m| m.0).find(|m| whole_word(&text[import.range.clone()], *m, name.len()))?;
            let refs: Vec<_> = name_refs_of(Lang::Python, tree, text, at)?.ranges.into_iter().filter(|r| r.start != at).collect();
            // Imported and not used: for others to import from here.
            if refs.is_empty() {
                out.kept.insert(i);
            }
            for r in refs {
                let Some(n) = root.descendant_for_byte_range(r.start, r.end) else { continue };
                match up(n, &["import_from_statement", "import_statement"]).is_some() || is_binding(n) {
                    true => drop(out.kept.insert(i)),
                    false => out.uses.push(EnumUse::new(r, EnumPart::Member(i), leaves(n, text))),
                }
            }
        }
    }
    out.imports = imports;
    every(root, &mut |n| {
        if n.kind() != "attribute" {
            return;
        }
        let (Some(of), Some(name)) = (n.child_by_field_name("object"), n.child_by_field_name("attribute")) else { return };
        let of = src(of, text);
        if let Some(i) = constants.get(src(name, text)).filter(|_| modules.iter().any(|(m, _)| m == of)) {
            out.uses.push(EnumUse { prefix: format!("{of}."), ..EnumUse::new(n.byte_range(), EnumPart::Member(*i), leaves(n, text)) });
        }
    });
    out.uses = sorted(std::mem::take(&mut out.uses));
    (!out.uses.is_empty() || !out.kept.is_empty()).then_some(out)
}

fn whole_word(text: &str, at: usize, len: usize) -> bool {
    let word = |c: char| c == '_' || c.is_alphanumeric();
    !text[..at].ends_with(word) && !text[at + len..].starts_with(word)
}

impl EnumElsewhere {
    /// The edits of this file, and the constants it still needs.
    pub fn edits(&self, plan: &EnumPlan, class: &str, chosen: &[bool]) -> (Vec<Edit>, BTreeSet<usize>) {
        let mut kept = self.kept.clone();
        let mut named = false;
        let mut out = Vec::new();
        for (u, yes) in self.uses.iter().zip(chosen) {
            let EnumPart::Member(i) = u.part else { continue };
            if *yes {
                named |= u.prefix.is_empty();
                out.push((u.range.clone(), u.replacement(plan, class)));
            } else {
                kept.insert(i);
            }
        }
        for import in self.imports.iter().filter(|_| named) {
            let mut names: Vec<String> = Vec::new();
            for (n, i) in &import.names {
                let new = match i {
                    Some(i) if !kept.contains(i) => class.to_string(),
                    _ => n.clone(),
                };
                if !names.contains(&new) {
                    names.push(new);
                }
            }
            if !names.iter().any(|n| n == class) {
                names.push(class.to_string());
            }
            out.push((import.range.clone(), names.join(", ")));
        }
        (out, kept)
    }
}

/// The line `byte` is on, for a list of uses.
pub fn line_at(text: &str, byte: usize) -> &str {
    let s = line_start(text, byte) + indent_at(text, byte).len();
    text[s..].split('\n').next().unwrap_or_default().trim_end()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_full;

    fn plan(text: &str, at: &str) -> Option<EnumPlan> {
        let t = parse_full(Lang::Python, text, None).unwrap();
        enum_plan(&t, text, text.find(at).unwrap())
    }

    fn apply(text: &str, mut edits: Vec<Edit>) -> String {
        edits.sort_by_key(|(r, _)| (r.start, !r.is_empty()));
        let mut out = String::new();
        let mut at = 0;
        for (r, s) in edits {
            assert!(r.start >= at, "overlap at {}", r.start);
            out += &text[at..r.start];
            out += &s;
            at = r.end;
        }
        out + &text[at..]
    }

    fn done(text: &str, at: &str, python: (u32, u32)) -> String {
        let p = plan(text, at).unwrap();
        let t = parse_full(Lang::Python, text, None).unwrap();
        let import = crate::import_edit(&t, text, &p.import(python));
        apply(text, p.edits(text, &p.name, python, Some(import), &vec![true; p.uses.len()], &BTreeSet::new()))
    }

    #[test]
    fn member_names() {
        let names = ["new", "in progress", "inProgress", "404", "-1", "", "+", "a/b", "новий", "2nd", "HTTPError"];
        let want = ["NEW", "IN_PROGRESS", "IN_PROGRESS", "VALUE_404", "MINUS_1", "EMPTY", "VALUE", "A_B", "НОВИЙ", "VALUE_2ND", "HTTPERROR"];
        assert_eq!(names.map(member_name), want);
        assert_eq!(["order_status", "ORDER_STATUS", "orderStatus", "x", "_"].map(class_name), ["OrderStatus", "OrderStatus", "OrderStatus", "X", "Value"]);
    }

    #[test]
    fn alias_of_a_literal() {
        let text = "from typing import Literal\n\nMode = Literal[\"r\", 'w']\n\n\ndef f(mode: Mode = \"r\") -> Mode:\n    if mode == \"w\" or mode in (\"r\", \"x\"):\n        return \"w\" if mode else \"r\"\n    print(\"r\")\n    return mode\n\n\nf(\"w\")\nf(mode=\"r\")\n";
        let p = plan(text, "Literal[").unwrap();
        assert!(p.name_fixed && p.name == "Mode");
        assert_eq!(
            done(text, "Literal[", (3, 11)),
            "from typing import Literal\nfrom enum import StrEnum\n\n\nclass Mode(StrEnum):\n    R = \"r\"\n    W = 'w'\n\n\ndef f(mode: Mode = Mode.R) -> Mode:\n    if mode == Mode.W or mode in (Mode.R, \"x\"):\n        return Mode.W if mode else Mode.R\n    print(\"r\")\n    return mode\n\n\nf(Mode.W)\nf(mode=Mode.R)\n"
        );
        // Something asks for the Literal itself, or it has other things in it.
        assert_eq!(plan("Mode = Literal[\"r\", \"w\"]\nALL = get_args(Mode)\n", "Literal["), None);
        assert_eq!(plan("Mode = Literal[\"r\", None]\n", "Literal["), None);
        assert_eq!(plan("Mode = Literal[\"r\", 1]\n", "Literal["), None);
    }

    #[test]
    fn literal_in_a_signature() {
        let text = "import typing\n\n# About f.\ndef f(sort_by: typing.Literal[\"a\", \"b\"] | None = None):\n    match sort_by:\n        case \"a\" | \"b\":\n            pass\n";
        let out = done(text, "Literal[", (3, 9));
        assert!(out.starts_with("import typing\nfrom enum import Enum\n"), "{out}");
        assert!(out.contains("class SortBy(str, Enum):\n    A = \"a\"\n    B = \"b\"\n\n    __str__ = str.__str__\n\n\n# About f.\ndef f(sort_by: SortBy | None = None):"), "{out}");
        assert!(out.contains("case SortBy.A | SortBy.B:"), "{out}");
    }

    #[test]
    fn dataclass_fields() {
        let text = "from typing import Literal\n\n@dataclass\nclass C:\n    kind: Literal[\"a\", \"b\"] = \"a\"\n\n    def f(self):\n        return self.kind == \"b\"\n\n\nC(kind=\"b\")\n";
        let out = done(text, "Literal[", (3, 12));
        for want in ["kind: Kind = Kind.A", "self.kind == Kind.B", "C(kind=Kind.B)", "class Kind(StrEnum):"] {
            assert!(out.contains(want), "{want}\n{out}");
        }
    }

    #[test]
    fn group_of_constants() {
        let text = "import json\n\nSTATUS_NEW = \"new\"  # just made\nSTATUS_DONE = \"done\"\nOTHER = 1\n\n\ndef f(s):\n    json.dumps({\"s\": STATUS_NEW})\n    STATUS_DONE.upper()\n    return s == STATUS_DONE\n";
        let p = plan(text, "STATUS_DONE").unwrap();
        assert_eq!((p.name.as_str(), p.values.len(), p.uses.len()), ("Status", 2, 3));
        assert_eq!(p.uses[0].leaves.as_deref(), Some("json.dumps"));
        assert_eq!(
            done(text, "STATUS_DONE", (3, 13)),
            "import json\nfrom enum import StrEnum\n\n\nclass Status(StrEnum):\n    NEW = \"new\"  # just made\n    DONE = \"done\"\n\n\nOTHER = 1\n\n\ndef f(s):\n    json.dumps({\"s\": Status.NEW.value})\n    Status.DONE.upper()\n    return s == Status.DONE\n"
        );
        // A use that was not chosen keeps the old name.
        let out = apply(text, p.edits(text, "Status", (3, 13), None, &[true, false, true], &BTreeSet::new()));
        assert!(out.contains("    DONE = \"done\"\n\n\nSTATUS_DONE = Status.DONE\n\n\nOTHER = 1"), "{out}");
        assert!(out.contains("    STATUS_DONE.upper()"));
    }

    #[test]
    fn constants_that_are_no_group() {
        assert_eq!(plan("HOST = \"a\"\nPORT = \"b\"\n", "PORT"), None);
        assert_eq!(plan("A_X = 1\nA_Y = \"b\"\n", "A_X"), None);
        assert_eq!(plan("A_X = 1\nA_Y = 1\n", "A_X"), None);
        assert_eq!(plan("A_X = 1\nA_Y = 2\nA_X = 3\n", "A_X"), None);
        assert_eq!(plan("A_X = 1; A_Y = 2\n", "A_X"), None);
        assert_eq!(plan("def f():\n    A_X = 1\n    A_Y = 2\n", "A_X"), None);
        assert_eq!(plan("", ""), None);
        // Numbers after the prefix, and names listed as text.
        let p = plan("__all__ = [\"HTTP_OK\"]\nHTTP_OK = 200\nHTTP_404 = 404\n", "HTTP_404").unwrap();
        assert_eq!((p.values[1].member.as_str(), p.kept.len()), ("VALUE_404", 1));
        assert_eq!(p.class("Http", (3, 10)), "class Http(IntEnum):\n    OK = 200\n    VALUE_404 = 404\n\n    __str__ = int.__repr__\n");
    }

    #[test]
    fn repeated_literals() {
        let text = "def f(order):\n    status = order.status\n    if status == \"new\":\n        status = \"done\"\n    elif \"lost\" == status:\n        cur.execute(q, (status,))\n    other == \"new\"\n    def g(status):\n        return status == \"zzz\"\n";
        let p = plan(text, "\"new\"").unwrap();
        assert_eq!(p.values.iter().map(|v| v.member.as_str()).collect::<Vec<_>>(), ["NEW", "DONE", "LOST"]);
        assert_eq!((p.uses.len(), p.leaving.len(), p.leaving[0].1.as_str()), (3, 1, "cur.execute"));
        let out = done(text, "\"new\"", (3, 11));
        assert!(out.starts_with("from enum import StrEnum\n\n\nclass Status(StrEnum):\n"), "{out}");
        assert!(out.contains("other == \"new\"") && out.contains("Status.LOST == status"), "{out}");
        assert_eq!(plan("if __name__ == \"a\" or __name__ == \"b\": pass\n", "=="), None);
        assert_eq!(plan("if n == 0 or n == 1: pass\n", "=="), None);
        assert_eq!(plan("if n == \"a\\n\" or n == \"b\": pass\n", "=="), None);
    }

    #[test]
    fn attributes_of_a_class() {
        let text = "class A:\n    def f(self):\n        return self.state == 1 or self.state in {2, 3}\n    def g(self):\n        self.state = 2\n\nclass B:\n    def f(self):\n        return self.state == 1\n";
        let p = plan(text, "self.state").unwrap();
        assert_eq!((p.name.as_str(), p.kind, p.uses.len()), ("State", ValueKind::Integer, 4));
    }

    #[test]
    fn other_files() {
        let main = "S_NEW = \"new\"\nS_OLD = \"old\"\n";
        let p = plan(main, "S_NEW").unwrap();
        let is = |m: &str| matches!(m, "pkg.consts" | ".consts" | "consts");
        let elsewhere = |text: &str| {
            let t = parse_full(Lang::Python, text, None).unwrap();
            enum_elsewhere(&t, text, &p, &is)
        };
        let all = |text: &str| {
            let e = elsewhere(text).unwrap();
            let (edits, kept) = e.edits(&p, "S", &vec![true; e.uses.len()]);
            (apply(text, edits), kept.into_iter().collect::<Vec<_>>())
        };
        assert_eq!(all("from pkg.consts import S_NEW, other, S_OLD\nx = S_NEW\ny = S_OLD\n"), ("from pkg.consts import S, other\nx = S.NEW\ny = S.OLD\n".into(), vec![]));
        assert_eq!(all("from .consts import (\n    S_NEW,\n    S_OLD,\n)\nx = S_NEW\n"), ("from .consts import (\n    S, S_OLD,\n)\nx = S.NEW\n".into(), vec![1]));
        assert_eq!(all("from pkg import consts\nx = consts.S_NEW\n"), ("from pkg import consts\nx = consts.S.NEW\n".into(), vec![]));
        assert_eq!(all("import pkg.consts as c\nx = c.S_NEW\n").0, "import pkg.consts as c\nx = c.S.NEW\n");
        assert_eq!(all("from pkg.consts import *\nx = S_NEW\n").1, [0, 1]);
        assert_eq!(all("from pkg.consts import S_NEW as N\n").1, [0]);
        assert_eq!(all("from pkg.consts import S_NEW\n"), ("from pkg.consts import S_NEW\n".into(), vec![0]));
        assert_eq!(elsewhere("from other import S_NEW\nx = S_NEW\n"), None);
        assert_eq!(elsewhere("x = 1\n"), None);
        let text = "from consts import S_NEW\nx = S_NEW\ny = S_NEW\n";
        let e = elsewhere(text).unwrap();
        let (edits, kept) = e.edits(&p, "S", &[true, false]);
        assert_eq!((apply(text, edits).as_str(), kept.len()), ("from consts import S_NEW, S\nx = S.NEW\ny = S_NEW\n", 1));
    }

    #[test]
    fn broken_code() {
        for text in ["if x == \"a\" or x == ", "Mode = Literal[\"a\", ", "A_B = \nA_C = 1\n", "match x:\n    case \"a\"\n"] {
            let t = parse_full(Lang::Python, text, None).unwrap();
            for i in 0..=text.len() {
                enum_plan(&t, text, i);
            }
        }
    }
}
