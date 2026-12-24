//! Which parts of a package a file uses: what it imports, the attributes it reads, the calls
//! with their arguments, and the methods it overrides.

use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Longer chains (`a.b().c()…`) are cut.
const CHAIN: usize = 24;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Call {
    pub positional: usize,
    pub keywords: Vec<String>,
    /// `*args` or `**kwargs`: more arguments than are seen.
    pub spread: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UseKind {
    Import,
    /// `from pkg import *`
    Star,
    Read,
    Call(Call),
    /// A subclass has a method of this name.
    Override,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Use {
    /// `pkg.Client().send`: `()` is what a call gives.
    pub path: String,
    pub kind: UseKind,
    /// 0-based; the column in characters.
    pub line: usize,
    pub col: usize,
}

/// The uses of the packages named `roots` in a Python file.
pub fn read(text: &str, roots: &HashSet<String>) -> Vec<Use> {
    if !roots.iter().any(|r| text.contains(r.as_str())) {
        return Vec::new();
    }
    let Some(tree) = syntax::parse_full(syntax::Lang::Python, text, None) else { return Vec::new() };
    let mut r = Reader { text, roots, scopes: vec![Scope::default()], seen: HashSet::new(), out: Vec::new() };
    let mut c = tree.walk();
    'all: loop {
        r.enter(c.node());
        if c.goto_first_child() {
            continue;
        }
        loop {
            r.leave(c.node());
            if c.goto_next_sibling() {
                break;
            }
            if !c.goto_parent() {
                break 'all;
            }
        }
    }
    r.out
}

#[derive(Default)]
struct Scope {
    node: usize,
    /// What a name is; `None`: something else.
    names: HashMap<String, Option<String>>,
    /// Of a class: its base from the package and the names it defines itself.
    class: Option<(String, HashSet<String>)>,
}

struct Reader<'a> {
    text: &'a str,
    roots: &'a HashSet<String>,
    scopes: Vec<Scope>,
    /// Nodes that are part of a use already written down.
    seen: HashSet<usize>,
    out: Vec<Use>,
}

fn children(n: Node) -> Vec<Node> {
    let mut c = n.walk();
    n.named_children(&mut c).collect()
}

