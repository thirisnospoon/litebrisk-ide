//! Extract Method: the same code in other places, with other names for its variables, and
//! what a piece of code does to the variables around it.

use crate::refactor::{always_returns, last_statement, names, scope_of, src, Edit, EXPRS};
use crate::scope::{is_binding, is_member, variables};
use std::collections::HashMap;
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// The variable `name` that `at` sets is read by a function inside the one it belongs to (for
/// a module: by any).
pub(crate) fn seen_inside(tree: &Tree, text: &str, name: &str, at: Range<usize>) -> bool {
    let within = |r: &Range<usize>| at.start <= r.start && r.end <= at.end;
    let of = |b: usize| tree.root_node().descendant_for_byte_range(b, b).map(|n| scope_of(n).id());
    let here = of(at.start);
    let vars = variables(tree, text, name);
    vars.iter().filter(|v| v.uses.iter().any(|u| u.binds && within(&u.range))).any(|v| v.uses.iter().any(|u| !u.binds && !within(&u.range) && of(u.range.start) != here))
}

/// `n` gives `name` a value whatever happens in it, or does not get to its end.
pub(crate) fn binds_surely(n: Node, name: &str, text: &str) -> bool {
    let block = |b: Option<Node>| {
        b.is_some_and(|b| {
            let mut c = b.walk();
            let kids: Vec<Node> = b.named_children(&mut c).collect();
            kids.into_iter().any(|s| binds_surely(s, name, text))
        })
    };
    if always_returns(n) {
        return true;
    }
    match n.kind() {
        "for_statement" | "while_statement" | "match_statement" => false,
        "if_statement" => {
            let mut c = n.walk();
            let others: Vec<Node> = n.children_by_field_name("alternative", &mut c).collect();
            others.iter().any(|a| a.kind() == "else_clause")
                && block(n.child_by_field_name("consequence"))
                && others.iter().all(|a| block(a.child_by_field_name(if a.kind() == "else_clause" { "body" } else { "consequence" })))
        }
        "try_statement" => {
            let mut c = n.walk();
            let clauses: Vec<Node> = n.named_children(&mut c).collect();
            fn body(k: Node) -> Option<Node> {
                let mut c = k.walk();
                let b = k.named_children(&mut c).filter(|b| b.kind() == "block").last();
                b
            }
            clauses.iter().any(|k| k.kind() == "finally_clause" && block(body(*k)))
                || block(n.child_by_field_name("body")) && clauses.iter().filter(|k| k.kind().starts_with("except")).all(|k| block(body(*k)))
        }
        "with_statement" if block(n.child_by_field_name("body")) => true,
        _ => {
            let head = n.child_by_field_name("body").filter(|_| n.kind() == "with_statement").map_or(usize::MAX, |b| b.start_byte());
            let mut all = Vec::new();
            names(n, &mut all);
            let own = matches!(n.kind(), "function_definition" | "class_definition" | "decorated_definition");
            all.iter().any(|x| x.start_byte() < head && src(*x, text) == name && (own || is_binding(*x)))
        }
    }
}

/// The code Extract Method takes out, for finding it elsewhere.
pub(crate) struct Fragment<'a, 't> {
    pub tree: &'t Tree,
    pub text: &'a str,
    /// Statements of one block, or one expression.
    pub nodes: &'a [Node<'t>],
    pub expression: bool,
    pub params: &'a [String],
    /// The parameters that only bring in a value the code may leave as it is.
    pub kept: &'a [String],
    /// The names it sets.
    pub set: &'a [String],
    pub returns: &'a [String],
    pub receiver: Option<&'a str>,
    /// It leaves the function; `falls_through`: or gets to the function's end.
    pub exits: bool,
    pub falls_through: bool,
    pub def_row: usize,
    pub name: &'a str,
    pub is_async: bool,
}

/// Its names there, by its names here.
type Names = Vec<(String, String)>;

fn there<'n>(names: &'n Names, name: &'n str) -> &'n str {
    names.iter().find(|n| n.0 == name).map_or(name, |n| n.1.as_str())
}

fn children(n: Node) -> Vec<Node> {
    let mut c = n.walk();
    let kids = n.children(&mut c).filter(|k| k.kind() != "comment").collect();
    kids
}

