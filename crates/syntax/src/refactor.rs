//! Python refactorings within one file, from the syntax tree: the expressions to pick for
//! Extract Variable / Constant, where a constant goes, Extract Method and Inline. Results are
//! byte-range edits on the text; the caller applies them as one undo step.

use crate::repeats::{binds_surely, Fragment};
use crate::scope::{is_binding, is_member, is_scope};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// A byte-range edit.
pub type Edit = (Range<usize>, String);

pub(crate) const EXPRS: &[&str] = &[
    "identifier",
    "attribute",
    "call",
    "subscript",
    "binary_operator",
    "boolean_operator",
    "comparison_operator",
    "unary_operator",
    "not_operator",
    "conditional_expression",
    "string",
    "concatenated_string",
    "integer",
    "float",
    "true",
    "false",
    "none",
    "list",
    "tuple",
    "dictionary",
    "set",
    "list_comprehension",
    "dictionary_comprehension",
    "set_comprehension",
    "generator_expression",
    "parenthesized_expression",
    "await",
    "lambda",
];

/// Kinds that need no parentheses wherever an expression goes.
const ATOMS: &[&str] = &[
    "identifier",
    "attribute",
    "call",
    "subscript",
    "string",
    "concatenated_string",
    "integer",
    "float",
    "true",
    "false",
    "none",
    "list",
    "dictionary",
    "set",
    "list_comprehension",
    "dictionary_comprehension",
    "set_comprehension",
    "generator_expression",
    "parenthesized_expression",
];

pub(crate) fn src<'a>(n: Node, text: &'a str) -> &'a str {
    text.get(n.byte_range()).unwrap_or("")
}

fn is_statement(k: &str) -> bool {
    k.ends_with("_statement") || matches!(k, "block" | "module" | "decorated_definition" | "function_definition" | "class_definition")
}

fn leaf_at(tree: &Tree, byte: usize) -> Option<Node<'_>> {
    let n = tree.root_node().descendant_for_byte_range(byte, byte)?;
    if (n.kind() == "identifier" || EXPRS.contains(&n.kind())) || byte == 0 {
        return Some(n);
    }
    // Right after a word the caret is past its node.
    tree.root_node().descendant_for_byte_range(byte - 1, byte - 1)
}

/// Extract Variable / Constant without a selection: the expressions around `byte`, innermost
/// first, up to the statement (the "Expressions" choice). Assignment targets, attribute
/// names and keyword names are not expressions.
pub fn expressions_at(tree: &Tree, text: &str, byte: usize) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut n = leaf_at(tree, byte);
    while let Some(cur) = n {
        if is_statement(cur.kind()) || matches!(cur.kind(), "assignment" | "augmented_assignment") && !out.is_empty() {
            break;
        }
        let skip = cur.kind() == "identifier" && (is_member(cur) || is_binding(cur));
        if EXPRS.contains(&cur.kind()) && !skip && out.last() != Some(&cur.byte_range()) && !src(cur, text).trim().is_empty() {
            out.push(cur.byte_range());
        }
        n = cur.parent();
    }
    out
}

/// Extract Constant: the row a new module-level constant goes before (after the docstring,
/// `__future__` and the other imports at the top of the module), and whether a blank line
/// must separate it from what is above.
pub fn constant_row(tree: &Tree) -> (usize, bool) {
    let root = tree.root_node();
    let mut after = None;
    for i in 0..root.named_child_count() {
        let Some(c) = root.named_child(i as _) else { continue };
        let docstring = i == 0 && c.kind() == "expression_statement" && c.named_child(0).is_some_and(|s| s.kind() == "string");
        if docstring || matches!(c.kind(), "import_statement" | "import_from_statement" | "future_import_statement") {
            after = Some(c.end_position().row);
        } else if c.kind() != "comment" {
            break;
        }
    }
    match after {
        Some(r) => (r + 1, true),
        None => (0, false),
    }
}

/// The identifiers of `n` in source order with whether each binds, not entering nested
/// functions, lambdas or classes (their own name counts as a binding here). An explicit
/// stack, not recursion: a generated file nested thousands deep must not overflow it.
pub(crate) fn names<'t>(n: Node<'t>, out: &mut Vec<Node<'t>>) {
    // Children are pushed in reverse so they pop in source order.
    fn push_children<'t>(n: Node<'t>, stack: &mut Vec<Node<'t>>) {
        let mut c = n.walk();
        let kids: Vec<Node<'t>> = n.children(&mut c).collect();
        stack.extend(kids.into_iter().rev());
    }
    let mut stack = Vec::new();
    push_children(n, &mut stack);
    while let Some(k) = stack.pop() {
        if is_scope(k.kind()) {
            if let Some(name) = k.child_by_field_name("name") {
                out.push(name);
            }
            // Defaults and decorators run here, in the enclosing scope.
            if let Some(p) = k.child_by_field_name("parameters") {
                let mut pc = p.walk();
                let values: Vec<Node<'t>> = p.children(&mut pc).filter_map(|d| d.child_by_field_name("value")).collect();
                for v in values.into_iter().rev() {
                    push_children(v, &mut stack);
                }
            }
            continue;
        }
        if k.kind() == "identifier" {
            if !is_member(k) {
                out.push(k);
            }
            continue;
        }
        push_children(k, &mut stack);
    }
}

fn binding_of(n: Node) -> bool {
    is_binding(n) || n.parent().is_some_and(|p| p.kind() == "function_definition" || p.kind() == "class_definition")
}

/// The function or module that `n` belongs to.
pub(crate) fn scope_of(n: Node) -> Node {
    let mut cur = n;
    while let Some(p) = cur.parent() {
        if p.kind() == "function_definition" {
            return p;
        }
        cur = p;
    }
    cur
}

fn rows(n: &Node) -> Range<usize> {
    n.start_position().row..n.end_position().row + 1
}

fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

/// What Extract Method changes, by rows: `rows` become `call` (one line, indented); `def`
/// (indented, lines) goes before row `def_row`, separated by `blank` empty lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MethodPlan {
    pub rows: Range<usize>,
    /// When the selection is one expression: its byte range, replaced by the call instead.
    pub expr: Option<Range<usize>>,
    pub call: String,
    pub def: Vec<String>,
    pub def_row: usize,
    pub blank: usize,
    pub params: Vec<String>,
    pub returns: Vec<String>,
    /// The same code elsewhere, with the call for each place (bytes).
    pub repeats: Vec<Edit>,
}

/// Inside `n` (not in nested scopes) a node of one of `kinds`; loops stop break/continue.
fn contains(n: Node, kinds: &[&str], loops_stop: bool) -> bool {
    let mut stack = vec![n];
    while let Some(n) = stack.pop() {
        let mut c = n.walk();
        for k in n.children(&mut c) {
            if is_scope(k.kind()) || loops_stop && matches!(k.kind(), "for_statement" | "while_statement") {
                continue;
            }
            if kinds.contains(&k.kind()) {
                return true;
            }
            stack.push(k);
        }
    }
    false
}

