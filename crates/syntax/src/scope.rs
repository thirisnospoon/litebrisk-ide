//! Python name resolution within one file, from the syntax tree alone (no type checker):
//! which identifiers refer to the same variable as the one at a position. Scopes are
//! functions, lambdas, comprehensions and classes; a name bound in a function (parameter,
//! assignment, `for` target, `with ... as`, `except ... as`, walrus, nested `def`/`class`) is
//! local to it unless declared `global`/`nonlocal`. Nested scopes that bind the same name shadow
//! it. Defaults, annotations and base classes are evaluated in the scope around the definition.

use crate::{identifier_at_of, Lang, SyntaxTree};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// The occurrences of the name at a position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameRefs {
    pub name: String,
    /// Byte ranges, sorted.
    pub ranges: Vec<Range<usize>>,
    /// Bound in a function or lambda (a local variable or parameter), not module- or class-level.
    pub local: bool,
}

pub(crate) fn is_scope(k: &str) -> bool {
    matches!(k, "function_definition" | "lambda" | "class_definition")
}

fn same(a: Option<Node>, b: Node) -> bool {
    a.is_some_and(|a| a.id() == b.id())
}

/// The identifier is the attribute part of `x.attr` or the name in `f(name=...)`: not a variable.
pub(crate) fn is_member(n: Node) -> bool {
    let Some(p) = n.parent() else { return false };
    match p.kind() {
        "attribute" => same(p.child_by_field_name("attribute"), n),
        "keyword_argument" => same(p.child_by_field_name("name"), n),
        // `case C(value=...)`: the keyword names an attribute of the class.
        "keyword_pattern" => same(p.named_child(0), n),
        "member_type" => !same(p.named_child(0), n),
        // A name of another module: `from a.b import c` (a, b), `from m import x as y` (x),
        // `import a.b` (b). The names an import binds are bindings, see is_binding.
        "dotted_name" => match p.parent() {
            Some(g) if g.kind() == "import_from_statement" => same(g.child_by_field_name("module_name"), p),
            Some(g) if g.kind() == "import_statement" => !same(p.named_child(0), n),
            Some(g) => matches!(g.kind(), "aliased_import" | "relative_import" | "future_import_statement"),
            None => false,
        },
        _ => false,
    }
}

/// The identifier is assigned (bound) here rather than read.
pub(crate) fn is_binding(n: Node) -> bool {
    let mut cur = n;
    while let Some(p) = cur.parent() {
        match p.kind() {
            "pattern_list"
            | "tuple_pattern"
            | "list_pattern"
            | "list_splat_pattern"
            | "dictionary_splat_pattern"
            | "tuple"
            | "list"
            | "parenthesized_expression"
            | "as_pattern_target"
            | "expression_list" => cur = p,
            "parameters" | "lambda_parameters" => return true,
            "typed_parameter" => return same(p.named_child(0), cur),
            "default_parameter" | "typed_default_parameter" => return same(p.child_by_field_name("name"), cur),
            "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => return same(p.child_by_field_name("left"), cur),
            "named_expression" => return same(p.child_by_field_name("name"), cur),
            "function_definition" | "class_definition" => return same(p.child_by_field_name("name"), cur),
            "aliased_import" | "except_clause" => return same(p.child_by_field_name("alias"), cur),
            // `type Name = …`.
            "type" => return p.parent().is_some_and(|a| a.kind() == "type_alias_statement" && same(a.child_by_field_name("left"), p)),
            // `from m import x` binds x; `import a.b` binds a.
            "dotted_name" => {
                return match p.parent() {
                    Some(g) if g.kind() == "import_from_statement" => !same(g.child_by_field_name("module_name"), p),
                    Some(g) if g.kind() == "import_statement" => same(p.named_child(0), cur),
                    // A capture pattern: `case x:`, `case [x, *_]:`, `case C(value=x):`.
                    Some(g) if matches!(g.kind(), "case_pattern" | "keyword_pattern" | "splat_pattern") => p.named_child_count() == 1,
                    _ => false,
                };
            }
            // `with a as b` and `except E as b` name it the alias; `case P as b` has it last.
            "as_pattern" => {
                return match p.child_by_field_name("alias") {
                    Some(a) => same(Some(a), cur),
                    None => cur.kind() == "identifier" && same(p.named_child(p.named_child_count().saturating_sub(1) as _), cur),
                }
            }
            _ => return false,
        }
    }
    false
}