/// Something is written to it, or it is not a value of its own.
fn is_target(n: Node) -> bool {
    let mut cur = n;
    while let Some(p) = cur.parent() {
        let left = |f: &str| p.child_by_field_name(f).is_some_and(|l| l.id() == cur.id());
        match p.kind() {
            "pattern_list" | "tuple_pattern" | "list_pattern" | "list_splat_pattern" | "tuple" | "list" | "parenthesized_expression" | "expression_list" => cur = p,
            "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => return left("left"),
            "delete_statement" | "as_pattern_target" | "decorator" => return true,
            _ => return false,
        }
    }
    false
}

/// The class around a node, functions between them or not.
fn class_of(n: Node) -> Option<usize> {
    let mut cur = n.parent();
    while let Some(p) = cur {
        if p.kind() == "class_definition" {
            return Some(p.id());
        }
        cur = p.parent();
    }
    None
}

impl<'t> Fragment<'_, 't> {
    pub fn repeats(&self) -> Vec<Edit> {
        let first = self.nodes[0];
        // One name or number says nothing.
        if self.expression && matches!(first.kind(), "identifier" | "integer" | "float" | "string" | "true" | "false" | "none") {
            return Vec::new();
        }
        let own = first.start_byte()..self.nodes[self.nodes.len() - 1].end_byte();
        let mut found: Vec<(Vec<Node>, Names)> = Vec::new();
        let mut stack = vec![self.home(first)];
        while let Some(n) = stack.pop() {
            let kids = children(n);
            if self.expression {
                if n.kind() == first.kind() && EXPRS.contains(&n.kind()) && !is_target(n) {
                    found.extend(self.same(&[n]).map(|m| (vec![n], m)));
                }
            } else if matches!(n.kind(), "block" | "module") {
                found.extend(kids.windows(self.nodes.len()).filter_map(|w| Some((w.to_vec(), self.same(w)?))));
            }
            stack.extend(kids);
        }
        found.sort_by_key(|f| f.0[0].start_byte());
        let mut out: Vec<Edit> = Vec::new();
        let mut known = HashMap::new();
        for (nodes, map) in found {
            let r = nodes[0].start_byte()..nodes[nodes.len() - 1].end_byte();
            let apart = |o: &Range<usize>| r.end <= o.start || o.end <= r.start;
            if apart(&own) && out.last().is_none_or(|l| apart(&l.0)) && self.can_call(&nodes, &r, &map, &mut known) {
                out.push((r, self.call(&map)));
            }
        }
        out
    }

    /// Where the new function can be called: its class, the function it is in, or the file.
    fn home(&self, first: Node<'t>) -> Node<'t> {
        let mut cur = first;
        let mut out_of = false;
        while let Some(p) = cur.parent() {
            match (self.receiver, p.kind()) {
                (Some(_), "class_definition") => return p,
                (None, "function_definition") if out_of => return p,
                (None, "function_definition") => out_of = true,
                _ => {}
            }
            cur = p;
        }
        cur
    }

    /// The same code with other names for its variables.
    fn same(&self, nodes: &[Node]) -> Option<Names> {
        let mut map: Names = self.receiver.map(|r| (r.to_string(), r.to_string())).into_iter().collect();
        let mut stack: Vec<(Node, Node)> = self.nodes.iter().copied().zip(nodes.iter().copied()).rev().collect();
        while let Some((a, b)) = stack.pop() {
            if a.kind_id() != b.kind_id() || b.has_error() {
                return None;
            }
            let (ka, kb) = (children(a), children(b));
            if ka.len() != kb.len() {
                return None;
            }
            if !ka.is_empty() {
                stack.extend(ka.into_iter().zip(kb).rev());
                continue;
            }
            let (x, y) = (src(a, self.text), src(b, self.text));
            let variable = a.kind() == "identifier" && !is_member(a) && (self.params.iter().chain(self.set).any(|n| n == x) || self.receiver == Some(x));
            if !variable {
                if x != y {
                    return None;
                }
                continue;
            }
            match map.iter().find(|m| m.0 == x || m.1 == y) {
                Some(m) if m.0 == x && m.1 == y => {}
                Some(_) => return None,
                None => map.push((x.to_string(), y.to_string())),
            }
        }
        Some(map)
    }

    fn can_call(&self, nodes: &[Node], r: &Range<usize>, map: &Names, known: &mut HashMap<String, Vec<crate::scope::Variable>>) -> bool {
        let first = nodes[0];
        let scope = scope_of(first);
        // Code that runs before the function is there.
        if scope.id() == self.home(self.nodes[0]).id() && first.start_position().row < self.def_row || scope.kind() == "module" && first.start_position().row < self.def_row {
            return false;
        }
        if self.receiver.is_some() && class_of(first) != class_of(self.nodes[0]) {
            return false;
        }
        // Statements that share a line with others keep it; only comments would be lost.
        let around = first.parent().unwrap_or(first);
        let mut c = around.walk();
        if around.children(&mut c).any(|k| k.kind() == "comment" && r.contains(&k.start_byte())) {
            return false;
        }
        let mut stack = nodes.to_vec();
        while let Some(n) = stack.pop() {
            if matches!(n.kind(), "comment" | "global_statement" | "nonlocal_statement") {
                return false;
            }
            let mut c = n.walk();
            stack.extend(n.children(&mut c));
        }
        if self.falls_through {
            let body = scope.child_by_field_name("body").filter(|_| scope.kind() == "function_definition");
            let last = body.and_then(last_statement).map(|l| l.id());
            if last != nodes.last().map(|n| n.id()) {
                return false;
            }
        }
        let own = self.nodes[0].start_byte()..self.nodes[self.nodes.len() - 1].end_byte();
        let mut of = |name: &str| known.entry(name.to_string()).or_insert_with(|| variables(self.tree, self.text, name)).clone();
        let within = |r: &Range<usize>, x: &Range<usize>| r.start <= x.start && x.end <= r.end;
        // Names that are not its variables have to be the same thing in both places.
        let mut all = Vec::new();
        for n in nodes {
            if n.kind() == "identifier" {
                all.push(*n);
            } else {
                all.extend(identifiers(*n));
            }
        }
        for n in all {
            let name = src(n, self.text);
            if is_member(n) || map.iter().any(|m| m.1 == name) {
                continue;
            }
            let vars = of(name);
            let mine = vars.iter().position(|v| v.uses.iter().any(|u| within(&own, &u.range)));
            let theirs = vars.iter().position(|v| v.uses.iter().any(|u| u.range == n.byte_range()));
            // A comprehension's or a lambda's own.
            let inside = |i: Option<usize>, r: &Range<usize>| i.is_some_and(|i| vars[i].is_bound() && within(r, &vars[i].scope));
            if mine != theirs && !(inside(mine, &own) && inside(theirs, r)) {
                return false;
            }
        }
        // What it sets there and is read later has to come back.
        if !self.exits {
            for s in self.set.iter().filter(|s| !self.returns.contains(s)) {
                let name = there(map, s);
                let vars = of(name);
                let Some(v) = vars.iter().find(|v| v.uses.iter().any(|u| within(r, &u.range))) else { continue };
                if v.uses.iter().any(|u| !within(r, &u.range) && (!u.binds || u.range.start > r.end)) {
                    return false;
                }
            }
        }
        self.kept.iter().all(|k| {
            let vars = of(there(map, k));
            let v = vars.iter().find(|v| v.uses.iter().any(|u| within(r, &u.range)));
            v.is_some_and(|v| v.uses.iter().any(|u| u.binds && u.range.end <= r.start))
        })
    }

    fn call(&self, map: &Names) -> String {
        let list = |l: &[String]| l.iter().map(|n| there(map, n)).collect::<Vec<_>>().join(", ");
        let object = self.receiver.map(|r| format!("{r}.")).unwrap_or_default();
        let call = format!("{}{object}{}({})", if self.is_async { "await " } else { "" }, self.name, list(self.params));
        match (self.expression, self.exits, self.returns.is_empty()) {
            (true, ..) | (_, false, true) => call,
            (_, true, _) => format!("return {call}"),
            _ => format!("{} = {call}", list(self.returns)),
        }
    }
}