/// Extract Method on the bytes `sel` (whole statements, or one expression) as `name`.
/// Parameters are the variables read in the selection that the enclosing function set before
/// it; the return value is the variables it sets that are read after it. In a method that
/// uses `self` the result is a method.
pub fn extract_method(tree: &Tree, text: &str, sel: Range<usize>, name: &str) -> Result<MethodPlan, String> {
    let root = tree.root_node();
    let lines: Vec<&str> = text.split('\n').collect();
    // One expression, or the statements of one block covering the selected lines.
    let expr = root.descendant_for_byte_range(sel.start, sel.end).filter(|n| n.byte_range() == sel && EXPRS.contains(&n.kind()) && !is_statement(n.kind()));
    let (stmts, rows_r): (Vec<Node>, Range<usize>) = match expr {
        Some(e) => (vec![e], rows(&e)),
        None => {
            // Byte-wise: an empty selection's `start + 1` may fall inside a character.
            let lines_in = |b: &[u8]| b.iter().filter(|&&c| c == b'\n').count();
            let first = lines_in(&text.as_bytes()[..sel.start.min(text.len())]);
            let upto = &text.as_bytes()[..sel.end.max(sel.start + 1).min(text.len())];
            let last = lines_in(&upto[..upto.iter().rposition(|&c| c != b'\n').map_or(0, |p| p + 1)]);
            let (r, _) = crate::statement_move(tree, first, last.max(first), true).ok_or("Select whole statements or an expression")?;
            let mut v = Vec::new();
            collect_statements(root, &r, &mut v);
            if v.is_empty() {
                return Err("Select whole statements or an expression".into());
            }
            // `def f(): ...` or `if x: y()`: the lines also hold code that is not selected.
            let (s, e) = (v[0].start_byte(), v[v.len() - 1].end_byte());
            let ls = text[..s].rfind('\n').map(|n| n + 1).unwrap_or(0);
            let le = text[e..].find('\n').map(|n| e + n).unwrap_or(text.len());
            let after = text[e..le].trim_start();
            if !text[ls..s].trim().is_empty() || !(after.is_empty() || after.starts_with('#')) {
                return Err("The selected statements share a line with other code".into());
            }
            // The selection is the body of `def f(): ...` and the lines grew to the whole `def`.
            let mut c = root.descendant_for_byte_range(sel.start, sel.start);
            while let Some(p) = c.and_then(|c| c.parent()) {
                let one_line = p.kind() == "block" && p.parent().is_some_and(|h| h.start_position().row == p.start_position().row && h.start_byte() >= s);
                if one_line && sel.start >= p.start_byte() {
                    return Err("The selected statements share a line with other code".into());
                }
                c = Some(p);
            }
            (v, r)
        }
    };
    let (start, end) = (stmts[0].start_byte(), stmts[stmts.len() - 1].end_byte());
    let scope = scope_of(stmts[0]);
    if expr.is_none() {
        if stmts.iter().any(|s| contains(*s, &["yield"], false)) {
            return Err("The selection contains 'yield'".into());
        }
        if stmts.iter().any(|s| contains(*s, &["break_statement", "continue_statement"], true) || matches!(s.kind(), "break_statement" | "continue_statement"))
        {
            return Err("The selection contains 'break' or 'continue' outside a loop".into());
        }
    }
    let returns_in = stmts.iter().any(|s| s.kind() == "return_statement" || contains(*s, &["return_statement"], false));
    // With a `return` inside, the call becomes `return extracted(…)`. That keeps the behaviour
    // when nothing runs after the selection: it is the end of the function's body, or every
    // path through it leaves by `return` or `raise`.
    let body = (scope.kind() == "function_definition").then(|| scope.child_by_field_name("body")).flatten();
    let at_tail = expr.is_none()
        && body
            .is_some_and(|b| stmts[0].parent().is_some_and(|p| p.id() == b.id()) && last_statement(b).is_some_and(|l| l.id() == stmts[stmts.len() - 1].id()));
    let exits = returns_in && (at_tail || stmts.last().is_some_and(|s| always_returns(*s)));
    if returns_in && !exits {
        return Err("The selection returns from the middle and the code after it still runs; select through the end of the function".into());
    }
    let is_async = stmts.iter().any(|s| s.kind() == "await" || contains(*s, &["await"], false));
    // Names: set before the selection in this scope, used inside, used after.
    let mut all = Vec::new();
    names(if scope.kind() == "function_definition" { scope } else { root }, &mut all);
    if scope.kind() == "function_definition" {
        if let Some(p) = scope.child_by_field_name("parameters") {
            let mut ps = Vec::new();
            names(p, &mut ps);
            all.splice(0..0, ps);
        }
    }
    let name_of = |n: &Node| src(*n, text).to_string();
    let before: std::collections::HashSet<String> = all.iter().filter(|n| n.start_byte() < start && binding_of(**n)).map(name_of).collect();
    let mut inside = Vec::new();
    for s in &stmts {
        if s.kind() == "identifier" {
            inside.push(*s);
        } else {
            names(*s, &mut inside);
        }
    }
    // `total += x` reads what it sets.
    let augments = |n: &Node| n.parent().is_some_and(|p| p.kind() == "augmented_assignment");
    let mut params: Vec<String> = Vec::new();
    let mut bound_inside: Vec<String> = Vec::new();
    for n in &inside {
        let s = name_of(n);
        if binding_of(*n) {
            if !bound_inside.contains(&s) {
                if augments(n) && scope.kind() == "function_definition" && before.contains(&s) && !params.contains(&s) {
                    params.push(s.clone());
                }
                bound_inside.push(s);
            }
        } else if !bound_inside.contains(&s) && !params.contains(&s) && (scope.kind() == "function_definition" && before.contains(&s)) {
            params.push(s);
        }
    }
    // The loop around the selection: what stands before it runs after it, too.
    let mut around = None;
    let mut cur = stmts[0];
    while let Some(p) = cur.parent().filter(|p| p.id() != scope.id()) {
        if matches!(p.kind(), "for_statement" | "while_statement") {
            around = Some(p.byte_range());
        }
        cur = p;
    }
    let mut after: std::collections::HashSet<String> = all
        .iter()
        .filter(|n| n.start_byte() >= end || n.start_byte() < start && around.as_ref().is_some_and(|l| l.contains(&n.start_byte())))
        .filter(|n| !binding_of(**n) || augments(n))
        .map(name_of)
        .collect();
    // Functions inside this one (or in the module) see its variables as well.
    if expr.is_none() {
        after.extend(bound_inside.iter().filter(|s| crate::repeats::seen_inside(tree, text, s, start..end)).cloned());
    }
    // After a selection that always returns nothing runs, so nothing needs its variables.
    let returns: Vec<String> = if expr.is_some() || exits { Vec::new() } else { bound_inside.iter().filter(|s| after.contains(*s)).cloned().collect() };
    // A variable that the selection may leave as it was has to come in with its value.
    let kept: Vec<String> = returns.iter().filter(|r| before.contains(*r) && !params.contains(r) && !stmts.iter().any(|s| binds_surely(*s, r, text))).cloned().collect();
    params.extend(kept.iter().cloned());
    // A method using `self` (or `cls`) stays a method.
    let class_method = scope.kind() == "function_definition"
        && scope.parent().is_some_and(|b| b.kind() == "block" && b.parent().is_some_and(|c| c.kind() == "class_definition"));
    let receiver = class_method.then(|| params.first().cloned()).flatten().filter(|p| p == "self" || p == "cls");
    if let Some(r) = &receiver {
        params.retain(|p| p != r);
    }
    let mut sig = receiver.iter().cloned().collect::<Vec<_>>();
    sig.extend(params.iter().cloned());
    let here = lines.get(rows_r.start).map(|l| indent_of(l)).unwrap_or("").to_string();
    let (def_indent, def_row, blank) = if scope.kind() == "function_definition" {
        // After the enclosing function (or method); without `self` a method's class cannot
        // hold it.
        let mut outer = scope;
        while let Some(p) = outer.parent() {
            let leaves_class = class_method && receiver.is_none() && (p.kind() == "class_definition" || p.kind() == "block" && p.parent().is_some_and(|c| c.kind() == "class_definition"));
            if p.kind() != "decorated_definition" && !leaves_class {
                break;
            }
            outer = p;
        }
        let ind = lines.get(outer.start_position().row).map(|l| indent_of(l)).unwrap_or("").to_string();
        let b = if ind.is_empty() { 2 } else { 1 };
        (ind, outer.end_position().row + 1, b)
    } else {
        // Module code: the function must exist before the call runs.
        (String::new(), top_level_row(root, start), 2)
    };
    let repeats = Fragment {
        tree,
        text,
        nodes: &stmts,
        expression: expr.is_some(),
        params: &params,
        kept: &kept,
        set: &bound_inside,
        returns: &returns,
        receiver: receiver.as_deref(),
        exits,
        falls_through: at_tail && !stmts.last().is_some_and(|s| always_returns(*s)),
        def_row,
        name,
        is_async,
    }
    .repeats();
    let mut def = vec![format!("{def_indent}{}def {name}({}):", if is_async { "async " } else { "" }, sig.join(", "))];
    match expr {
        Some(e) => {
            // An expression that spans lines was inside brackets where it stood; after
            // `return` it needs its own.
            let v = src(e, text);
            let bracketed = matches!(
                e.kind(),
                "parenthesized_expression"
                    | "list"
                    | "dictionary"
                    | "set"
                    | "list_comprehension"
                    | "dictionary_comprehension"
                    | "set_comprehension"
                    | "generator_expression"
            );
            // Continuation lines move with the expression into the new body.
            let moved;
            let v = if v.contains('\n') && !multiline_string(e) {
                moved = reindent(v, &here, &format!("{def_indent}    "));
                moved.as_str()
            } else {
                v
            };
            if v.contains('\n') && !bracketed {
                def.push(format!("{def_indent}    return ({v})"));
            } else {
                def.push(format!("{def_indent}    return {v}"));
            }
        }
        None => {
            let own = here.len();
            for l in &lines[rows_r.clone()] {
                if l.trim().is_empty() {
                    def.push(String::new());
                } else {
                    let ws = indent_of(l).len().min(own);
                    def.push(format!("{def_indent}    {}", l.get(ws..).unwrap_or_else(|| l.trim_start())));
                }
            }
            match returns.len() {
                0 => {}
                _ => def.push(format!("{def_indent}    return {}", returns.join(", "))),
            }
        }
    }
    let callee = match &receiver {
        Some(r) => format!("{r}.{name}"),
        None => name.to_string(),
    };
    let call = format!("{}{callee}({})", if is_async { "await " } else { "" }, params.join(", "));
    let call = match (expr, exits, returns.len()) {
        (Some(_), _, _) => call,
        (None, true, _) => format!("{here}return {call}"),
        (None, false, 0) => format!("{here}{call}"),
        (None, false, _) => format!("{here}{} = {call}", returns.join(", ")),
    };
    Ok(MethodPlan { rows: rows_r, expr: expr.map(|e| e.byte_range()), call, def, def_row, blank, params, returns, repeats })
}