/// What owns a variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeKind {
    /// The module's own names, and names bound nowhere in the file (builtins, star imports).
    Module,
    Class,
    /// A function, a lambda or a comprehension.
    Function,
}

/// One occurrence of a variable's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameUse {
    pub range: Range<usize>,
    /// The name is given a value here (assigned, imported, defined, a parameter).
    pub binds: bool,
}

/// One of the variables of a file that share a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variable {
    pub kind: ScopeKind,
    /// The bytes of its scope.
    pub scope: Range<usize>,
    /// In text order.
    pub uses: Vec<NameUse>,
}

impl Variable {
    pub fn is_bound(&self) -> bool {
        self.uses.iter().any(|u| u.binds)
    }
}

/// A node with names of its own, comprehensions included.
fn opens_scope(k: &str) -> bool {
    is_scope(k) || matches!(k, "list_comprehension" | "set_comprehension" | "dictionary_comprehension" | "generator_expression")
}

/// A type parameter of a `def` or `class` (`def f[T](x: T)`) named `name`.
fn has_type_parameter(def: Node, text: &str, name: &str) -> bool {
    let Some(list) = def.child_by_field_name("type_parameters") else { return false };
    let mut stack = vec![list];
    while let Some(n) = stack.pop() {
        if n.kind() == "identifier" && text.get(n.byte_range()) == Some(name) && declares_type(n) {
            return true;
        }
        let mut c = n.walk();
        stack.extend(n.named_children(&mut c));
    }
    false
}

/// The `T` of `def f[T: Bound]`: the first name of an item of the list, not its bound.
fn declares_type(n: Node) -> bool {
    let mut cur = n;
    while let Some(p) = cur.parent() {
        match p.kind() {
            "type_parameter" => return p.parent().is_some_and(|d| matches!(d.kind(), "function_definition" | "class_definition")),
            "constrained_type" if !same(p.named_child(0), cur) => return false,
            "type" | "constrained_type" | "splat_type" => cur = p,
            _ => return false,
        }
    }
    false
}

/// The scope an identifier is evaluated in. The header of a `def` belongs to the code
/// around it, except the parameters' names; so does the first iterable of a comprehension.
fn scope_of_use<'t>(n: Node<'t>, text: &str, binds: bool) -> Node<'t> {
    let name = text.get(n.byte_range()).unwrap_or("");
    let mut cur = n;
    // Through a parameter's annotation or default.
    let mut value = false;
    while let Some(p) = cur.parent() {
        match p.kind() {
            "typed_parameter" if !same(p.named_child(0), cur) => value = true,
            "default_parameter" | "typed_default_parameter" if !same(p.child_by_field_name("name"), cur) => value = true,
            "function_definition" | "lambda" | "class_definition" => {
                let field = |f: &str| same(p.child_by_field_name(f), cur);
                let inside = if field("name") {
                    false
                } else if field("body") || field("type_parameters") {
                    true
                } else {
                    field("parameters") && !value || has_type_parameter(p, text, name)
                };
                if inside {
                    return p;
                }
                value = false;
            }
            "list_comprehension" | "set_comprehension" | "dictionary_comprehension" | "generator_expression" => {
                // A walrus in a comprehension binds in the function around it.
                let walrus = binds && n.parent().is_some_and(|w| w.kind() == "named_expression");
                let first = p.named_children(&mut p.walk()).find(|c| c.kind() == "for_in_clause");
                let outer = first.is_some_and(|f| f.id() == cur.id() && !in_field(f, "left", n));
                if !walrus && !outer {
                    return p;
                }
            }
            _ => {}
        }
        cur = p;
    }
    cur
}

