//! Functions that have to keep the same parameters (a method with its overrides, overloads),
//! and the calls of them: by name, through `super()`, through another name of an import,
//! `Class(…)` for `__init__`, `partial(f, …)`.

use crate::classes::{ClassId, Family};
use crate::project::{binding, Binding, Module, Thing};
use crate::uses::{argument_of, callee, content, in_strings, object_of, tidy, Finder, Role, Use, Why};
use std::collections::HashSet;
use std::ops::Range;
use syntax::{Node, ScopeKind};

/// A function by its file and the byte its name is at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FuncId {
    pub file: usize,
    pub at: usize,
}

/// Functions changed together.
#[derive(Clone, Debug)]
pub struct Group {
    pub name: String,
    pub defs: Vec<FuncId>,
    /// Of methods.
    pub family: Option<Family>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallSite {
    pub file: usize,
    /// The whole call.
    pub range: Range<usize>,
    /// `None`: surely a call of these functions.
    pub why: Option<Why>,
    /// The receiver fills the first parameter.
    pub bound: bool,
    /// `partial(f, …)`: the arguments after the first are for the function.
    pub partial: bool,
}

impl Module {
    /// The `def` whose name is at `at`.
    pub fn func_node(&self, at: usize) -> Option<Node<'_>> {
        self.leaf(at)?.parent().filter(|p| p.kind() == "function_definition" && p.child_by_field_name("name").is_some_and(|n| n.start_byte() == at))
    }

    pub fn params(&self, at: usize) -> Vec<syntax::signature::Param> {
        syntax::signature::definition_at(&self.tree, &self.text, at).map(|d| d.params).unwrap_or_default()
    }

    /// The parameter's name in the header of a `def`.
    pub fn param_range(&self, at: usize, name: &str) -> Option<Range<usize>> {
        let list = self.func_node(at)?.child_by_field_name("parameters")?;
        self.variables(name)
            .iter()
            .flat_map(|v| &v.uses)
            .find(|u| u.binds && list.byte_range().contains(&u.range.start) && self.leaf(u.range.start).is_some_and(|n| binding(n, &self.text) == Binding::Parameter && def_of_parameter(n) == Some(at)))
            .map(|u| u.range.clone())
    }
}

/// The byte of the name of the `def` whose parameter the identifier is.
pub fn def_of_parameter(n: Node) -> Option<usize> {
    let mut cur = n;
    while let Some(p) = cur.parent() {
        match p.kind() {
            "parameters" => return p.parent()?.child_by_field_name("name").map(|n| n.start_byte()),
            "typed_parameter" | "default_parameter" | "typed_default_parameter" | "list_splat_pattern" | "dictionary_splat_pattern" => cur = p,
            _ => return None,
        }
    }
    None
}