impl<'a> Reader<'a> {
    fn src(&self, n: Node) -> &'a str {
        self.text.get(n.byte_range()).unwrap_or_default()
    }

    fn ours(&self, module: &str) -> bool {
        self.roots.contains(module.split('.').next().unwrap_or(module))
    }

    fn add(&mut self, path: String, kind: UseKind, at: Node) {
        let p = at.start_position();
        let col = self.text.get(at.start_byte() - p.column..at.start_byte()).map_or(0, |s| s.chars().count());
        self.out.push(Use { path, kind, line: p.row, col });
    }

    fn bind(&mut self, name: &str, what: Option<String>) {
        if let Some(s) = self.scopes.last_mut() {
            s.names.insert(name.to_string(), what);
        }
    }

    /// Names that become something unknown here.
    fn forget(&mut self, target: Node) {
        for t in std::iter::once(target).chain(children(target)).filter(|t| t.kind() == "identifier") {
            self.bind(self.src(t), None);
        }
    }

    fn path(&self, n: Node, deep: usize) -> Option<String> {
        let deep = deep.checked_sub(1)?;
        match n.kind() {
            "identifier" => {
                let name = self.src(n);
                self.scopes.iter().rev().find_map(|s| s.names.get(name))?.clone()
            }
            "attribute" => {
                let (o, a) = (n.child_by_field_name("object")?, n.child_by_field_name("attribute")?);
                // What the subclass has itself is not the package's.
                if self.src(o) == "self" && self.scopes.iter().rev().find_map(|s| s.class.as_ref()).is_some_and(|(_, own)| own.contains(self.src(a))) {
                    return None;
                }
                Some(format!("{}.{}", self.path(o, deep)?, self.src(a)))
            }
            "call" => Some(format!("{}()", self.path(n.child_by_field_name("function")?, deep)?)),
            "await" | "parenthesized_expression" => self.path(n.named_child(0)?, deep),
            _ => None,
        }
    }

    fn enter(&mut self, n: Node) {
        match n.kind() {
            "import_statement" => {
                for c in children(n) {
                    let (name, alias) = (c.child_by_field_name("name").unwrap_or(c), c.child_by_field_name("alias"));
                    let module = self.src(name);
                    let ours = self.ours(module);
                    let bound = alias.map_or_else(|| module.split('.').next().unwrap_or(module), |a| self.src(a));
                    let to = if alias.is_some() { module } else { bound };
                    self.bind(bound, ours.then(|| to.to_string()));
                    if ours {
                        self.add(module.to_string(), UseKind::Import, name);
                    }
                }
            }
            "import_from_statement" => {
                let Some(from) = n.child_by_field_name("module_name") else { return };
                let module = self.src(from);
                let ours = self.ours(module);
                if ours && children(n).iter().any(|c| c.kind() == "wildcard_import") {
                    return self.add(module.to_string(), UseKind::Star, from);
                }
                let mut c = n.walk();
                let names: Vec<Node> = n.children_by_field_name("name", &mut c).collect();
                for x in names {
                    let name = x.child_by_field_name("name").unwrap_or(x);
                    let bound = x.child_by_field_name("alias").unwrap_or(name);
                    let path = format!("{module}.{}", self.src(name));
                    self.bind(self.src(bound), ours.then(|| path.clone()));
                    if ours {
                        self.add(path, UseKind::Import, name);
                    }
                }
            }
            "class_definition" => {
                let bases = n.child_by_field_name("superclasses").map(children).unwrap_or_default();
                let base = bases.into_iter().find_map(|b| self.path(b, CHAIN));
                if let Some(name) = n.child_by_field_name("name") {
                    self.bind(self.src(name), None);
                }
                let methods: Vec<Node> = n
                    .child_by_field_name("body")
                    .map(children)
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|m| if m.kind() == "decorated_definition" { m.child_by_field_name("definition") } else { Some(m) })
                    .filter(|m| m.kind() == "function_definition")
                    .filter_map(|m| m.child_by_field_name("name"))
                    .collect();
                if let Some(b) = &base {
                    for m in &methods {
                        self.add(format!("{b}.{}", self.src(*m)), UseKind::Override, *m);
                    }
                }
                let own = methods.iter().map(|m| self.src(*m).to_string()).collect();
                self.scopes.push(Scope { node: n.id(), names: HashMap::new(), class: base.map(|b| (b, own)) });
            }
            "function_definition" | "lambda" => {
                let method = self.scopes.last().and_then(|s| s.class.as_ref()).map(|(b, _)| format!("{b}()"));
                if let Some(name) = n.child_by_field_name("name") {
                    self.bind(self.src(name), None);
                }
                let mut names = HashMap::new();
                for (i, p) in n.child_by_field_name("parameters").map(children).unwrap_or_default().into_iter().enumerate() {
                    let name = p.child_by_field_name("name").or_else(|| if p.kind() == "identifier" { Some(p) } else { p.named_child(0) });
                    let Some(name) = name.map(|n| self.src(n).trim_start_matches('*').to_string()) else { continue };
                    let typed = p.child_by_field_name("type").and_then(|t| t.named_child(0)).and_then(|t| self.path(t, CHAIN)).map(|t| format!("{t}()"));
                    let is_self = i == 0 && name == "self";
                    names.insert(name, if is_self { method.clone() } else { typed });
                }
                self.scopes.push(Scope { node: n.id(), names, class: None });
            }
            "call" => {
                let Some(f) = n.child_by_field_name("function") else { return };
                let Some(path) = self.path(f, CHAIN) else { return };
                let mut call = Call::default();
                match n.child_by_field_name("arguments") {
                    Some(a) if a.kind() == "argument_list" => {
                        for x in children(a) {
                            match x.kind() {
                                "keyword_argument" => call.keywords.extend(x.child_by_field_name("name").map(|k| self.src(k).to_string())),
                                "list_splat" | "dictionary_splat" => call.spread = true,
                                "comment" => {}
                                _ => call.positional += 1,
                            }
                        }
                    }
                    // `f(x for x in y)`
                    _ => call.positional = 1,
                }
                self.seen.insert(f.id());
                let at = f.child_by_field_name("attribute").unwrap_or(f);
                self.add(path, UseKind::Call(call), at);
            }
            "attribute" => {
                if let Some(o) = n.child_by_field_name("object") {
                    let whole = self.path(n, CHAIN);
                    let known = self.seen.contains(&n.id());
                    if whole.is_some() {
                        self.seen.insert(o.id());
                    }
                    if let (Some(p), Some(a), false) = (whole, n.child_by_field_name("attribute"), known) {
                        self.add(p, UseKind::Read, a);
                    }
                }
            }
            _ => {}
        }
    }

    fn leave(&mut self, n: Node) {
        if self.scopes.len() > 1 && self.scopes.last().is_some_and(|s| s.node == n.id()) {
            self.scopes.pop();
            return;
        }
        match n.kind() {
            "assignment" => {
                let Some(l) = n.child_by_field_name("left") else { return };
                if l.kind() != "identifier" {
                    return if l.kind() != "attribute" { self.forget(l) };
                }
                let typed = n.child_by_field_name("type").and_then(|t| t.named_child(0)).and_then(|t| self.path(t, CHAIN)).map(|t| format!("{t}()"));
                let what = typed.or_else(|| n.child_by_field_name("right").and_then(|r| self.path(r, CHAIN)));
                self.bind(self.src(l), what);
            }
            "for_statement" | "for_in_clause" | "augmented_assignment" => {
                if let Some(l) = n.child_by_field_name("left").filter(|l| l.kind() != "attribute") {
                    self.forget(l);
                }
            }
            "named_expression" => {
                if let (Some(l), Some(v)) = (n.child_by_field_name("name"), n.child_by_field_name("value")) {
                    self.bind(self.src(l), self.path(v, CHAIN));
                }
            }
            // `with Client() as c`: such classes give themselves.
            "as_pattern" => {
                let target = n.child_by_field_name("alias").and_then(|a| a.named_child(0));
                if let Some(t) = target.filter(|t| t.kind() == "identifier") {
                    let what = n.named_child(0).and_then(|v| self.path(v, CHAIN));
                    self.bind(self.src(t), what);
                }
            }
            _ => {}
        }
    }
}
