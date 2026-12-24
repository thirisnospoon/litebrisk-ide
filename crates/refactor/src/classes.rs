//! Classes across files: what each inherits from, what inherits from it, and the group of
//! methods that share a name and have to change together.

use crate::project::{lock, Module, Project, Thing};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use syntax::{Node, ScopeKind};

/// Levels of inheritance followed.
const LEVELS: usize = 64;

/// A class of the project: its file and the byte its name is at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ClassId {
    pub file: usize,
    pub at: usize,
}

/// A base of a class as written, and what it stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Base {
    pub range: Range<usize>,
    pub things: Vec<Thing>,
}

/// A base whose code is not in the project.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Outside {
    pub class: ClassId,
    /// Where the class names it.
    pub range: Range<usize>,
    /// As written.
    pub name: String,
}

/// Definitions of one member name that belong together.
#[derive(Clone, Debug, Default)]
pub struct Family {
    pub name: String,
    /// The classes that define it and change.
    pub defs: BTreeSet<ClassId>,
    /// Every class that gets the member from them: these and what inherits from them.
    pub all: HashSet<ClassId>,
    /// The definitions above and beside the ones asked for: renaming those too is asked.
    pub related: Vec<ClassId>,
    pub outside: Vec<Outside>,
}

impl Module {
    /// The class statement whose name is at `at`.
    pub fn class_node(&self, at: usize) -> Option<Node<'_>> {
        self.leaf(at)?.parent().filter(|p| p.kind() == "class_definition")
    }

    /// The innermost class whose body holds the node, not through a function in between.
    pub fn class_around(&self, n: Node) -> Option<ClassId> {
        let mut cur = n;
        while let Some(p) = cur.parent() {
            match p.kind() {
                "class_definition" if p.child_by_field_name("body").is_some_and(|b| b.id() == cur.id()) => {
                    return Some(ClassId { file: self.file, at: p.child_by_field_name("name")?.start_byte() })
                }
                "function_definition" if p.child_by_field_name("body").is_some_and(|b| b.id() == cur.id()) => return None,
                _ => cur = p,
            }
        }
        None
    }

    /// The classes of the file by the bytes of their names, also nested ones.
    pub fn classes(&self) -> Vec<ClassId> {
        let mut out = Vec::new();
        let mut stack = vec![self.tree.root_node()];
        while let Some(n) = stack.pop() {
            if n.kind() == "class_definition" {
                out.extend(n.child_by_field_name("name").map(|n| ClassId { file: self.file, at: n.start_byte() }));
            }
            // Expressions have no classes in them.
            if is_block(n.kind()) {
                let mut c = n.walk();
                stack.extend(n.named_children(&mut c));
            }
        }
        out.sort_unstable();
        out
    }

    /// The method around `n` and the class it is in: through functions and lambdas inside the
    /// method that do not take the name `me` for themselves.
    pub fn method_of<'t>(&self, n: Node<'t>, me: &str) -> Option<(ClassId, Node<'t>)> {
        let mut cur = n;
        while let Some(p) = cur.parent() {
            if p.kind() == "function_definition" {
                let first = first_parameter(p);
                if let Some(class) = self.class_around(p) {
                    let ok = first.is_some_and(|f| self.src(f) == me) && !self.decorators(p).iter().any(|d| d == "staticmethod");
                    return ok.then_some((class, p));
                }
            }
            if p.kind() == "class_definition" {
                return None;
            }
            cur = p;
        }
        None
    }

    /// The decorators of a `def` or `class`, without `@` and arguments.
    pub fn decorators(&self, def: Node) -> Vec<String> {
        let Some(outer) = def.parent().filter(|p| p.kind() == "decorated_definition") else { return Vec::new() };
        let mut c = outer.walk();
        outer
            .named_children(&mut c)
            .filter(|d| d.kind() == "decorator")
            .filter_map(|d| d.named_child(0))
            .map(|e| self.src(if e.kind() == "call" { e.child_by_field_name("function").unwrap_or(e) } else { e }).to_string())
            .collect()
    }
}

/// Nodes that can hold statements.
pub(crate) fn is_block(k: &str) -> bool {
    matches!(
        k,
        "module" | "block" | "decorated_definition" | "class_definition" | "function_definition" | "if_statement" | "elif_clause" | "else_clause" | "try_statement"
            | "except_clause" | "finally_clause" | "with_statement" | "for_statement" | "while_statement" | "match_statement" | "case_clause" | "ERROR"
    )
}