fn identifiers(n: Node) -> Vec<Node> {
    let mut out = Vec::new();
    let mut stack = vec![n];
    while let Some(n) = stack.pop() {
        if n.kind() == "identifier" {
            out.push(n);
        }
        let mut c = n.walk();
        stack.extend(n.children(&mut c));
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::{extract_method, parse_full, Lang, MethodPlan};

    fn plan(text: &str, sel: &str) -> MethodPlan {
        let at = text.find(sel).unwrap();
        extract_method(&parse_full(Lang::Python, text, None).unwrap(), text, at..at + sel.len(), "part").unwrap()
    }

    fn repeats(text: &str, sel: &str) -> Vec<(usize, String)> {
        plan(text, sel).repeats.into_iter().map(|(r, t)| (text[..r.start].matches('\n').count(), t)).collect()
    }

    #[test]
    fn the_same_code_with_other_names() {
        let s = "def f(a, b):\n    x = a + b\n    print(x)\n    return x\n\ndef g(p, q):\n    y = p + q\n    print(y)\n    return y * 2\n\ndef h(p, q):\n    y = p + p\n    print(y)\n    return y\n";
        assert_eq!(repeats(s, "x = a + b\n    print(x)"), [(6, "y = part(p, q)".to_string())]);
        // An expression; not where it is written to.
        let s = "def f(a):\n    return a.k[0]\n\ndef g(b, c):\n    b.k[0] = c.k[0]\n    return f'{b.k[0]}'\n";
        assert_eq!(repeats(s, "a.k[0]"), [(4, "part(c)".to_string()), (5, "part(b)".to_string())]);
    }

    #[test]
    fn code_that_only_looks_the_same() {
        // `k` is another thing there; `y` is read there, and the function does not return it.
        let s = "k = 1\ndef f(a):\n    x = a + k\n    print(x)\n\ndef g(a):\n    k = 2\n    x = a + k\n    print(x)\n\ndef h(a):\n    y = a + k\n    print(y)\n    return y\n\ndef i(a):\n    y = a + k  # why\n    print(y)\n\ndef j(a):\n    y = a + k\n    print(y)\n";
        assert_eq!(repeats(s, "x = a + k\n    print(x)"), [(20, "part(a)".to_string())]);
        // Grouped otherwise.
        let s = "def f(a):\n    if a:\n        print(1)\n        print(2)\n\ndef g(a):\n    if a:\n        print(1)\n    print(2)\n";
        assert_eq!(repeats(s, "if a:\n        print(1)\n        print(2)"), []);
    }

    #[test]
    fn repeats_in_methods() {
        let s = "class A:\n    def f(self, x):\n        self.n += x\n        self.save()\n\n    async def g(self, y):\n        self.n += y\n        self.save()\n\nclass B:\n    def f(self, x):\n        self.n += x\n        self.save()\n";
        assert_eq!(repeats(s, "self.n += x\n        self.save()"), [(6, "self.part(y)".to_string())]);
        // Without `self` it is a function outside of the class.
        let s = "class A:\n    def f(self, x):\n        y = x * 2\n        return y\n";
        let p = plan(s, "x * 2");
        assert_eq!((p.call.as_str(), p.def[0].as_str(), p.def_row), ("part(x)", "def part(x):", 4));
    }

    #[test]
    fn repeats_that_return() {
        let s = "def f(a):\n    if a:\n        return 1\n    return 2\n\ndef g(b):\n    print(b)\n    if b:\n        return 1\n    return 2\n";
        assert_eq!(repeats(s, "if a:\n        return 1\n    return 2"), [(7, "return part(b)".to_string())]);
        // It falls off the end of the function here, and goes on there.
        let s = "def f(a):\n    if a:\n        return 1\n\ndef g(b):\n    if b:\n        return 1\n    return 2\n\ndef h(b):\n    if b:\n        return 1\n";
        assert_eq!(repeats(s, "if a:\n        return 1"), [(10, "return part(b)".to_string())]);
    }

    #[test]
    fn variables_that_go_in_and_come_back() {
        let call = |s: &str, sel: &str| plan(s, sel).call;
        assert_eq!(call("def f(xs):\n    n = 0\n    for x in xs:\n        n += x\n    return n\n", "n += x"), "        n = part(n, x)");
        // Left as it was when `a` is false.
        assert_eq!(call("def f(a):\n    n = 0\n    if a:\n        n = 1\n    return n\n", "if a:\n        n = 1"), "    n = part(a, n)");
        assert_eq!(call("def f(a):\n    n = 0\n    if a:\n        n = 1\n    else:\n        n = 2\n    return n\n", "if a:\n        n = 1\n    else:\n        n = 2"), "    n = part(a)");
        // The next round of the loop reads it.
        assert_eq!(call("def f(xs):\n    last = None\n    for x in xs:\n        print(last)\n        last = x\n", "last = x"), "        last = part(x)");
        // A function inside reads it.
        assert_eq!(call("def f(xs):\n    def g():\n        return n\n    n = len(xs)\n    return g\n", "n = len(xs)"), "    n = part(xs)");
    }
}