/// The last statement of a block, comments aside.
pub(crate) fn last_statement(block: Node) -> Option<Node> {
    (0..block.named_child_count()).rev().filter_map(|i| block.named_child(i as _)).find(|c| c.kind() != "comment")
}

/// Every path through `n` ends in `return` or `raise`.
pub(crate) fn always_returns(n: Node) -> bool {
    let block_returns = |b: Option<Node>| b.and_then(last_statement).is_some_and(always_returns);
    match n.kind() {
        "return_statement" | "raise_statement" => true,
        "block" => block_returns(Some(n)),
        "if_statement" => {
            let mut w = n.walk();
            let alternatives: Vec<Node> = n.children_by_field_name("alternative", &mut w).collect();
            let has_else = alternatives.iter().any(|a| a.kind() == "else_clause");
            has_else
                && block_returns(n.child_by_field_name("consequence"))
                && alternatives.iter().all(|a| block_returns(a.child_by_field_name(if a.kind() == "else_clause" { "body" } else { "consequence" })))
        }
        "with_statement" => block_returns(n.child_by_field_name("body")),
        "try_statement" => {
            let mut w = n.walk();
            let handlers: Vec<Node> = n.named_children(&mut w).filter(|c| c.kind() == "except_clause" || c.kind() == "except_group_clause").collect();
            fn handler_block(h: Node) -> Option<Node> {
                let mut w = h.walk();
                let b = h.named_children(&mut w).filter(|c| c.kind() == "block").last();
                b
            }
            block_returns(n.child_by_field_name("body")) && handlers.iter().all(|h| block_returns(handler_block(*h)))
        }
        _ => false,
    }
}

/// The statements of the block (or module) whose children exactly cover `r`.
fn collect_statements<'t>(n: Node<'t>, r: &Range<usize>, out: &mut Vec<Node<'t>>) {
    let kids: Vec<Node> = (0..n.named_child_count()).filter_map(|i| n.named_child(i as _)).collect();
    let hit: Vec<Node> = kids.iter().filter(|k| rows(k).start >= r.start && rows(k).end <= r.end).cloned().collect();
    if !hit.is_empty() && rows(&hit[0]).start == r.start && rows(hit.last().unwrap()).end == r.end && matches!(n.kind(), "module" | "block") {
        out.extend(hit.into_iter().filter(|k| k.kind() != "comment"));
        return;
    }
    for k in kids {
        if rows(&k).start <= r.start && rows(&k).end >= r.end {
            collect_statements(k, r, out);
            if !out.is_empty() {
                return;
            }
        }
    }
}

/// The row of the top-level statement holding `byte`.
fn top_level_row(root: Node, byte: usize) -> usize {
    (0..root.named_child_count())
        .filter_map(|i| root.named_child(i as _))
        .find(|c| c.start_byte() <= byte && byte <= c.end_byte())
        .map(|c| c.start_position().row)
        .unwrap_or(0)
}

/// Parentheses for `value` (a node's text) where `at` stands.
fn wrap(value: &str, kind: &str, at: Node) -> String {
    let free = at.parent().is_some_and(|p| {
        matches!(p.kind(), "argument_list" | "expression_statement" | "return_statement" | "keyword_argument" | "list" | "set" | "pair" | "assignment")
    });
    // `a, b` is a tuple only on its own; `1.real` would read as a float; `{{` in an f-string
    // is an escaped brace.
    let integer_object = kind == "integer" && at.parent().is_some_and(|p| p.kind() == "attribute");
    let braces = value.starts_with('{') && {
        // The value would open the `{}` of an f-string: `{d[k]}` with d = {...}.
        let mut c = at;
        loop {
            match c.parent() {
                Some(p) if p.kind() == "interpolation" => break true,
                Some(p) if p.start_byte() == at.start_byte() => c = p,
                _ => break false,
            }
        }
    };
    if kind == "expression_list" || integer_object || braces {
        format!("({value})")
    } else if ATOMS.contains(&kind) || free {
        value.to_string()
    } else {
        format!("({value})")
    }
}