/// The name of the first parameter.
pub(crate) fn first_parameter(def: Node) -> Option<Node> {
    let p = def.child_by_field_name("parameters")?.named_child(0)?;
    match p.kind() {
        "identifier" => Some(p),
        "typed_parameter" => p.named_child(0).filter(|n| n.kind() == "identifier"),
        "default_parameter" | "typed_default_parameter" => p.child_by_field_name("name"),
        _ => None,
    }
}

impl Project {
    pub fn class_name(&self, c: ClassId) -> String {
        self.module(c.file).and_then(|m| Some(m.src(m.leaf(c.at)?).to_string())).unwrap_or_default()
    }

    pub(crate) fn nested_class(&self, c: ClassId, name: &str) -> Option<ClassId> {
        let m = self.module(c.file)?;
        let body = m.class_node(c.at)?.byte_range();
        let vars = m.variables(name);
        let v = vars.iter().find(|v| v.kind == ScopeKind::Class && v.scope == body)?;
        let at = v.uses.iter().find(|u| u.binds && m.class_node(u.range.start).is_some())?.range.start;
        Some(ClassId { file: c.file, at })
    }

    /// The bases of a class.
    pub fn bases(&self, c: ClassId) -> Arc<Vec<Base>> {
        if let Some(b) = lock(&self.supers).get(&c) {
            return b.clone();
        }
        let found = self.module(c.file).map(|m| {
            let Some(list) = m.class_node(c.at).and_then(|n| n.child_by_field_name("superclasses")) else { return Vec::new() };
            let mut w = list.walk();
            let bases = list.named_children(&mut w).filter(|b| !matches!(b.kind(), "comment" | "keyword_argument" | "dictionary_splat"));
            bases.map(|b| Base { range: b.byte_range(), things: self.eval(&m, b) }).collect()
        });
        let found = Arc::new(found.unwrap_or_default());
        lock(&self.supers).insert(c, found.clone());
        found
    }