fn in_field(p: Node, field: &str, n: Node) -> bool {
    p.child_by_field_name(field).is_some_and(|f| f.start_byte() <= n.start_byte() && n.end_byte() <= f.end_byte())
}

/// `del name`: Python takes the name for one of the scope's own.
fn is_deleted(n: Node) -> bool {
    let mut cur = n;
    while let Some(p) = cur.parent() {
        match p.kind() {
            "delete_statement" => return true,
            "expression_list" | "tuple" | "list" | "parenthesized_expression" => cur = p,
            _ => return false,
        }
    }
    false
}

/// Where a name in a class body is read. `x: T = 1` sets `x` before it looks at `T`.
fn read_at(n: Node) -> usize {
    let mut cur = n;
    while let Some(p) = cur.parent() {
        if p.kind() == "assignment" {
            let is = |f: &str| p.child_by_field_name(f).is_some_and(|c| c.id() == cur.id());
            return if is("type") && p.child_by_field_name("right").is_some() { p.end_byte() } else { n.start_byte() };
        }
        if matches!(p.kind(), "block" | "module") {
            break;
        }
        cur = p;
    }
    n.start_byte()
}

/// Where the statement that binds `n` is over and the name can be read.
fn bound_from(n: Node) -> usize {
    let mut cur = n;
    while let Some(p) = cur.parent() {
        if matches!(p.kind(), "block" | "module") {
            break;
        }
        cur = p;
        if matches!(p.kind(), "assignment" | "function_definition" | "class_definition" | "import_statement" | "import_from_statement") {
            break;
        }
    }
    cur.end_byte()
}

/// The identifiers `name`. A few are looked up where the text has them, which spares most
/// files a walk over the whole tree; for many the walk is cheaper.
fn identifiers<'t>(root: Node<'t>, text: &str, name: &str) -> Vec<Node<'t>> {
    const FEW: usize = 100;
    if name.is_empty() {
        return Vec::new();
    }
    let places: Vec<usize> = text.match_indices(name).map(|m| m.0).take(FEW + 1).collect();
    if places.len() <= FEW {
        let whole = |i: usize| {
            let n = root.descendant_for_byte_range(i, i + name.len())?;
            // `type`, `match` and `print` as names have a keyword inside.
            let n = n.parent().filter(|p| !n.is_named() && p.kind() == "identifier").unwrap_or(n);
            (n.kind() == "identifier" && n.byte_range() == (i..i + name.len())).then_some(n)
        };
        return places.into_iter().filter_map(whole).collect();
    }
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if n.kind() == "identifier" {
            out.extend((text.get(n.byte_range()) == Some(name)).then_some(n));
            continue;
        }
        let mut c = n.walk();
        stack.extend(n.named_children(&mut c));
    }
    out
}