impl Finder<'_> {
    /// The functions to change with the one at `f`: definitions of the same name in the same
    /// place (overloads, `if`/`else`), and for a method its overrides; with `whole` also what
    /// it overrides.
    pub fn group(&self, f: FuncId, whole: bool) -> Option<Group> {
        let p = self.project;
        let m = p.module(f.file)?;
        let node = m.func_node(f.at)?;
        let name = m.src(m.leaf(f.at)?).to_string();
        let mut defs = Vec::new();
        let family = m.class_around(node).map(|c| p.family(&[c], &name, whole));
        match &family {
            Some(family) => {
                for c in &family.defs {
                    let Some(m) = p.module(c.file) else { continue };
                    let at = p.members(*c, &name).into_iter().map(|r| r.start).filter(|&at| m.func_node(at).is_some());
                    defs.extend(at.map(|at| FuncId { file: c.file, at }));
                }
            }
            None => {
                let vars = m.variables(&name);
                let own = vars.iter().find(|v| v.uses.iter().any(|u| u.range.start == f.at))?;
                defs.extend(own.uses.iter().filter(|u| u.binds && m.func_node(u.range.start).is_some()).map(|u| FuncId { file: f.file, at: u.range.start }));
                if own.kind == ScopeKind::Module {
                    // The stub of the module, or the module of the stub.
                    for &other in p.files_of(p.module_of(f.file)).iter().filter(|&&o| o != f.file) {
                        let Some(m) = p.module(other) else { continue };
                        let vars = m.variables(&name);
                        let uses = vars.iter().filter(|v| v.kind == ScopeKind::Module).flat_map(|v| &v.uses);
                        defs.extend(uses.filter(|u| u.binds && m.func_node(u.range.start).is_some()).map(|u| FuncId { file: other, at: u.range.start }));
                    }
                }
            }
        }
        defs.sort_unstable();
        defs.dedup();
        Some(Group { name, defs, family })
    }

    /// The calls of the functions.
    pub async fn calls(&self, g: &Group) -> Vec<CallSite> {
        self.calls_among(&self.group_uses(g).await, g).await
    }

    /// The uses of the functions.
    pub(crate) async fn group_uses(&self, g: &Group) -> Vec<Use> {
        let p = self.project;
        match &g.family {
            Some(family) => self.member(family).await,
            None => {
                let Some(f) = g.defs.first() else { return Vec::new() };
                let local = p.module(f.file).and_then(|m| {
                    let vars = m.variables(&g.name);
                    let v = vars.iter().find(|v| v.uses.iter().any(|u| u.range.start == f.at))?;
                    (v.kind != ScopeKind::Module).then(|| v.uses.iter().map(|u| Use::sure(f.file, u.range.clone(), Role::Use)).collect::<Vec<_>>())
                });
                match local {
                    Some(u) => u,
                    None => self.under_any_name(f.file, &g.name).await,
                }
            }
        }
    }

    pub(crate) async fn calls_among(&self, uses: &[Use], g: &Group) -> Vec<CallSite> {
        let mut out: Vec<CallSite> = Vec::new();
        self.sites(uses, g, &mut out);
        if let Some(family) = g.family.as_ref().filter(|_| matches!(g.name.as_str(), "__init__" | "__new__")) {
            self.made(family, &mut out).await;
        }
        out.sort_by_key(|a| (a.file, a.range.start, a.range.end, a.why.is_some()));
        out.dedup_by(|b, a| a.file == b.file && a.range == b.range);
        out
    }

    /// The uses of a module-level name, also under the names imports give it.
    pub async fn under_any_name(&self, file: usize, name: &str) -> Vec<Use> {
        let mut out = Vec::new();
        let mut todo = vec![(file, name.to_string())];
        let mut seen: HashSet<(usize, String)> = HashSet::new();
        while let Some((file, name)) = todo.pop() {
            if !seen.insert((file, name.clone())) || self.project.cancelled() {
                continue;
            }
            for u in self.global(file, &name).await {
                // Most uses are not imports: their files need not be looked into again.
                if !matches!(u.role, Role::KeepLocal | Role::Import) {
                    out.push(u);
                    continue;
                }
                let Some(m) = self.project.module(u.file) else { continue };
                if u.role == Role::KeepLocal {
                    // The name is of several things there.
                    let vars = m.variables(&name);
                    let v = vars.iter().find(|v| v.uses.iter().any(|x| x.range == u.range));
                    out.extend(v.into_iter().flat_map(|v| &v.uses).map(|x| Use::maybe(u.file, x.range.clone(), Role::Use, Why::OtherTypes)));
                    continue;
                }
                let alias = m.leaf(u.range.start).and_then(|n| n.parent()?.parent()).filter(|a| a.kind() == "aliased_import");
                if let Some(a) = alias.and_then(|a| a.child_by_field_name("alias")).filter(|a| a.start_byte() != u.range.start) {
                    let other = m.src(a);
                    let vars = m.variables(other);
                    match vars.iter().find(|v| v.uses.iter().any(|x| x.range == a.byte_range())) {
                        Some(v) if v.kind == ScopeKind::Module => todo.push((u.file, other.to_string())),
                        Some(v) => out.extend(v.uses.iter().map(|x| Use::sure(u.file, x.range.clone(), Role::Use))),
                        None => {}
                    }
                }
                out.push(u);
            }
        }
        tidy(out)
    }

    /// The calls among uses of a function's name.
    fn sites(&self, uses: &[Use], g: &Group, out: &mut Vec<CallSite>) {
        for u in uses.iter().filter(|u| matches!(u.role, Role::Use)) {
            let Some(m) = self.project.module(u.file) else { continue };
            let Some(n) = m.leaf(u.range.start) else { continue };
            let object = object_of(n);
            let bound = g.family.is_some() && !object.is_some_and(|o| self.is_class(&m, o) && !self.is_classmethod(g));
            out.extend(site(&m, if object.is_some() { n.parent().unwrap_or(n) } else { n }, u.file, u.why, bound));
        }
    }

    /// The object is a class and not an instance of one: `Base.method(self, 1)`.
    fn is_class(&self, m: &Module, o: Node) -> bool {
        matches!(o.kind(), "identifier" | "attribute" | "subscript") && self.project.eval(m, o).iter().any(|t| matches!(t, Thing::Class(_)))
    }

    fn is_classmethod(&self, g: &Group) -> bool {
        let first = g.defs.first().and_then(|f| Some((self.project.module(f.file)?, f.at)));
        first.is_some_and(|(m, at)| m.func_node(at).is_some_and(|n| m.decorators(n).iter().any(|d| d == "classmethod")))
    }

    /// The first parameter of a method is not among the arguments of its calls.
    pub fn takes_self(&self, f: FuncId) -> bool {
        let Some(m) = self.project.module(f.file) else { return false };
        let Some(n) = m.func_node(f.at) else { return false };
        m.class_around(n).is_some() && !m.decorators(n).iter().any(|d| d == "staticmethod")
    }

    /// The calls that make instances of the classes that get this `__init__`.
    async fn made(&self, family: &Family, out: &mut Vec<CallSite>) {
        let p = self.project;
        let mut classes: Vec<ClassId> = family.all.iter().copied().filter(|c| p.provider(*c, &family.name).is_some_and(|k| family.defs.contains(&k))).collect();
        classes.sort_unstable();
        for c in &classes {
            for u in self.class_uses(*c).await.into_iter().filter(|u| u.role == Role::Use) {
                let Some(m) = p.module(u.file) else { continue };
                let Some(n) = m.leaf(u.range.start) else { continue };
                out.extend(site(&m, if object_of(n).is_some() { n.parent().unwrap_or(n) } else { n }, u.file, u.why, true));
            }
            // `cls(…)`, `type(self)(…)`, `self.__class__(…)`.
            let Some(m) = p.module(c.file) else { continue };
            let Some(body) = m.class_node(c.at) else { continue };
            for n in calls_in(body) {
                let Some(f) = n.child_by_field_name("function") else { continue };
                let own = match f.kind() {
                    "identifier" => {
                        let method = m.method_of(f, m.src(f));
                        method.is_some_and(|(k, def)| k == *c && m.decorators(def).iter().any(|d| d == "classmethod"))
                    }
                    "call" => callee(&m, f) == "type" && enclosing(&m, n) == Some(*c),
                    "attribute" => m.src(f).ends_with(".__class__") && enclosing(&m, n) == Some(*c),
                    _ => false,
                };
                if own {
                    out.push(CallSite { file: c.file, range: n.byte_range(), why: None, bound: true, partial: false });
                }
            }
        }
    }

    /// Where a class is used, a nested one too.
    pub async fn class_uses(&self, c: ClassId) -> Vec<Use> {
        let p = self.project;
        let Some(m) = p.module(c.file) else { return Vec::new() };
        let name = p.class_name(c);
        let vars = m.variables(&name);
        let Some(v) = vars.iter().find(|v| v.uses.iter().any(|u| u.range.start == c.at)) else { return Vec::new() };
        match v.kind {
            ScopeKind::Module => self.under_any_name(c.file, &name).await,
            ScopeKind::Function => v.uses.iter().map(|u| Use::sure(c.file, u.range.clone(), Role::Use)).collect(),
            ScopeKind::Class => match m.class_node(c.at).and_then(|n| m.class_around(n)) {
                Some(outer) => self.member(&p.family(&[outer], &name, false)).await,
                None => Vec::new(),
            },
        }
    }

    // --- A parameter's name -------------------------------------------------------------

    /// The uses of a parameter of the group's functions: in them, and `name=` in calls. The
    /// second value counts the calls that pass `**mapping`, which may have the name too.
    pub async fn parameter(&self, g: &Group, name: &str) -> (Vec<Use>, usize) {
        let p = self.project;
        let mut out = Vec::new();
        let mut by_keyword = false;
        for f in &g.defs {
            let Some(m) = p.module(f.file) else { continue };
            let Some(at) = m.param_range(f.at, name) else { continue };
            by_keyword |= keyword_allowed(&m.params(f.at), name);
            out.extend(in_function(&m, f.at, &at, name));
        }
        let mut open = 0;
        if by_keyword {
            for c in self.calls(g).await {
                let Some(m) = p.module(c.file) else { continue };
                let Some(call) = node_at(&m, &c.range, "call") else { continue };
                let (found, splat) = keyword_in(&m, call, name);
                open += usize::from(splat && found.is_none());
                if let Some(r) = found {
                    let role = if m.text.get(r.end..).is_some_and(|t| t.trim_start().starts_with('=')) { Role::Keyword } else { Role::Text };
                    out.push(Use { file: c.file, range: r, role, why: c.why });
                }
            }
        }
        // What a decorator says about the parameter by its name.
        for f in &g.defs {
            let Some(m) = p.module(f.file) else { continue };
            if m.param_range(f.at, name).is_some() {
                out.extend(in_decorators(&m, f.at, name));
            }
        }
        (tidy(out), open)
    }
}