/// Whether `value` can go into an f-string's `{}` where `at` stands: before Python 3.12 the
/// expression of a single-quoted f-string has no line breaks, backslashes or its own quote.
fn fits_fstring(value: &str, at: Node, text: &str) -> bool {
    let mut cur = at;
    while let Some(p) = cur.parent() {
        if p.kind() == "interpolation" {
            let Some(string) = p.parent() else { return true };
            let start = string.child(0).map(|s| src(s, text)).unwrap_or("");
            let Some(quote) = start.chars().last() else { return true };
            let triple = start.ends_with(&quote.to_string().repeat(3));
            return triple || !(value.contains('\n') || value.contains('\\') || value.contains(quote));
        }
        if is_statement(p.kind()) {
            return true;
        }
        cur = p;
    }
    true
}

/// The value read here is changed in place: `x[k] = v`, `x.a += 1`, `del x[k]`. Inlining
/// would change a fresh copy of the value each time instead.
fn changed_in_place(u: Node) -> bool {
    let mut cur = u;
    while let Some(p) = cur.parent() {
        let object = match p.kind() {
            "subscript" => p.child_by_field_name("value"),
            "attribute" => p.child_by_field_name("object"),
            _ => None,
        };
        if object.is_none_or(|o| o.id() != cur.id()) {
            return false;
        }
        cur = p;
        let Some(g) = cur.parent() else { return false };
        let mut target = g;
        let mut inner = cur;
        while matches!(target.kind(), "pattern_list" | "tuple_pattern" | "list_pattern" | "expression_list" | "tuple") {
            inner = target;
            match target.parent() {
                Some(t) => target = t,
                None => return false,
            }
        }
        let left = target.child_by_field_name("left").is_some_and(|l| l.id() == inner.id());
        if matches!(target.kind(), "assignment" | "augmented_assignment" | "for_statement") && left || target.kind() == "delete_statement" {
            return true;
        }
    }
    false
}

/// What to delete for the statement `r`: its whole lines when it has them to itself, or the
/// statement and its `;` when it shares a line; None when it shares one some other way
/// (`if x: a = 1`).
fn statement_span(text: &str, r: Range<usize>) -> Option<Range<usize>> {
    let ls = text[..r.start].rfind('\n').map(|n| n + 1).unwrap_or(0);
    let le = text[r.end..].find('\n').map(|n| r.end + n).unwrap_or(text.len());
    let (before, after) = (&text[ls..r.start], &text[r.end..le]);
    let after_t = after.trim_start();
    if before.trim().is_empty() && (after_t.is_empty() || after_t.starts_with('#')) {
        return Some(line_span(text, r));
    }
    if let Some(rest) = after_t.strip_prefix(';') {
        return Some(r.start..le - rest.trim_start().len());
    }
    let b = before.trim_end();
    if b.ends_with(';') {
        return Some(ls + b.len() - 1..r.end);
    }
    None
}

fn overlapping(edits: &[Edit]) -> bool {
    let mut r: Vec<&Range<usize>> = edits.iter().map(|e| &e.0).collect();
    r.sort_by_key(|r| (r.start, r.end));
    r.windows(2).any(|w| w[0].end > w[1].start)
}

/// Inline (Ctrl+Alt+N) at `byte`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inline {
    /// A variable set once: its uses get the value and the assignment goes.
    Variable { name: String, edits: Vec<Edit>, uses: usize },
    /// A function: every call (and the `def`), or only `this`.
    Function { name: String, all: Option<Vec<Edit>>, this: Option<Vec<Edit>>, calls: usize },
}

pub fn inline_at(tree: &Tree, text: &str, byte: usize) -> Result<Inline, String> {
    let leaf = leaf_at(tree, byte).filter(|n| n.kind() == "identifier").ok_or("Put the caret on a variable or function name")?;
    let refs = crate::name_refs_of(crate::Lang::Python, tree, text, leaf.start_byte()).ok_or("Put the caret on a variable or function name")?;
    let root = tree.root_node();
    let nodes: Vec<Node> = refs.ranges.iter().filter_map(|r| root.descendant_for_byte_range(r.start, r.end)).collect();
    // A function: one of the bindings is a `def`.
    if let Some(def) =
        nodes.iter().find_map(|n| n.parent().filter(|p| p.kind() == "function_definition" && p.child_by_field_name("name").is_some_and(|x| x.id() == n.id())))
    {
        return inline_function(def, &nodes, leaf, text, refs.name);
    }
    let binds: Vec<&Node> = nodes.iter().filter(|n| binding_of(**n)).collect();
    let [b] = binds[..] else { return Err(format!("Variable '{}' is assigned more than once", refs.name)) };
    let assign = b
        .parent()
        .filter(|p| p.kind() == "assignment" && p.child_by_field_name("left").is_some_and(|l| l.id() == b.id()))
        .ok_or("Only a variable set by a simple assignment can be inlined")?;
    let value = assign.child_by_field_name("right").ok_or("The variable has no value")?;
    if nodes.iter().any(|n| n.parent().is_some_and(|p| matches!(p.kind(), "global_statement" | "nonlocal_statement"))) {
        return Err(format!("'{}' is declared global or nonlocal in a function", refs.name));
    }
    if value.kind() == "assignment" {
        return Err(format!("'{}' is set in a chained assignment", refs.name));
    }
    if value.kind() == "yield" || contains(value, &["yield"], false) {
        return Err(format!("The value of '{}' comes from 'yield'", refs.name));
    }
    let stmt = assign.parent().filter(|s| s.kind() == "expression_statement").ok_or("Only a variable set by a simple assignment can be inlined")?;
    let uses: Vec<&Node> = nodes.iter().filter(|n| !binding_of(**n)).collect();
    if uses.is_empty() {
        return Err(format!("Variable '{}' is never used", refs.name));
    }
    if uses.iter().any(|u| u.start_byte() < stmt.start_byte()) {
        return Err(format!("Variable '{}' is used before it is set", refs.name));
    }
    if uses.iter().any(|u| stmt.start_byte() <= u.start_byte() && u.end_byte() <= stmt.end_byte() && !(value.start_byte() <= u.start_byte())) {
        return Err(format!("'{}' is used in its own assignment", refs.name));
    }
    // `case X.A:` takes a dotted name, not an expression.
    if uses.iter().any(|u| u.parent().is_some_and(|p| p.kind() == "dotted_name" && p.parent().is_some_and(|g| g.kind().ends_with("_pattern")))) {
        return Err(format!("'{}' is used in a case pattern", refs.name));
    }
    if uses.iter().any(|u| value.start_byte() <= u.start_byte() && u.end_byte() <= value.end_byte()) {
        return Err(format!("The value of '{}' uses '{}' itself", refs.name, refs.name));
    }
    if uses.iter().any(|u| changed_in_place(**u)) {
        return Err(format!("'{}' is changed in place after it is set", refs.name));
    }
    let v = src(value, text);
    if uses.iter().any(|u| !fits_fstring(v, **u, text)) {
        return Err(format!("The value of '{}' cannot go into an f-string here", refs.name));
    }
    // `X = dict[K, V]` used as `X[T]`: the arguments would land on the alias' own.
    let generic = |u: &Node| {
        u.parent().is_some_and(|p| p.kind() == "generic_type" || p.kind() == "subscript" && p.child_by_field_name("value").is_some_and(|x| x.id() == u.id()))
    };
    if matches!(value.kind(), "subscript" | "generic_type") && uses.iter().any(|u| generic(u)) {
        return Err(format!("'{}' is a generic alias used with type arguments", refs.name));
    }
    let span = statement_span(text, stmt.byte_range()).ok_or_else(|| format!("The assignment to '{}' shares its line with other code", refs.name))?;
    let line_indent = |b: usize| indent_of(&text[text[..b].rfind('\n').map_or(0, |n| n + 1)..]).to_string();
    let from = line_indent(value.start_byte());
    // A multi-line string keeps its lines as they are.
    let strings = multiline_string(value);
    let mut edits: Vec<Edit> = uses
        .iter()
        .map(|u| {
            let to = line_indent(u.start_byte());
            let v = if strings || to == from { v.to_string() } else { reindent(v, &from, &to) };
            (u.byte_range(), wrap(&v, value.kind(), **u))
        })
        .collect();
    edits.push((span, String::new()));
    Ok(Inline::Variable { name: refs.name, edits, uses: uses.len() })
}