/// Every variable of the file called `name`, each with its uses: attributes and keyword
/// argument names are not variables.
pub fn variables(tree: &Tree, text: &str, name: &str) -> Vec<Variable> {
    use std::collections::HashMap;
    #[derive(Default, Clone, Copy)]
    struct Facts {
        binds: bool,
        /// Where the first statement that binds it is over.
        from: usize,
        global: bool,
        nonlocal: bool,
    }
    let root = tree.root_node();
    let mut uses: Vec<(Node, Node, bool)> = Vec::new();
    let mut facts: HashMap<usize, Facts> = HashMap::new();
    for n in identifiers(root, text, name).into_iter().filter(|n| !is_member(*n)) {
        let binds = is_binding(n) || declares_type(n) || is_deleted(n);
        let scope = scope_of_use(n, text, binds);
        let f = facts.entry(scope.id()).or_default();
        match n.parent().map(|p| p.kind()) {
            Some("global_statement") => f.global = true,
            Some("nonlocal_statement") => f.nonlocal = true,
            _ if binds => {
                let from = bound_from(n);
                f.from = if f.binds { f.from.min(from) } else { from };
                f.binds = true;
            }
            _ => {}
        }
        uses.push((n, scope, binds));
    }
    let of = |s: Node| facts.get(&s.id()).copied().unwrap_or_default();
    // The scope a name used in `start` is bound in; `root` when nothing binds it.
    let owner = |start: Node<'_>, at: usize, binds: bool| -> usize {
        let mut cur = Some(start);
        let mut nested = false;
        while let Some(s) = cur {
            if s.id() == root.id() {
                break;
            }
            // A class body is not visible from the functions in it.
            if opens_scope(s.kind()) && !(nested && s.kind() == "class_definition") {
                let f = of(s);
                if f.global {
                    return root.id();
                }
                // `x = x` in a class body reads the name of the code around the class.
                let early = s.kind() == "class_definition" && !binds && at < f.from;
                if f.binds && !f.nonlocal && !early {
                    return s.id();
                }
            }
            nested |= opens_scope(s.kind());
            cur = s.parent();
        }
        root.id()
    };
    let mut out: Vec<(usize, Variable)> = Vec::new();
    // In a class body the place of a use matters too.
    let mut owners: HashMap<(usize, usize), usize> = HashMap::new();
    let mut nodes: HashMap<usize, (ScopeKind, Range<usize>)> = HashMap::new();
    nodes.insert(root.id(), (ScopeKind::Module, root.byte_range()));
    for (_, s, _) in &uses {
        let kind = match s.kind() {
            "class_definition" => ScopeKind::Class,
            _ => ScopeKind::Function,
        };
        nodes.entry(s.id()).or_insert((kind, s.byte_range()));
    }
    for (n, scope, binds) in uses {
        let place = if scope.kind() == "class_definition" { read_at(n) } else { usize::MAX };
        let id = *owners.entry((scope.id(), place)).or_insert_with(|| owner(scope, place, binds));
        let u = NameUse { range: n.byte_range(), binds };
        match out.iter_mut().find(|(o, _)| *o == id) {
            Some((_, v)) => v.uses.push(u),
            None => {
                let (kind, range) = nodes.get(&id).cloned().unwrap_or((ScopeKind::Module, root.byte_range()));
                out.push((id, Variable { kind, scope: range, uses: vec![u] }));
            }
        }
    }
    let mut out: Vec<Variable> = out.into_iter().map(|o| o.1).collect();
    for v in &mut out {
        v.uses.sort_by_key(|u| u.range.start);
    }
    out.sort_by_key(|v| v.uses.first().map_or(0, |u| u.range.start));
    out
}

impl SyntaxTree {
    /// Occurrences of the variable at `byte` (Python, JavaScript and TypeScript). None when there is no variable
    /// there (an attribute, a keyword argument name, a keyword, a string).
    pub fn name_refs(&self, text: &str, byte: usize) -> Option<NameRefs> {
        name_refs_of(self.lang, self.tree.as_ref()?, text, byte)
    }
}

/// [`SyntaxTree::name_refs`] on a copy of the tree (for a background thread).
pub fn name_refs_of(lang: Lang, tree: &Tree, text: &str, byte: usize) -> Option<NameRefs> {
    if matches!(lang, Lang::JavaScript | Lang::TypeScript | Lang::Tsx) {
        return crate::js_scope::name_refs(tree, text, byte);
    }
    if lang != Lang::Python {
        return None;
    }
    let mut leaf = tree.root_node().descendant_for_byte_range(byte, byte)?;
    if leaf.kind() != "identifier" && byte > 0 {
        leaf = tree.root_node().descendant_for_byte_range(byte - 1, byte - 1)?;
    }
    if leaf.kind() != "identifier" || is_member(leaf) {
        return None;
    }
    let name = text.get(leaf.byte_range())?.to_string();
    let v = variables(tree, text, &name).into_iter().find(|v| v.uses.iter().any(|u| u.range == leaf.byte_range()))?;
    let ranges = v.uses.into_iter().map(|u| u.range).collect();
    Some(NameRefs { name, ranges, local: v.kind == ScopeKind::Function })
}