/// The uses of a parameter inside its function: the header, the body, the docstring.
pub(crate) fn in_function(m: &Module, def: usize, param: &Range<usize>, name: &str) -> Vec<Use> {
    let vars = m.variables(name);
    let own = vars.iter().find(|v| v.uses.iter().any(|u| u.range == *param));
    let mut out: Vec<Use> = own
        .into_iter()
        .flat_map(|v| &v.uses)
        .map(|u| Use::sure(m.file, u.range.clone(), if u.range == *param { Role::Definition } else { Role::Use }))
        .collect();
    let documented = syntax::documented_param(&m.tree, &m.text, def, name);
    out.extend(documented.iter().map(|r| Use::sure(m.file, r.clone(), Role::Text)));
    if let Some(body) = m.func_node(def).map(|n| n.byte_range()) {
        let told = in_strings(m, name).into_iter().filter(|(s, r)| body.contains(&r.start) && !documented.contains(r) && (s.kind() == "comment" || s.parent().is_some_and(|p| p.kind() == "expression_statement")));
        out.extend(told.map(|(_, r)| Use::maybe(m.file, r, Role::Text, Why::Text)));
    }
    out
}

/// `parametrize("name, other", …)` for certain; another decorator's string only maybe
/// (`@click.option("--name")`).
pub(crate) fn in_decorators(m: &Module, def: usize, name: &str) -> Vec<Use> {
    let Some(outer) = m.func_node(def).and_then(|n| n.parent()).filter(|p| p.kind() == "decorated_definition") else { return Vec::new() };
    let mut out = Vec::new();
    for (s, r) in in_strings(m, name) {
        let mut cur = s;
        while let Some(p) = cur.parent().filter(|p| p.id() != outer.id()) {
            cur = p;
        }
        if cur.kind() != "decorator" || cur.parent().is_none_or(|p| p.id() != outer.id()) {
            continue;
        }
        let call = cur.named_child(0).filter(|c| c.kind() == "call");
        let how = call.map_or("", |c| callee(m, c));
        let named = call.and_then(|c| c.child_by_field_name("arguments")).is_some_and(|a| {
            let mut w = a.walk();
            let args: Vec<Node> = a.named_children(&mut w).filter(|k| k.kind() != "comment").collect();
            let names = args.iter().enumerate().any(|(i, k)| {
                let key = k.child_by_field_name("name").map_or("", |n| m.src(n));
                (i == 0 && k.kind() != "keyword_argument" || matches!(key, "argnames" | "indirect")) && k.byte_range().contains(&r.start)
            });
            names
        });
        let listed = content(m, s).split(',').any(|w| w.trim() == name);
        out.push(if how == "parametrize" && named && listed { Use::sure(m.file, r, Role::Text) } else { Use::maybe(m.file, r, Role::Text, Why::String) });
    }
    out
}