/// `n` holds a string over several lines, whose lines must not be re-indented.
fn multiline_string(n: Node) -> bool {
    let mut st = vec![n];
    while let Some(k) = st.pop() {
        if k.kind() == "string" && k.start_position().row != k.end_position().row {
            return true;
        }
        let mut c = k.walk();
        st.extend(k.children(&mut c));
    }
    false
}

/// The backslash line continuations inside `n` (each with its line break).
fn continuations(n: Node) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut stack = vec![n];
    while let Some(k) = stack.pop() {
        if k.kind() == "line_continuation" {
            out.push(k.byte_range());
            continue;
        }
        let mut c = k.walk();
        stack.extend(k.children(&mut c));
    }
    out
}

/// The lines of `v` after its first, moved from the indentation `from` to `to`.
fn reindent(v: &str, from: &str, to: &str) -> String {
    let mut out = String::new();
    for (i, line) in v.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
            if let Some(rest) = line.strip_prefix(from) {
                out.push_str(to);
                out.push_str(rest);
                continue;
            }
        }
        out.push_str(line);
    }
    out
}

/// Whole lines of `r` with the line break after them.
fn line_span(text: &str, r: Range<usize>) -> Range<usize> {
    let s = text[..r.start].rfind('\n').map(|n| n + 1).unwrap_or(0);
    let e = text[r.end..].find('\n').map(|n| r.end + n + 1).unwrap_or(text.len());
    s..e
}

fn inline_function(def: Node, nodes: &[Node], at: Node, text: &str, name: String) -> Result<Inline, String> {
    if def.parent().is_some_and(|p| p.kind() == "decorated_definition") {
        return Err("A decorated function cannot be inlined".into());
    }
    let body = def.child_by_field_name("body").ok_or("No body")?;
    let stmts: Vec<Node> = (0..body.named_child_count()).filter_map(|i| body.named_child(i as _)).filter(|s| s.kind() != "comment").collect();
    let docstring = |s: &Node| s.kind() == "expression_statement" && s.named_child(0).is_some_and(|x| x.kind() == "string");
    let stmts: Vec<Node> = match &stmts[..] {
        [d, rest @ ..] if docstring(d) && !rest.is_empty() => rest.to_vec(),
        _ => stmts,
    };
    let single = match &stmts[..] {
        [r] if r.kind() == "return_statement" => r.named_child(0),
        _ => None,
    };
    // Parameters: plain names with optional defaults.
    let mut params: Vec<(String, Option<String>)> = Vec::new();
    if let Some(ps) = def.child_by_field_name("parameters") {
        for i in 0..ps.named_child_count() {
            let Some(p) = ps.named_child(i as _) else { continue };
            match p.kind() {
                "identifier" => params.push((src(p, text).into(), None)),
                "typed_parameter" => params.push((p.named_child(0).map(|x| src(x, text)).unwrap_or("").into(), None)),
                "default_parameter" | "typed_default_parameter" => params.push((
                    p.child_by_field_name("name").map(|x| src(x, text)).unwrap_or("").into(),
                    p.child_by_field_name("value").map(|x| src(x, text).to_string()),
                )),
                _ => return Err(format!("Function '{name}' takes *args, **kwargs or special parameters")),
            }
        }
    }
    let Some(value) = single else { return inline_statements(def, &stmts, &params, nodes, at, text, name) };
    // Identifiers of the returned value that name a parameter.
    let mut ids = Vec::new();
    names(value, &mut ids);
    if value.kind() == "identifier" {
        ids.push(value);
    }
    let substitute = |call: Node| -> Option<String> {
        let args = call.child_by_field_name("arguments")?;
        let mut given: Vec<Option<(String, &str)>> = vec![None; params.len()];
        let mut pos = 0;
        for i in 0..args.named_child_count() {
            let a = args.named_child(i as _)?;
            match a.kind() {
                "keyword_argument" => {
                    let k = src(a.child_by_field_name("name")?, text);
                    let v = a.child_by_field_name("value")?;
                    let idx = params.iter().position(|(p, _)| p == k)?;
                    given[idx] = Some((src(v, text).into(), v.kind()));
                }
                "list_splat" | "dictionary_splat" => return None,
                "comment" => {}
                _ => {
                    *given.get_mut(pos)? = Some((src(a, text).into(), a.kind()));
                    pos += 1;
                }
            }
        }
        let mut out = src(value, text).to_string();
        let base = value.start_byte();
        let mut reps: Vec<(Range<usize>, String)> = Vec::new();
        for id in &ids {
            let Some(i) = params.iter().position(|(p, _)| p == src(*id, text)) else { continue };
            let (v, kind) = match &given[i] {
                Some((v, k)) => (v.clone(), *k),
                None => (params[i].1.clone()?, "parenthesized_expression"),
            };
            let dot = kind == "integer" && id.parent().is_some_and(|p| p.kind() == "attribute");
            reps.push((id.start_byte() - base..id.end_byte() - base, if ATOMS.contains(&kind) && !dot { v } else { format!("({v})") }));
        }
        // `a and \` + line break: inside the parentheses it gets, the break alone will do.
        let breaks = continuations(value);
        for r in &breaks {
            reps.push((r.start - base..r.end - base, "\n".into()));
        }
        reps.sort_by_key(|r| std::cmp::Reverse(r.0.start));
        for (r, v) in reps {
            out.replace_range(r, &v);
        }
        // Continuation lines take the indentation of the call.
        let line_indent = |b: usize| indent_of(&text[text[..b].rfind('\n').map_or(0, |n| n + 1)..]).to_string();
        let out = if out.contains('\n') && !multiline_string(value) {
            reindent(&out, &line_indent(value.start_byte()), &line_indent(call.start_byte()))
        } else {
            out
        };
        let out = if breaks.is_empty() { wrap(&out, value.kind(), call) } else { format!("({out})") };
        fits_fstring(&out, call, text).then_some(out)
    };
    let uses: Vec<&Node> = nodes.iter().filter(|n| n.id() != def.child_by_field_name("name").map(|x| x.id()).unwrap_or(0)).collect();
    let calls: Vec<Node> = uses.iter().filter_map(|n| call_of(n)).collect();
    let this = call_of(&at).and_then(|c| Some(vec![(c.byte_range(), substitute(c)?)]));
    let all = (calls.len() == uses.len() && !calls.is_empty())
        .then(|| {
            let mut e: Vec<Edit> = calls.iter().map(|c| Some((c.byte_range(), substitute(*c)?))).collect::<Option<Vec<_>>>()?;
            // The `def` and the blank lines after it.
            let span = line_span(text, def.byte_range());
            let tail = text[span.end..].len() - text[span.end..].trim_start_matches('\n').len();
            e.push((span.start..span.end + tail, String::new()));
            // `f(f(x))`: one call inside another's arguments.
            (!overlapping(&e)).then_some(e)
        })
        .flatten();
    if all.is_none() && this.is_none() {
        return Err(format!("Function '{name}' is used other than in plain calls"));
    }
    Ok(Inline::Function { name, all, this, calls: calls.len() })
}