/// Byte ranges of the usages of the name under `byte` (also when `byte` is right after it):
/// scope-aware in Python, otherwise every match of the identifier outside strings and
/// comments, searched only in texts up to `limit` bytes.
pub fn occurrences_of(lang: Lang, tree: &Tree, text: &str, byte: usize, limit: usize) -> Vec<Range<usize>> {
    if let Some(refs) = name_refs_of(lang, tree, text, byte) {
        return refs.ranges;
    }
    let word = identifier_at_of(tree, byte).or_else(|| byte.checked_sub(1).and_then(|p| identifier_at_of(tree, p)));
    let Some(word) = word else { return Vec::new() };
    let name = &text[word];
    if name.is_empty() || text.len() > limit {
        return Vec::new();
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = text[from..].find(name) {
        let (st, en) = (from + i, from + i + name.len());
        from = en;
        let left_ok = !text[..st].chars().next_back().is_some_and(is_word);
        let right_ok = !text[en..].chars().next().is_some_and(is_word);
        if left_ok && right_ok && identifier_at_of(tree, st).is_some_and(|r| r == (st..en)) {
            out.push(st..en);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_that_is_everywhere_is_found_the_same() {
        let src = "type = 1\nclass match:\n    type: type = type\n    def f(self, type=type):\n        return f'{type}', self.type, g(type=type), 'type'\nбtype = type_ = type\nmatch.type; print(type)\ndef broken(type:\n";
        // In comments the name counts as text only, and there are enough of them for the walk.
        let long = format!("{src}{}", "# type match\n".repeat(200));
        for name in ["type", "match", "self", "print", "бtype", "none"] {
            let of = |t: &str| {
                let all = variables(&crate::parse_full(Lang::Python, t, None).unwrap(), t, name);
                all.into_iter().map(|v| (v.kind, v.uses.into_iter().map(|u| (u.range, u.binds)).collect::<Vec<_>>())).collect::<Vec<_>>()
            };
            assert_eq!(of(src), of(&long), "{name}");
        }
    }

    fn refs(src: &str, at: &str, nth: usize) -> Option<(Vec<usize>, bool)> {
        let mut t = SyntaxTree::new(Lang::Python);
        t.parse(src);
        let byte = src.match_indices(at).nth(nth).unwrap().0;
        t.name_refs(src, byte).map(|r| {
            let lines = r.ranges.iter().map(|x| src[..x.start].matches('\n').count()).collect();
            (lines, r.local)
        })
    }

    const SRC: &str = "\
total = 0
def add(items, total=1):
    for x in items:
        total += x
    obj.total = total
    f(total=total)
    def inner():
        return total
    return total
def other():
    return total
class C:
    total = 5
    def m(self):
        return total
";

    #[test]
    fn local_parameter_and_closure() {
        // `total` in add: the parameter, its uses, the closure in inner; not the attribute,
        // not the keyword name, not the module-level one.
        let (lines, local) = refs(SRC, "total", 1).unwrap();
        assert!(local);
        assert_eq!(lines, vec![1, 3, 4, 5, 7, 8]);
        // From a use inside the nested function: the same set.
        assert_eq!(refs(SRC, "total", 8).unwrap().0, vec![1, 3, 4, 5, 7, 8]);
    }

    #[test]
    fn module_level_skips_shadowing_scopes() {
        // Module `total`: line 0, other(), and the method (class bodies are not visible from
        // methods); not add (parameter), not the class attribute.
        let (lines, local) = refs(SRC, "total", 0).unwrap();
        assert!(!local);
        assert_eq!(lines, vec![0, 10, 14]);
        // The class attribute: only the class body, not the method.
        assert_eq!(refs(SRC, "total = 5", 0).unwrap(), (vec![12], false));
    }

    #[test]
    fn global_declaration_and_members() {
        let src = "n = 0\ndef inc():\n    global n\n    n += 1\nx.n = 2\n";
        let (lines, local) = refs(src, "n", 0).unwrap();
        assert!(!local);
        assert_eq!(lines, vec![0, 2, 3]);
        // The attribute part is not a variable.
        assert!(refs(src, "n = 2", 0).is_none());
        // From inside the function: the same, global variable.
        assert_eq!(refs(src, "n +=", 0).unwrap(), (vec![0, 2, 3], false));
    }

    /// The lines and columns of every variable called `name`, one list each.
    fn vars(src: &str, name: &str) -> Vec<(ScopeKind, Vec<(usize, usize)>)> {
        let t = crate::parse_full(Lang::Python, src, None).unwrap();
        let at = |b: usize| (src[..b].matches('\n').count(), b - src[..b].rfind('\n').map_or(0, |n| n + 1));
        variables(&t, src, name).into_iter().map(|v| (v.kind, v.uses.iter().map(|u| at(u.range.start)).collect())).collect()
    }

    #[test]
    fn a_header_belongs_to_the_code_around_it() {
        use ScopeKind::*;
        // The default and the annotation read the module's name, the body the parameter.
        let src = "date = 1\ndef f(date: date = date) -> date:\n    return date\n";
        assert_eq!(vars(src, "date"), vec![(Module, vec![(0, 0), (1, 12), (1, 19), (1, 28)]), (Function, vec![(1, 6), (2, 11)])]);
        let src = "x = 1\ng = lambda x=x: x\n";
        assert_eq!(vars(src, "x"), vec![(Module, vec![(0, 0), (1, 13)]), (Function, vec![(1, 11), (1, 16)])]);
        // A base class of the same name, and a default that sees the class body.
        let src = "from m import A\nclass A(A):\n    n = 2\n    def f(self, k=n):\n        return n\n";
        assert_eq!(vars(src, "n"), vec![(Class, vec![(2, 4), (3, 18)]), (Module, vec![(4, 15)])]);
        assert_eq!(vars(src, "A").len(), 1);
        // PEP 695.
        let src = "T = 1\ndef f[T: int](a: T) -> T:\n    b: T = a\ntype Pair = int\nPair\n";
        assert_eq!(vars(src, "T"), vec![(Module, vec![(0, 0)]), (Function, vec![(1, 6), (1, 17), (1, 23), (2, 7)])]);
        assert_eq!(vars(src, "Pair")[0].1.len(), 2);
    }

    #[test]
    fn comprehensions_have_their_own_names() {
        use ScopeKind::*;
        let src = "n = [5]\nprint([n for n in n if n])\nprint(n)\n";
        assert_eq!(vars(src, "n"), vec![(Module, vec![(0, 0), (1, 18), (2, 6)]), (Function, vec![(1, 7), (1, 13), (1, 23)])]);
        // The walrus of one binds outside it.
        let src = "def f(xs):\n    if any((last := x) for x in xs):\n        return last\n";
        assert_eq!(vars(src, "last"), vec![(Function, vec![(1, 12), (2, 15)])]);
        let src = "def f():\n    v = 1\n    def g():\n        nonlocal v\n        v = 2\n    return f'{v!r:>{v}}'\n";
        assert_eq!(vars(src, "v"), vec![(Function, vec![(1, 4), (3, 17), (4, 8), (5, 14), (5, 20)])]);
    }

    #[test]
    fn a_class_body_reads_the_outer_name_before_its_own() {
        use ScopeKind::*;
        let src = "n = 1\nclass A:\n    n = n\n    m = n\ndel n\n";
        assert_eq!(vars(src, "n"), vec![(Module, vec![(0, 0), (2, 8), (4, 4)]), (Class, vec![(2, 4), (3, 8)])]);
    }

    #[test]
    fn def_name_belongs_to_outer_scope() {
        let src = "def helper(a):\n    return a\nhelper(1)\n";
        let (lines, local) = refs(src, "helper", 0).unwrap();
        assert!(!local);
        assert_eq!(lines, vec![0, 2]);
        assert!(refs(src, "a)", 0).unwrap().1);
    }
}