    /// The project's classes a class inherits from, nearest first, and the bases that are not
    /// in the project.
    pub fn ancestors(&self, c: ClassId) -> (Vec<ClassId>, Vec<Outside>) {
        let (mut out, mut outside, mut seen) = (Vec::new(), Vec::new(), HashSet::from([c]));
        let mut level = vec![c];
        for _ in 0..LEVELS {
            let mut next = Vec::new();
            for k in level {
                for b in self.bases(k).iter() {
                    for t in &b.things {
                        match t {
                            Thing::Class(p) => {
                                if seen.insert(*p) {
                                    out.push(*p);
                                    next.push(*p);
                                }
                            }
                            Thing::Outside(n) if is_plain_base(n) => {}
                            _ => {
                                let name = self.module(k.file).and_then(|m| m.text.get(b.range.clone()).map(str::to_string)).unwrap_or_default();
                                let o = Outside { class: k, range: b.range.clone(), name };
                                if !outside.contains(&o) {
                                    outside.push(o);
                                }
                            }
                        }
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            level = next;
        }
        (out, outside)
    }

    /// The classes that inherit from any of `of`, through any number of classes. Files are read
    /// only where the class's name can be, or a name it was given by an import or assignment.
    pub fn descendants(&self, of: &[ClassId]) -> Vec<ClassId> {
        let mut found: HashSet<ClassId> = of.iter().copied().collect();
        let mut out = Vec::new();
        let mut words: HashSet<String> = HashSet::new();
        let mut level: Vec<String> = of.iter().map(|c| self.class_name(*c)).collect();
        while !level.is_empty() && !self.cancelled() {
            level.retain(|w| !w.is_empty() && words.insert(w.clone()));
            level.sort();
            level.dedup();
            if level.is_empty() {
                break;
            }
            let names: Vec<&str> = level.iter().map(String::as_str).collect();
            // Every class whose bases use one of the names, and the names' other names.
            let hits: Vec<(Option<ClassId>, String)> = self.scan(&names, |m| {
                let mut v = Vec::new();
                for c in m.classes() {
                    let Some(args) = m.class_node(c.at).and_then(|n| n.child_by_field_name("superclasses")) else { continue };
                    let used = m.src(args);
                    if names.iter().any(|w| crate::project::has_word(used.as_bytes(), w)) {
                        // Kept for the loop below: here several threads work them out.
                        self.bases(c);
                        v.push((Some(c), String::new()));
                    }
                }
                v.extend(self.other_names(m, &names, &found).into_iter().map(|n| (None, n)));
                v
            });
            let mut next = Vec::new();
            // Classes of one file inherit from each other: until nothing is added.
            let candidates: Vec<ClassId> = hits.iter().filter_map(|h| h.0).collect();
            next.extend(hits.into_iter().filter(|h| h.0.is_none()).map(|h| h.1));
            loop {
                let mut added = false;
                for &c in &candidates {
                    if !found.contains(&c) && self.bases(c).iter().any(|b| b.things.iter().any(|t| matches!(t, Thing::Class(p) if found.contains(p)))) {
                        found.insert(c);
                        out.push(c);
                        next.push(self.class_name(c));
                        added = true;
                    }
                }
                if !added {
                    break;
                }
            }
            level = next;
        }
        out
    }

    /// Names the file gives to one of `classes`, written as one of `names`:
    /// `from m import Base as Root`, `Root = Base`. What the name means is looked at: a short
    /// one (`C`, `cls`) is something else in most files, and has more names there.
    fn other_names(&self, m: &Module, names: &[&str], classes: &HashSet<ClassId>) -> Vec<String> {
        let mut out = Vec::new();
        for name in names {
            for i in memchr::memmem::find_iter(m.text.as_bytes(), name.as_bytes()) {
                let Some(n) = m.leaf(i).filter(|n| n.kind() == "identifier" && n.start_byte() == i && m.src(*n) == *name) else { continue };
                let mut cur = n;
                while let Some(p) = cur.parent().filter(|p| matches!(p.kind(), "attribute" | "dotted_name")) {
                    cur = p;
                }
                let Some(p) = cur.parent() else { continue };
                let other = match p.kind() {
                    "aliased_import" => p.child_by_field_name("alias"),
                    "assignment" if p.child_by_field_name("right").is_some_and(|r| r.id() == cur.id()) => p.child_by_field_name("left").filter(|l| l.kind() == "identifier"),
                    _ => None,
                };
                let Some(other) = other.filter(|o| m.src(*o) != *name) else { continue };
                if self.eval(m, other).iter().any(|t| matches!(t, Thing::Class(c) if classes.contains(c))) {
                    out.push(m.src(other).to_string());
                }
            }
        }
        out
    }

    /// Where a class itself defines `name`: in its body, or as `self.name = …` in its methods.
    /// Uses of the name in the body (`@name.setter`, `other = name`) are given too.
    pub fn members(&self, c: ClassId, name: &str) -> Vec<Range<usize>> {
        let Some(m) = self.module(c.file) else { return Vec::new() };
        let Some(node) = m.class_node(c.at) else { return Vec::new() };
        let body = node.byte_range();
        let mut out: Vec<Range<usize>> = Vec::new();
        if let Some(v) = m.variables(name).iter().find(|v| v.kind == ScopeKind::Class && v.scope == body && v.is_bound()) {
            out.extend(v.uses.iter().map(|u| u.range.clone()));
        }
        out.extend(self.set_on_self(&m, c, name));
        out.sort_by_key(|r| r.start);
        out
    }

    fn set_on_self(&self, m: &Module, c: ClassId, name: &str) -> Vec<Range<usize>> {
        let Some(node) = m.class_node(c.at) else { return Vec::new() };
        let mut out = Vec::new();
        for i in memchr::memmem::find_iter(m.src(node).as_bytes(), name.as_bytes()) {
            let at = node.start_byte() + i;
            let Some(n) = m.leaf(at).filter(|n| n.kind() == "identifier" && n.start_byte() == at && m.src(*n) == name) else { continue };
            let Some(a) = n.parent().filter(|a| a.kind() == "attribute" && is_target(*a)) else { continue };
            let Some(o) = a.child_by_field_name("object").filter(|o| o.kind() == "identifier" && o.id() != n.id()) else { continue };
            if m.method_of(a, m.src(o)).is_some_and(|(k, _)| k == c) {
                out.push(n.byte_range());
            }
        }
        out
    }

    pub fn defines(&self, c: ClassId, name: &str) -> bool {
        !self.members(c, name).is_empty()
    }

    /// Every class of the project that defines `name` itself.
    fn defining(&self, name: &str) -> Vec<ClassId> {
        self.scan(&[name], |m| m.classes().into_iter().filter(|c| self.defines(*c, name)).collect())
    }

    /// The nearest class an instance of `c` gets `name` from.
    pub fn provider(&self, c: ClassId, name: &str) -> Option<ClassId> {
        std::iter::once(c).chain(self.ancestors(c).0).find(|k| self.defines(*k, name))
    }

    /// Every definition of `name` that has to change with those of `seeds`: overrides below,
    /// what they override above, and definitions that meet in a class inheriting from both.
    /// With `whole` false only the seeds and what is below them.
    pub fn family(&self, seeds: &[ClassId], name: &str, whole: bool) -> Family {
        let mut f = Family { name: name.to_string(), ..Family::default() };
        // Found once on all threads: a base can have thousands of classes below it.
        let defining: HashSet<ClassId> = self.defining(name).into_iter().collect();
        let mut todo: Vec<ClassId> = seeds.to_vec();
        let mut near: HashSet<ClassId> = HashSet::new();
        let mut above: HashMap<ClassId, Vec<ClassId>> = HashMap::new();
        let mut first = true;
        while !todo.is_empty() && !self.cancelled() {
            todo.sort_unstable();
            todo.dedup();
            let below = self.descendants(&todo);
            let mut next = Vec::new();
            let group: Vec<ClassId> = todo.iter().copied().chain(below).collect();
            for &k in &group {
                if !f.all.insert(k) && !first {
                    continue;
                }
                let (ancestors, outside) = self.ancestors(k);
                for o in outside {
                    if !f.outside.contains(&o) {
                        f.outside.push(o);
                    }
                }
                above.insert(k, ancestors);
                if defining.contains(&k) {
                    f.defs.insert(k);
                    if first {
                        near.insert(k);
                    }
                }
            }
            for k in &group {
                for a in above.get(k).into_iter().flatten() {
                    if !f.all.contains(a) && defining.contains(a) && !next.contains(a) {
                        next.push(*a);
                    }
                }
            }
            if first && !whole {
                f.related = next;
                f.related.sort_unstable();
                return f;
            }
            first = false;
            todo = next;
        }
        f.related = f.defs.iter().filter(|d| !near.contains(d)).copied().collect();
        f
    }

    /// Protocols a class fits without inheriting from them, and classes that fit a protocol of
    /// the family, by the names of the members: `name` ties them too, and nothing says so.
    pub fn by_shape(&self, family: &Family) -> Vec<ClassId> {
        let name = family.name.as_str();
        let own: Vec<(ClassId, bool)> = family.defs.iter().map(|c| (*c, self.is_protocol(*c))).collect();
        let mut out = Vec::new();
        for c in self.defining(name) {
            if family.all.contains(&c) || self.cancelled() {
                continue;
            }
            let protocol = self.is_protocol(c);
            let fits = own.iter().any(|&(k, k_protocol)| match (protocol, k_protocol) {
                (true, false) => self.fits(k, c),
                (false, true) => self.fits(c, k),
                _ => false,
            });
            if fits {
                out.push(c);
            }
        }
        out
    }

    fn is_protocol(&self, c: ClassId) -> bool {
        self.bases(c).iter().any(|b| b.things.iter().any(|t| matches!(t, Thing::Outside(n) if n == "typing.Protocol" || n == "typing_extensions.Protocol")))
    }

    fn fits(&self, class: ClassId, protocol: ClassId) -> bool {
        let Some(m) = self.module(protocol.file) else { return false };
        let Some(p) = syntax::classes::class_at(&m.tree, &m.text, protocol.at) else { return false };
        !p.members.is_empty() && p.members.iter().all(|w| self.provider(class, &w.name).is_some())
    }
}

/// Bases that have no members of their own worth asking about.
fn is_plain_base(n: &str) -> bool {
    matches!(n, "builtins.object" | "typing.Generic" | "typing.Protocol" | "typing_extensions.Protocol" | "abc.ABC")
}

/// The attribute is assigned: `self.x = 1`, `self.x: int`, `self.a, self.b = …`, `for self.x in`.
pub(crate) fn is_target(a: Node) -> bool {
    let mut cur = a;
    while let Some(p) = cur.parent() {
        match p.kind() {
            "pattern_list" | "tuple_pattern" | "list_pattern" | "list_splat_pattern" | "as_pattern_target" => cur = p,
            "assignment" | "augmented_assignment" | "for_statement" => return p.child_by_field_name("left").is_some_and(|l| l.id() == cur.id()),
            "as_pattern" => return p.child_by_field_name("alias").is_some_and(|l| l.id() == cur.id()),
            _ => return false,
        }
    }
    false
}