fn call_of<'t>(n: &Node<'t>) -> Option<Node<'t>> {
    n.parent().filter(|p| p.kind() == "call" && p.child_by_field_name("function").is_some_and(|f| f.id() == n.id()))
}

/// The call's arguments matched to `params` (text and kind), defaults filling the rest; None
/// when they cannot be matched (`*args`, unknown keyword, too many, a missing argument).
fn arguments_of(call: Node, params: &[(String, Option<String>)], text: &str) -> Option<Vec<(String, &'static str)>> {
    let args = call.child_by_field_name("arguments")?;
    let mut given: Vec<Option<(String, &'static str)>> = vec![None; params.len()];
    let kind_of = |n: Node| -> &'static str { EXPRS.iter().find(|k| **k == n.kind()).copied().unwrap_or("parenthesized_expression") };
    let mut pos = 0;
    for i in 0..args.named_child_count() {
        let a = args.named_child(i as _)?;
        match a.kind() {
            "keyword_argument" => {
                let k = src(a.child_by_field_name("name")?, text);
                let v = a.child_by_field_name("value")?;
                let idx = params.iter().position(|(p, _)| p == k)?;
                given[idx] = Some((src(v, text).into(), kind_of(v)));
            }
            "list_splat" | "dictionary_splat" => return None,
            "comment" => {}
            _ => {
                *given.get_mut(pos)? = Some((src(a, text).into(), kind_of(a)));
                pos += 1;
            }
        }
    }
    given.into_iter().zip(params).map(|(g, (_, d))| g.or_else(|| d.clone().map(|d| (d, "parenthesized_expression")))).collect()
}

/// Inline Function for a body of several statements: a call that is a statement of its own
/// (`f(x)`, `y = f(x)`, `return f(x)`) becomes the body, its final `return` turned into the
/// value. Arguments that are names or literals replace the parameters; others are assigned
/// to them first. Refused when the body returns early, yields, or binds a name the caller
/// already uses.
fn inline_statements(
    def: Node,
    stmts: &[Node],
    params: &[(String, Option<String>)],
    nodes: &[Node],
    at: Node,
    text: &str,
    name: String,
) -> Result<Inline, String> {
    let (last, init) = stmts.split_last().ok_or(format!("Function '{name}' has no body"))?;
    if stmts.iter().any(|s| contains(*s, &["yield"], false)) {
        return Err(format!("Function '{name}' is a generator"));
    }
    if stmts.iter().any(|s| matches!(s.kind(), "global_statement" | "nonlocal_statement") || contains(*s, &["global_statement", "nonlocal_statement"], false)) {
        return Err(format!("Function '{name}' uses 'global' or 'nonlocal'"));
    }
    let early = init.iter().any(|s| s.kind() == "return_statement" || contains(*s, &["return_statement"], false))
        || last.kind() != "return_statement" && contains(*last, &["return_statement"], false);
    if early {
        return Err(format!("Function '{name}' returns from the middle"));
    }
    let (ret, body_end) = match last.kind() {
        "return_statement" => (Some(last.named_child(0)), init.last().map(|s| s.end_byte())),
        _ => (None, Some(last.end_byte())),
    };
    let value = ret.flatten();
    let span_start = text[..stmts[0].start_byte()].rfind('\n').map_or(0, |i| i + 1);
    let base = indent_of(&text[span_start..]).len();
    // Identifiers of the body, outside nested scopes; what it binds.
    let mut ids = Vec::new();
    for s in stmts {
        names(*s, &mut ids);
    }
    let bound: Vec<String> = ids.iter().filter(|n| binding_of(**n)).map(|n| src(*n, text).to_string()).collect();
    let nested = stmts.iter().any(|s| contains(*s, &["function_definition", "class_definition", "lambda"], false));
    let simple = |k: &str| matches!(k, "identifier" | "integer" | "float" | "string" | "true" | "false" | "none");
    let site = |call: Node| -> Result<Edit, String> {
        let line = |n: Node| text[..n.start_byte()].matches('\n').count() + 1;
        if call.start_byte() >= def.start_byte() && call.end_byte() <= def.end_byte() {
            return Err(format!("line {}: a call inside '{name}' itself", line(call)));
        }
        let parent = call.parent().ok_or("no statement")?;
        let (stmt, shape) = match parent.kind() {
            "expression_statement" if parent.named_child_count() == 1 => (parent, 0),
            "return_statement" => (parent, 2),
            "assignment" if parent.child_by_field_name("right").is_some_and(|r| r.id() == call.id()) && parent.child_by_field_name("type").is_none() => (
                parent
                    .parent()
                    .filter(|p| p.kind() == "expression_statement" && p.named_child_count() == 1)
                    .ok_or(format!("line {}: not a statement of its own", line(call)))?,
                1,
            ),
            _ => return Err(format!("line {}: the call is part of an expression", line(call))),
        };
        let ls = text[..stmt.start_byte()].rfind('\n').map_or(0, |i| i + 1);
        let le = text[stmt.end_byte()..].find('\n').map_or(text.len(), |i| stmt.end_byte() + i);
        if !text[ls..stmt.start_byte()].trim().is_empty() || !text[stmt.end_byte()..le].trim().is_empty() {
            return Err(format!("line {}: share the line with other code", line(call)));
        }
        let indent = &text[ls..stmt.start_byte()];
        let args = arguments_of(call, params, text).ok_or(format!("line {}: the arguments do not match the parameters", line(call)))?;
        // Re-indenting the body would change the lines of a multi-line string argument.
        if args.iter().any(|(v, _)| v.contains('\n')) {
            return Err(format!("line {}: an argument spans several lines", line(call)));
        }
        // Parameters replaced in place, and those assigned first.
        let mut reps: Vec<(Range<usize>, String)> = Vec::new();
        let mut prelude = Vec::new();
        for ((p, _), (v, kind)) in params.iter().zip(&args) {
            if v == p {
                continue;
            }
            if simple(kind) && !bound.contains(p) && !nested {
                // `1.real` would read as a float.
                let dot = |n: &Node| *kind == "integer" && n.parent().is_some_and(|x| x.kind() == "attribute");
                reps.extend(ids.iter().filter(|n| src(**n, text) == p).map(|n| (n.byte_range(), if dot(n) { format!("({v})") } else { v.clone() })));
            } else {
                prelude.push((p.clone(), v.clone()));
            }
        }
        // Names the inlined code binds must be new in the caller's scope.
        let mut used = Vec::new();
        let scope = scope_of(stmt);
        names(scope, &mut used);
        let mine = |n: &Node| n.start_byte() >= stmt.start_byte() && n.end_byte() <= stmt.end_byte();
        let target: Vec<String> = match shape {
            1 => {
                let mut t = Vec::new();
                if let Some(l) = parent.child_by_field_name("left") {
                    names(l, &mut t);
                    if l.kind() == "identifier" {
                        t.push(l);
                    }
                }
                t.iter().map(|n| src(*n, text).to_string()).collect()
            }
            _ => Vec::new(),
        };
        for b in bound.iter().chain(prelude.iter().map(|(p, _)| p)) {
            if target.contains(b) {
                continue;
            }
            if let Some(n) = used.iter().find(|n| !mine(n) && src(**n, text) == b) {
                return Err(format!("line {}: '{b}' is already used there (line {})", line(call), line(*n)));
            }
        }
        let subst = |r: Range<usize>| -> String {
            let mut out = text[r.clone()].to_string();
            let mut mine: Vec<&(Range<usize>, String)> = reps.iter().filter(|(x, _)| x.start >= r.start && x.end <= r.end).collect();
            mine.sort_by_key(|(x, _)| std::cmp::Reverse(x.start));
            for (x, v) in mine {
                out.replace_range(x.start - r.start..x.end - r.start, v);
            }
            out
        };
        let mut lines: Vec<String> = prelude.iter().map(|(p, v)| format!("{indent}{p} = {v}")).collect();
        if let Some(end) = body_end {
            for l in subst(span_start..end).split('\n') {
                if l.trim().is_empty() {
                    lines.push(String::new());
                } else {
                    let ws = indent_of(l).len().min(base);
                    lines.push(format!("{indent}{}", &l[ws..]));
                }
            }
        }
        let v = value.map(|v| subst(v.byte_range()));
        match (shape, v) {
            (0, Some(v)) if !simple(value.map_or("", |n| n.kind())) => lines.push(format!("{indent}{v}")),
            (0, _) => {}
            (1, v) => lines.push(format!("{indent}{} = {}", src(parent.child_by_field_name("left").ok_or("no target")?, text), v.unwrap_or("None".into()))),
            (_, Some(v)) => lines.push(format!("{indent}return {v}")),
            (_, None) => lines.push(format!("{indent}return")),
        }
        if lines.is_empty() {
            lines.push(format!("{indent}pass"));
        }
        Ok((ls..le, lines.join("\n")))
    };
    let def_name = def.child_by_field_name("name").map(|x| x.id()).unwrap_or(0);
    let uses: Vec<&Node> = nodes.iter().filter(|n| n.id() != def_name).collect();
    let calls: Vec<Node> = uses.iter().filter_map(|n| call_of(n)).collect();
    let this = call_of(&at).map(|c| site(c).map(|e| vec![e]));
    let all = if calls.len() == uses.len() && !calls.is_empty() {
        let mut e: Vec<Edit> = Vec::new();
        let mut err = None;
        for c in &calls {
            match site(*c) {
                Ok(x) => e.push(x),
                Err(x) => {
                    err.get_or_insert(x);
                }
            }
        }
        match err {
            None => {
                let span = line_span(text, def.byte_range());
                let tail = text[span.end..].len() - text[span.end..].trim_start_matches('\n').len();
                e.push((span.start..span.end + tail, String::new()));
                Ok(e)
            }
            Some(x) => Err(x),
        }
    } else {
        Err(format!("Function '{name}' is used other than in plain calls"))
    };
    match (all, this) {
        (Err(a), None | Some(Err(_))) => Err(format!("Cannot inline '{name}': {a}")),
        (all, this) => Ok(Inline::Function { name, all: all.ok(), this: this.and_then(Result::ok), calls: calls.len() }),
    }
}

/// Whole-word occurrences of `name` in comments and strings (Rename's "Search in comments and
/// strings"), as byte ranges in text order.
pub fn text_occurrences(tree: &Tree, text: &str, name: &str) -> Vec<Range<usize>> {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        if matches!(n.kind(), "comment" | "string_content") {
            let (base, s) = (n.start_byte(), src(n, text));
            for (i, _) in s.match_indices(name) {
                let before = s[..i].chars().next_back().is_some_and(ident);
                let after = s[i + name.len()..].chars().next().is_some_and(ident);
                if !before && !after {
                    out.push(base + i..base + i + name.len());
                }
            }
            continue;
        }
        let mut c = n.walk();
        stack.extend(n.children(&mut c));
    }
    out.sort_by_key(|r| r.start);
    out
}