/// Whether calls can give the parameter by its name.
fn keyword_allowed(params: &[syntax::signature::Param], name: &str) -> bool {
    use syntax::signature::ParamKind;
    let only = params.iter().position(|p| p.kind == ParamKind::Separator && p.name == "/");
    params.iter().position(|p| p.name == name && matches!(p.kind, ParamKind::Plain | ParamKind::KeywordOnly)).is_some_and(|i| only.is_none_or(|o| i > o))
}

/// `name=` among the arguments, or `**{"name": …}`; and whether a mapping is passed.
fn keyword_in(m: &Module, call: Node, name: &str) -> (Option<Range<usize>>, bool) {
    let Some(args) = call.child_by_field_name("arguments") else { return (None, false) };
    let mut splat = false;
    let mut w = args.walk();
    for a in args.named_children(&mut w) {
        match a.kind() {
            "keyword_argument" => {
                if let Some(k) = a.child_by_field_name("name").filter(|k| m.src(*k) == name) {
                    return (Some(k.byte_range()), splat);
                }
            }
            "dictionary_splat" => {
                splat = true;
                let Some(d) = a.named_child(0).filter(|d| d.kind() == "dictionary") else { continue };
                let mut w = d.walk();
                let key = d.named_children(&mut w).filter_map(|p| p.child_by_field_name("key")).find(|k| k.kind() == "string" && content(m, *k) == name);
                if let Some(k) = key {
                    let at = k.start_byte() + m.src(k).find(name).unwrap_or(0);
                    return (Some(at..at + name.len()), splat);
                }
                splat = d.named_child_count() == 0;
            }
            _ => {}
        }
    }
    (None, splat)
}