#[cfg(test)]
mod tests {
    /// Generated code nested thousands deep: an error or a plan, never a stack overflow.
    #[test]
    fn extract_survives_deep_nesting() {
        let n = 20_000;
        let src = format!("x = {}1{}\n", "(".repeat(n), ")".repeat(n));
        let t = crate::parse_full(crate::Lang::Python, &src, None).unwrap();
        let big = std::thread::Builder::new().stack_size(1 << 20);
        let h = big
            .spawn(move || {
                let _ = extract_method(&t, &src, 0..src.len() - 1, "m");
            })
            .unwrap();
        assert!(h.join().is_ok());
    }

    #[test]
    fn extract_with_an_empty_selection_before_a_wide_char() {
        let src = "def f():\n    a = '\u{44f}'\n";
        let t = crate::parse_full(crate::Lang::Python, src, None).unwrap();
        let at = src.find('\u{44f}').unwrap();
        let _ = extract_method(&t, src, at..at, "m");
    }

    use super::*;

    fn tree(s: &str) -> Tree {
        crate::parse_full(crate::Lang::Python, s, None).unwrap()
    }

    fn apply(text: &str, mut edits: Vec<Edit>) -> String {
        edits.sort_by_key(|e| std::cmp::Reverse(e.0.start));
        let mut s = text.to_string();
        for (r, v) in edits {
            s.replace_range(r, &v);
        }
        s
    }

    #[test]
    fn expressions_around_the_caret() {
        let s = "total = price(a + b) * 2\n";
        let e: Vec<&str> = expressions_at(&tree(s), s, s.find("a +").unwrap()).into_iter().map(|r| &s[r]).collect();
        assert_eq!(e, ["a", "a + b", "price(a + b)", "price(a + b) * 2"]);
        let s = "import os\nimport sys\n\nX = 1\n";
        assert_eq!(constant_row(&tree(s)), (2, true));
    }

    #[test]
    fn extract_method_params_and_returns() {
        let s = "def f(a, b):\n    c = a + 1\n    d = c * b\n    print(d)\n    return d\n";
        let sel = s.find("c = a").unwrap()..s.find("    print").unwrap();
        let p = extract_method(&tree(s), s, sel, "calc").unwrap();
        assert_eq!((p.params.clone(), p.returns.clone(), p.rows.clone()), (vec!["a".to_string(), "b".to_string()], vec!["d".to_string()], 1..3));
        assert_eq!(p.call, "    d = calc(a, b)");
        assert_eq!(p.def, ["def calc(a, b):", "    c = a + 1", "    d = c * b", "    return d"]);
        assert_eq!((p.def_row, p.blank), (5, 2));
        // In a method that uses self: a method, called through self.
        let s = "class A:\n    def f(self, x):\n        y = self.k + x\n        return y\n";
        let sel = s.find("self.k + x").unwrap()..s.find(" + x").unwrap() + 4;
        let p = extract_method(&tree(s), s, sel, "part").unwrap();
        assert_eq!((p.call.as_str(), p.def[0].as_str(), p.def[1].as_str()), ("self.part(x)", "    def part(self, x):", "        return self.k + x"));
    }

    #[test]
    fn extract_method_with_several_exits() {
        // Through the end of the function: early returns become `return extracted(…)`.
        let s = "def f(a):\n    b = a * 2\n    if b > 10:\n        return 'big'\n    log(b)\n    return 'small'\n";
        let sel = s.find("if b").unwrap() - 4..s.len();
        let p = extract_method(&tree(s), s, sel, "size").unwrap();
        assert_eq!(p.call, "    return size(b)");
        assert_eq!(p.def, ["def size(b):", "    if b > 10:", "        return 'big'", "    log(b)", "    return 'small'"]);
        // The tail without a final return: falling off the end stays falling off the end.
        let s = "def f(a):\n    if a:\n        return 1\n    print(a)\n";
        let sel = s.find("if a").unwrap() - 4..s.len();
        assert_eq!(extract_method(&tree(s), s, sel, "m").unwrap().call, "    return m(a)");
        // Not the tail, but every branch returns or raises.
        let s = "def f(a):\n    for x in a:\n        if x:\n            return x\n        else:\n            raise ValueError(x)\n    return None\n";
        let sel = s.find("if x").unwrap() - 8..s.find("    return None").unwrap();
        assert_eq!(extract_method(&tree(s), s, sel, "m").unwrap().call, "        return m(x)");
        // A return in the middle with code running after: refused.
        let s = "def f(a):\n    if a:\n        return 1\n    b = 2\n    return b + a\n";
        let sel = s.find("if a").unwrap() - 4..s.find("    return b").unwrap();
        assert!(extract_method(&tree(s), s, sel, "m").unwrap_err().contains("code after it"));
    }

    #[test]
    fn inline_variable_and_function() {
        let s = "def f(a):\n    t = a + 1\n    return t * t\n";
        let Ok(Inline::Variable { edits, uses, .. }) = inline_at(&tree(s), s, s.find("t =").unwrap()) else { panic!() };
        assert_eq!((uses, apply(s, edits).as_str()), (2, "def f(a):\n    return (a + 1) * (a + 1)\n"));
        let s = "def sq(x, k=2):\n    return x ** k\n\n\nprint(sq(a + 1), sq(3, k=4))\n";
        let Ok(Inline::Function { all: Some(all), calls, .. }) = inline_at(&tree(s), s, 4) else { panic!() };
        assert_eq!((calls, apply(s, all).as_str()), (2, "print((a + 1) ** 2, 3 ** 4)\n"));
    }

    #[test]
    fn inline_variable_corner_cases() {
        let ok = |s: &str, at: &str| match inline_at(&tree(s), s, s.find(at).unwrap()) {
            Ok(Inline::Variable { edits, .. }) => apply(s, edits),
            other => panic!("{other:?}"),
        };
        let err = |s: &str, at: &str| match inline_at(&tree(s), s, s.find(at).unwrap()) {
            Err(e) => e,
            other => panic!("{other:?}"),
        };
        // A value that is changed in place, or comes from `yield`, stays a variable.
        assert!(err("def f():\n    m = {}\n    m['a'] = 1\n    return m\n", "m =").contains("changed in place"));
        assert!(err("def f():\n    m = []\n    del m[0]\n    return m\n", "m =").contains("changed in place"));
        assert!(err("def f():\n    r = yield\n    return r\n", "r =").contains("'yield'"));
        // f-strings: a leading brace gets parentheses; a quote of the f-string cannot go in.
        assert_eq!(ok("def f(k):\n    d = {1: 2}\n    return f'{d[k]}'\n", "d ="), "def f(k):\n    return f'{({1: 2})[k]}'\n");
        assert!(err("def f(k):\n    d = {\"a\": 1}\n    return f\"{d[k]}\"\n", "d =").contains("f-string"));
        // A tuple keeps its parentheses; an integer before a dot gets them.
        assert_eq!(ok("def f():\n    t = 1, 2\n    g(t, 3)\n", "t ="), "def f():\n    g((1, 2), 3)\n");
        assert_eq!(ok("def f():\n    n = 1\n    return n.real\n", "n ="), "def f():\n    return (1).real\n");
        // A statement that shares its line.
        assert_eq!(ok("x = 1; print(x)\n", "x ="), "print(1)\n");
        assert!(err("if c: x = 1\nprint(x)\n", "x =").contains("shares its line"));
        // `case P as x` and `case x` bind x.
        assert!(err("x = 1\nmatch v:\n    case str() as x:\n        print(x)\n", "x =").contains("more than once"));
        assert!(err("x = 1\nmatch v:\n    case [x]:\n        print(x)\n", "x =").contains("more than once"));
        // A multi-line value takes the indentation of where it goes; a generic alias with
        // its own type arguments stays.
        assert_eq!(
            ok("def f(c):\n    v = (\n        a\n        if c\n        else b\n    )\n    for _ in c:\n        yield v\n", "v ="),
            "def f(c):\n    for _ in c:\n        yield (\n            a\n            if c\n            else b\n        )\n"
        );
        assert!(err("P = dict[str, T]\ndef f(x: P[int]): pass\n", "P =").contains("generic alias"));
        assert!(err("class D:\n    C: C = field()\n    print(C)\n", "C:").contains("own assignment"));
        assert!(err("X = E()\nmatch v:\n    case X.A:\n        pass\n", "X =").contains("case pattern"));
        // Inline Function: a call inside another call's arguments is not inlined everywhere.
        let s = "def g(x):\n    return x + 1\n\n\nprint(g(g(2)))\n";
        assert!(!matches!(inline_at(&tree(s), s, 4), Ok(Inline::Function { all: Some(_), .. })));
        // Extract Method: the body of a one-line `def` shares its line with the header.
        let s = "def f(self): pass\n";
        assert!(extract_method(&tree(s), s, s.find("pass").unwrap()..s.len() - 1, "g").is_err());
    }

    #[test]
    fn inline_a_function_of_several_statements() {
        let s = "def area(w, h):\n    \"\"\"Area.\"\"\"\n    s = w * h\n    log(s)\n    return s\n\n\ndef main(n):\n    a = area(n, 2)\n    print(a)\n    return area(n + 1, 3)\n";
        let Ok(Inline::Function { all: Some(all), calls, .. }) = inline_at(&tree(s), s, 4) else { panic!() };
        assert_eq!(calls, 2);
        assert_eq!(apply(s, all), "def main(n):\n    s = n * 2\n    log(s)\n    a = s\n    print(a)\n    w = n + 1\n    s = w * 3\n    log(s)\n    return s\n");
        // A call as a statement drops a plain returned value; no return at all works too.
        let s = "def hello(name):\n    msg = 'hi ' + name\n    print(msg)\n\n\nhello('bob')\n";
        let Ok(Inline::Function { all: Some(all), .. }) = inline_at(&tree(s), s, 4) else { panic!() };
        assert_eq!(apply(s, all), "msg = 'hi ' + 'bob'\nprint(msg)\n");
        // A clash with a name the caller already uses, a call inside an expression, an early return.
        let s = "def f(x):\n    t = x + 1\n    return t * 2\n\n\ndef g():\n    t = 5\n    f(t)\n";
        assert!(matches!(inline_at(&tree(s), s, 4), Err(e) if e.contains("'t' is already used")));
        let s = "def f(x):\n    t = x + 1\n    return t * 2\n\n\nprint(f(1))\n";
        assert!(matches!(inline_at(&tree(s), s, 4), Err(e) if e.contains("part of an expression")));
        let s = "def f(x):\n    if x:\n        return 1\n    return 2\n\n\nf(1)\n";
        assert!(matches!(inline_at(&tree(s), s, 4), Err(e) if e.contains("returns from the middle")));
    }

    #[test]
    fn occurrences_in_comments_and_strings() {
        let text = "# greet the user
def greet():
    return 'greet me, greeter'  # greet
";
        let tree = crate::parse_full(crate::Lang::Python, text, None).unwrap();
        let found: Vec<&str> = text_occurrences(&tree, text, "greet").into_iter().map(|r| &text[r.start - 2..r.end]).collect();
        assert_eq!(found, ["# greet", " 'greet", "# greet"]);
    }
}