/// The call an expression is the callee of, or the `partial` it is given to.
fn site(m: &Module, e: Node, file: usize, why: Option<Why>, bound: bool) -> Option<CallSite> {
    let mut e = e;
    // `f[int](x)`, `(f)(x)`.
    while let Some(p) = e.parent().filter(|p| p.kind() == "parenthesized_expression" || p.kind() == "subscript" && p.child_by_field_name("value").is_some_and(|v| v.id() == e.id())) {
        e = p;
    }
    let p = e.parent()?;
    if p.kind() == "call" && p.child_by_field_name("function").is_some_and(|f| f.id() == e.id()) {
        return Some(CallSite { file, range: p.byte_range(), why, bound, partial: false });
    }
    let c = argument_of(e).filter(|c| matches!(callee(m, *c), "partial" | "partialmethod"))?;
    let first = c.child_by_field_name("arguments").and_then(|a| a.named_child(0)).is_some_and(|a| a.id() == e.id());
    // `partialmethod(f)` gets its object later.
    first.then(|| CallSite { file, range: c.byte_range(), why, bound, partial: true })
}

/// The smallest node of a kind that is exactly the range.
pub(crate) fn node_at<'t>(m: &'t Module, r: &Range<usize>, kind: &str) -> Option<Node<'t>> {
    let mut n = m.tree.root_node().descendant_for_byte_range(r.start, r.end)?;
    while n.kind() != kind || n.byte_range() != *r {
        n = n.parent().filter(|p| p.start_byte() == r.start && p.end_byte() == r.end)?;
    }
    Some(n)
}

fn enclosing(m: &Module, n: Node) -> Option<ClassId> {
    crate::uses::enclosing_class(m, n)
}

fn calls_in(n: Node) -> Vec<Node> {
    let mut out = Vec::new();
    let mut stack = vec![n];
    while let Some(n) = stack.pop() {
        if n.kind() == "call" {
            out.push(n);
        }
        let mut w = n.walk();
        stack.extend(n.named_children(&mut w));
    }
    out
}

/// Uses of names bound in a function only.
pub(crate) fn local_uses(m: &Module, at: usize) -> Vec<Use> {
    let Some(n) = m.ident(at) else { return Vec::new() };
    let vars = m.variables(m.src(n));
    let own = vars.iter().find(|v| v.uses.iter().any(|u| u.range == n.byte_range()));
    own.into_iter().flat_map(|v| &v.uses).map(|u| Use::sure(m.file, u.range.clone(), if u.binds { Role::Definition } else { Role::Use })).collect()
}
