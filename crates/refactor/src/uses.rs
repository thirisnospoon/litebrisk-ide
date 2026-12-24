//! Every place a name is used at, over all files: the ones that are surely the same thing and
//! the ones that only may be, with the reason. The syntax trees and the imports answer most of
//! it; a language server is asked about the type of the rest (`x.name`).

use crate::classes::{ClassId, Family};
use crate::project::{binding, has_word, Binding, Module, Project, Thing};
use futures::future::{join_all, BoxFuture, FutureExt};
use lint::Pos;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use syntax::{Node, ScopeKind, Variable};

/// Uses whose type is asked for one by one; of more, a search for references decides.
const ASK: usize = 3000;
/// Questions a server works on at a time.
const AT_ONCE: usize = 64;

/// What a type checker knows. `None`: no answer.
pub trait Types: Send + Sync {
    fn definition(&self, path: &Path, at: Pos) -> BoxFuture<'static, Option<Vec<lsp::Location>>>;
    fn references(&self, path: &Path, at: Pos) -> BoxFuture<'static, Option<Vec<lsp::Location>>>;
    /// The class named at a place, with everything it inherits from.
    fn ancestry(&self, path: &Path, at: Pos) -> BoxFuture<'static, Option<Vec<lsp::HierItem>>>;
}

impl Types for Arc<lsp::Server> {
    fn definition(&self, path: &Path, at: Pos) -> BoxFuture<'static, Option<Vec<lsp::Location>>> {
        lsp::Server::definition(self, path, at).map(Result::ok).boxed()
    }

    fn references(&self, path: &Path, at: Pos) -> BoxFuture<'static, Option<Vec<lsp::Location>>> {
        lsp::Server::references(self, path, at).map(Result::ok).boxed()
    }

    fn ancestry(&self, path: &Path, at: Pos) -> BoxFuture<'static, Option<Vec<lsp::HierItem>>> {
        let server = self.clone();
        let first = lsp::Server::prepare_hierarchy(self, path, at, false);
        async move {
            let mut out = first.await.ok()?;
            let mut i = 0;
            // A class and its bases, each once; no hierarchy is longer than this.
            while i < out.len() && out.len() < 256 {
                let above = server.types(&out[i], true).await.ok()?;
                for t in above {
                    if !out.iter().any(|o| o.path == t.path && o.at == t.at) {
                        out.push(t);
                    }
                }
                i += 1;
            }
            Some(out)
        }
        .boxed()
    }
}

/// How a place has to change when the name does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Definition,
    Use,
    Import,
    /// `from m import old` in a file that keeps its own name: becomes `new as old`.
    KeepLocal,
    /// The same the other way round: the name comes from elsewhere, `old as new`.
    KeepImported,
    /// `old=` in a call.
    Keyword,
    /// The name inside a string.
    Text,
}

impl Role {
    pub fn text(self, old: &str, new: &str) -> String {
        match self {
            Role::KeepLocal => format!("{new} as {old}"),
            Role::KeepImported => format!("{old} as {new}"),
            _ => new.to_string(),
        }
    }
}

/// Why a place is only a possible one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Why {
    /// The type of the object is not known.
    NoType,
    /// The object can be of this class or of another one.
    OtherTypes,
    /// A class that fits a protocol, or a protocol the class fits.
    Shape,
    /// A string a name can be looked up by: `getattr(x, "name")`, `patch("a.b.name")`.
    String,
    /// A library can look it up by its name: `filter(name=…)`, `"-name"`, a template.
    Lookup,
    /// A docstring or comment.
    Text,
    /// The call goes through something else (`**kwargs`, a decorator).
    Through,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Use {
    pub file: usize,
    pub range: Range<usize>,
    pub role: Role,
    /// `None`: surely the same thing.
    pub why: Option<Why>,
}

impl Use {
    pub fn sure(file: usize, range: Range<usize>, role: Role) -> Use {
        Use { file, range, role, why: None }
    }

    pub fn maybe(file: usize, range: Range<usize>, role: Role, why: Why) -> Use {
        Use { file, range, role, why: Some(why) }
    }
}

/// Sorted, each place once; a sure one wins over a possible one.
pub fn tidy(mut uses: Vec<Use>) -> Vec<Use> {
    uses.sort_by_key(|a| (a.file, a.range.start, a.why.is_some()));
    uses.dedup_by(|b, a| a.file == b.file && b.range.start < a.range.end.max(a.range.start + 1));
    uses
}

/// The identifiers of the file that are exactly `name`, in order.
pub(crate) fn occurrences<'t>(m: &'t Module, name: &str) -> Vec<Node<'t>> {
    let mut out: Vec<Node> = Vec::new();
    for i in memchr::memmem::find_iter(m.text.as_bytes(), name.as_bytes()) {
        let Some(n) = m.leaf(i) else { continue };
        if n.kind() == "identifier" && n.byte_range() == (i..i + name.len()) {
            out.push(n);
        }
    }
    out
}

/// The object of `x.name` when the node is that name.
pub(crate) fn object_of(n: Node) -> Option<Node> {
    let a = n.parent().filter(|a| a.kind() == "attribute")?;
    a.child_by_field_name("attribute").filter(|x| x.id() == n.id())?;
    a.child_by_field_name("object")
}

/// `super()` or `super(A, self)`.
fn is_super(m: &Module, n: Node) -> bool {
    n.kind() == "call" && n.child_by_field_name("function").is_some_and(|f| m.src(f) == "super")
}

/// The last name of what a call calls: `patch.object(…)` gives `object`.
pub(crate) fn callee<'a>(m: &'a Module, call: Node) -> &'a str {
    call.child_by_field_name("function").map_or("", |f| m.src(f)).rsplit('.').next().unwrap_or("").trim()
}

/// The strings of the file with the word in them: the string's node and where the word is.
pub(crate) fn in_strings<'t>(m: &'t Module, name: &str) -> Vec<(Node<'t>, Range<usize>)> {
    let bytes = m.text.as_bytes();
    let part = |i: Option<usize>| i.and_then(|i| bytes.get(i)).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_' || !b.is_ascii());
    let mut out = Vec::new();
    for i in memchr::memmem::find_iter(bytes, name.as_bytes()) {
        let r = i..i + name.len();
        if part(i.checked_sub(1)) || part(Some(r.end)) {
            continue;
        }
        let Some(n) = m.leaf(i).filter(|n| matches!(n.kind(), "string_content" | "comment")) else { continue };
        let n = if n.kind() == "comment" { n } else { n.parent().filter(|p| p.kind() == "string").unwrap_or(n) };
        out.push((n, r));
    }
    out
}

/// The text between the quotes.
pub(crate) fn content<'a>(m: &'a Module, string: Node) -> &'a str {
    let mut c = string.walk();
    let mut parts = string.named_children(&mut c).filter(|k| k.kind() == "string_content");
    match (parts.next(), parts.next()) {
        (Some(p), None) => m.src(p),
        _ => "",
    }
}

/// A string that is a statement of its own.
pub(crate) fn is_docstring(n: Node) -> bool {
    n.kind() == "comment" || n.parent().is_some_and(|p| p.kind() == "expression_statement")
}

/// The call the node is an argument of, positional or by name.
pub(crate) fn argument_of(n: Node) -> Option<Node> {
    let mut p = n.parent()?;
    if p.kind() == "keyword_argument" {
        p = p.parent()?;
    }
    p.parent().filter(|c| p.kind() == "argument_list" && c.kind() == "call")
}

/// The string is part of `__all__ = […]`, `__all__ += […]`, `__all__.extend([…])`,
/// `__all__.append("…")`, or another of the class's or module's lists of names.
pub(crate) fn in_list_of_names(m: &Module, string: Node, lists: &[&str]) -> bool {
    let mut cur = string;
    while let Some(p) = cur.parent() {
        match p.kind() {
            "list" | "tuple" | "set" | "concatenated_string" | "binary_operator" | "argument_list" | "parenthesized_expression" | "expression_list" => cur = p,
            "assignment" | "augmented_assignment" => return p.child_by_field_name("left").is_some_and(|l| lists.contains(&m.src(l))),
            "call" => {
                let f = p.child_by_field_name("function").map_or("", |f| m.src(f));
                return f.rsplit_once('.').is_some_and(|(o, how)| lists.contains(&o) && matches!(how, "append" | "extend" | "remove"));
            }
            _ => return false,
        }
    }
    false
}

/// The string is an annotation, or a type given in one: `x: "Name"`, `list["Name"]`.
fn in_annotation(m: &Module, string: Node) -> bool {
    let mut cur = string;
    while let Some(p) = cur.parent() {
        match p.kind() {
            "type" => return true,
            "subscript" if m.src(p).starts_with("Literal") || m.src(p).starts_with("typing.Literal") => return false,
            // The text of `Annotated[int, "…"]` is a note.
            "subscript" | "generic_type" if m.src(p).contains("Annotated") => return p.named_child(1).is_some_and(|f| f.id() == cur.id()) && in_annotation(m, p),
            "call" => return callee(m, p) == "cast" && p.child_by_field_name("arguments").and_then(|a| a.named_child(0)).is_some_and(|f| f.end_byte() >= string.end_byte()),
            "subscript" | "binary_operator" | "list" | "tuple" | "generic_type" | "type_parameter" | "argument_list" | "union_type" | "concatenated_string" => cur = p,
            _ => return false,
        }
    }
    false
}

/// The possible uses of a name in strings and comments. `path`: whether `a.b` in front of
/// `.name` leads to the thing.
fn text_uses(m: &Module, name: &str, class_like: bool, path: &dyn Fn(&str) -> bool) -> Vec<Use> {
    let mut out = Vec::new();
    for (s, r) in in_strings(m, name) {
        let maybe = |why| Use::maybe(m.file, r.clone(), Role::Text, why);
        if is_docstring(s) {
            out.push(maybe(Why::Text));
            continue;
        }
        let whole = content(m, s);
        if whole == name {
            let looked_up = argument_of(s).is_some_and(|c| {
                matches!(callee(m, c), "getattr" | "setattr" | "hasattr" | "delattr" | "object" | "attrgetter" | "methodcaller" | "delitem" | "multiple" | "getattr_static")
            });
            // `relationship("Name")`, `ForeignKey("Name")`.
            if looked_up || class_like && argument_of(s).is_some() {
                out.push(maybe(Why::String));
            }
        } else if !whole.is_empty() && whole.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':') || !b.is_ascii()) {
            // `"pkg.module.Name"`, `"pkg.module:Name.method"`.
            let start = r.start - (s.start_byte() + m.src(s).find(whole).unwrap_or(0)).min(r.start);
            if whole.get(..start).is_some_and(|before| before.ends_with(['.', ':']) && path(before.trim_end_matches(['.', ':']))) {
                out.push(maybe(Why::String));
            }
        }
    }
    out
}

pub(crate) enum Asked {
    Ours,
    /// Some of the types are ours, some are not.
    Both,
    Other,
    Unknown,
}

/// Looks for uses: the project's files and, when there is one, a type checker.
pub struct Finder<'a> {
    pub project: &'a Project,
    pub types: Option<&'a dyn Types>,
}

impl Finder<'_> {
    /// For every place: whether the definition its type leads to is one of `ours`.
    pub(crate) async fn ask(&self, places: &[(usize, Range<usize>)], ours: &HashMap<usize, Vec<Range<usize>>>) -> Vec<Asked> {
        let unknown = || places.iter().map(|_| Asked::Unknown).collect::<Vec<_>>();
        let Some(types) = self.types else { return unknown() };
        let hit = |l: &lsp::Location| -> bool {
            let Some(f) = self.project.file(&l.path) else { return false };
            let (Some(own), Some(m)) = (ours.get(&f), self.project.module(f)) else { return false };
            let (Some(a), Some(b)) = (m.byte(l.start), m.byte(l.end)) else { return false };
            own.iter().any(|r| r.start < b.max(a + 1) && a < r.end)
        };
        if places.len() > ASK {
            let mut refs: HashSet<(usize, usize)> = HashSet::new();
            for (f, r) in ours.iter().filter_map(|(f, r)| Some((*f, r.first()?))) {
                let Some(m) = self.project.module(f) else { continue };
                for l in types.references(&self.project.path(f), m.pos(r.start)).await.unwrap_or_default() {
                    if let Some((f, m)) = self.project.file(&l.path).and_then(|f| Some((f, self.project.module(f)?))) {
                        refs.extend(m.byte(l.end).map(|b| (f, b)));
                    }
                }
            }
            return places.iter().map(|(f, r)| if refs.contains(&(*f, r.end)) { Asked::Ours } else { Asked::Unknown }).collect();
        }
        let mut out = Vec::with_capacity(places.len());
        for some in places.chunks(AT_ONCE) {
            if self.project.cancelled() {
                return unknown();
            }
            let asked = some.iter().map(|(f, r)| {
                let at = self.project.module(*f).map(|m| m.pos(r.start));
                let q = at.map(|at| types.definition(&self.project.path(*f), at));
                async move {
                    match q {
                        Some(q) => q.await,
                        None => None,
                    }
                }
            });
            for found in join_all(asked).await {
                let found = found.unwrap_or_default();
                let n = found.iter().filter(|l| hit(l)).count();
                out.push(match n {
                    0 if found.is_empty() => Asked::Unknown,
                    0 => Asked::Other,
                    _ if n == found.len() => Asked::Ours,
                    _ => Asked::Both,
                });
            }
        }
        out
    }

    /// Turns the answers about places into uses.
    pub(crate) async fn judge(&self, places: Vec<(usize, Range<usize>)>, ours: &HashMap<usize, Vec<Range<usize>>>, out: &mut Vec<Use>) {
        let answers = self.ask(&places, ours).await;
        for ((f, r), a) in places.into_iter().zip(answers) {
            match a {
                Asked::Ours => out.push(Use::sure(f, r, Role::Use)),
                Asked::Both => out.push(Use::maybe(f, r, Role::Use, Why::OtherTypes)),
                Asked::Unknown => out.push(Use::maybe(f, r, Role::Use, Why::NoType)),
                Asked::Other => {}
            }
        }
    }

    // --- Members ------------------------------------------------------------------------

    /// The uses of a member that the classes of `family` share.
    pub async fn member(&self, family: &Family) -> Vec<Use> {
        let p = self.project;
        let name = family.name.as_str();
        let mut out = Vec::new();
        let mut ours: HashMap<usize, Vec<Range<usize>>> = HashMap::new();
        let mut files: Vec<usize> = family.defs.iter().map(|c| c.file).collect();
        files.dedup();
        out.extend(p.each(&files, |f| {
            let m = p.module(f)?;
            let defs = family.defs.iter().filter(|c| c.file == f);
            let found = defs.flat_map(|c| p.members(*c, name)).map(|r| {
                let binds = m.leaf(r.start).is_some_and(|n| n.parent().is_some_and(|p| matches!(p.kind(), "function_definition" | "class_definition" | "assignment")));
                Use::sure(f, r, if binds { Role::Definition } else { Role::Use })
            });
            Some(found.collect())
        }));
        for u in &out {
            ours.entry(u.file).or_default().push(u.range.clone());
        }
        // What the family's classes inherit from: a mixin among them may use the member.
        let above: HashSet<ClassId> = family.all.iter().flat_map(|c| p.ancestors(*c).0).collect();
        // `Some(use)`: decided; `None`: a type has to be asked for.
        let found = p.scan(&[name], |m| {
            let known = ours.get(&m.file);
            let mut v: Vec<(Range<usize>, Option<Use>)> = Vec::new();
            for n in occurrences(m, name) {
                let r = n.byte_range();
                if known.is_some_and(|k| k.contains(&r)) {
                    continue;
                }
                if let Some(o) = object_of(n) {
                    match self.object_has(m, o, family, &above) {
                        Some(true) => v.push((r.clone(), Some(Use::sure(m.file, r, Role::Use)))),
                        Some(false) => {}
                        None => v.push((r, None)),
                    }
                } else if self.names_field(m, n, family) {
                    v.push((r.clone(), Some(Use::sure(m.file, r, Role::Keyword))));
                }
            }
            for (s, r) in in_strings(m, name) {
                let own = content(m, s) == name && in_list_of_names(m, s, &["__slots__", "__match_args__"]) && m.class_around(s).is_some_and(|c| family.all.contains(&c));
                if own {
                    v.push((r.clone(), Some(Use::sure(m.file, r, Role::Text))));
                }
            }
            let path = |before: &str| self.path_things(before).iter().any(|t| matches!(t, Thing::Class(c) if family.all.contains(c)));
            v.extend(text_uses(m, name, false, &path).into_iter().map(|u| (u.range.clone(), Some(u))));
            v.into_iter().map(|(r, u)| (m.file, r, u)).collect()
        });
        let mut ask = Vec::new();
        for (f, r, u) in found {
            match u {
                Some(u) => out.push(u),
                None => ask.push((f, r)),
            }
        }
        self.judge(ask, &ours, &mut out).await;
        out.extend(self.lookups(family));
        tidy(out)
    }

    /// Whether the object has the family's member; `None`: its type has to be asked for.
    fn object_has(&self, m: &Module, o: Node, family: &Family, above: &HashSet<ClassId>) -> Option<bool> {
        let p = self.project;
        let name = family.name.as_str();
        let class = |c: ClassId| -> Option<bool> {
            if family.all.contains(&c) {
                return Some(true);
            }
            if p.provider(c, name).is_some() {
                return Some(false);
            }
            // A mixin that uses what the class it is mixed into has.
            if above.contains(&c) {
                return Some(true);
            }
            None
        };
        if is_super(m, o) {
            let c = enclosing_class(m, o)?;
            if p.ancestors(c).0.iter().any(|a| family.all.contains(a)) {
                return Some(true);
            }
            return if above.contains(&c) { None } else { Some(false) };
        }
        if o.kind() == "identifier" {
            if let Some((c, _)) = m.method_of(o, m.src(o)) {
                return class(c);
            }
        }
        let made = o.kind() == "call";
        let e = if made { o.child_by_field_name("function")? } else { o };
        if !matches!(e.kind(), "identifier" | "attribute" | "subscript") {
            return None;
        }
        let things = p.eval(m, e);
        let mut all = Vec::new();
        for t in &things {
            all.push(match t {
                Thing::Class(c) => class(*c)?,
                Thing::Module(_) if !made => false,
                _ => return None,
            });
        }
        // Several classes under one name: a type checker may know which.
        (all.windows(2).all(|w| w[0] == w[1])).then(|| all.first().copied()).flatten()
    }

    /// `Point(name=1)` for a field of a class without an `__init__` of its own, and
    /// `case Point(name=1)`.
    fn names_field(&self, m: &Module, n: Node, family: &Family) -> bool {
        let Some(k) = n.parent() else { return false };
        let of = |e: Node| self.project.eval(m, e).iter().any(|t| matches!(t, Thing::Class(c) if family.all.contains(c)));
        match k.kind() {
            "keyword_argument" if k.child_by_field_name("name").is_some_and(|x| x.id() == n.id()) => {
                let Some(f) = argument_of(k.child_by_field_name("value").unwrap_or(n)).and_then(|c| c.child_by_field_name("function")) else { return false };
                self.project.eval(m, f).iter().any(|t| matches!(t, Thing::Class(c) if family.all.contains(c) && self.project.provider(*c, "__init__").is_none()))
            }
            "keyword_pattern" => {
                let mut cur = k;
                while let Some(p) = cur.parent().filter(|p| matches!(p.kind(), "case_pattern" | "class_pattern")) {
                    if p.kind() == "class_pattern" {
                        return p.named_child(0).is_some_and(|c| c.named_child_count() == 1 && c.named_child(0).is_some_and(of) || self.dotted_class(m, c, family));
                    }
                    cur = p;
                }
                false
            }
            _ => false,
        }
    }

    fn dotted_class(&self, m: &Module, dotted: Node, family: &Family) -> bool {
        let mut parts = m.src(dotted).split('.');
        let Some(first) = parts.next() else { return false };
        let mut things = self.project.global(m.file, first);
        for part in parts {
            things = things.iter().flat_map(|t| if let Thing::Module(p) = t { self.project.member(p, part) } else { Vec::new() }).collect();
        }
        things.iter().any(|t| matches!(t, Thing::Class(c) if family.all.contains(c)))
    }

    /// What a dotted path in a string (`pkg.module.Class`) names.
    pub(crate) fn path_things(&self, path: &str) -> Vec<Thing> {
        let parts: Vec<&str> = path.split(['.', ':']).collect();
        // The longest front part that is a module.
        for k in (1..=parts.len()).rev() {
            let Some(module) = self.project.resolve_top(&parts[..k].join(".")) else { continue };
            let mut things = vec![Thing::Module(module)];
            for part in &parts[k..] {
                things = things
                    .iter()
                    .flat_map(|t| match t {
                        Thing::Module(p) => self.project.member(p, part),
                        Thing::Class(c) => self.project.nested_class(*c, part).map(Thing::Class).into_iter().collect(),
                        _ => Vec::new(),
                    })
                    .collect();
            }
            return things;
        }
        Vec::new()
    }

    // --- Names of modules ---------------------------------------------------------------

    /// The files whose module-level name `name` is the one of `file`: it, its stub, and the
    /// modules that import it under the same name.
    fn namespaces(&self, file: usize, name: &str) -> HashSet<usize> {
        let p = self.project;
        /// Where a file has the name from.
        struct From {
            file: usize,
            imports: Vec<Option<String>>,
            only: bool,
        }
        let all: Vec<From> = p.scan(&[name], |m| {
            let vars = m.variables(name);
            let mut from = From { file: m.file, imports: Vec::new(), only: true };
            match vars.iter().find(|v| v.kind == ScopeKind::Module && v.is_bound()) {
                Some(v) => {
                    for u in v.uses.iter().filter(|u| u.binds) {
                        match m.leaf(u.range.start).map(|n| binding(n, &m.text)) {
                            Some(Binding::From { dots, module, name: what, .. }) if what == name => from.imports.push(p.resolve(m.file, dots, &module)),
                            _ => from.only = false,
                        }
                    }
                }
                None => return Vec::new(),
            }
            vec![from]
        });
        // `from m import *` passes a name on without a mention of it.
        let stars = p.star_imports();
        let mut found: HashSet<usize> = p.files_of(p.module_of(file)).iter().copied().filter(|&f| f == file || all.iter().any(|a| a.file == f)).collect();
        loop {
            let has = |m: &String| p.files_of(m).iter().any(|f| found.contains(f));
            let mut more: Vec<usize> = all
                .iter()
                .filter(|a| !found.contains(&a.file) && a.only && !a.imports.is_empty() && a.imports.iter().all(|i| i.as_ref().is_some_and(&has)))
                .map(|a| a.file)
                .collect();
            if !name.starts_with('_') {
                more.extend(stars.iter().filter(|(f, m)| !found.contains(f) && has(m) && !all.iter().any(|a| a.file == *f)).map(|s| s.0));
            }
            if more.is_empty() {
                return found;
            }
            found.extend(more);
        }
    }

    /// The uses of a module-level name of `file`.
    pub async fn global(&self, file: usize, name: &str) -> Vec<Use> {
        let p = self.project;
        let spaces = self.namespaces(file, name);
        let home: HashSet<usize> = p.files_of(p.module_of(file)).iter().copied().filter(|f| spaces.contains(f)).chain([file]).collect();
        let from_ours = |m: &Module, dots: usize, module: &str| p.resolve(m.file, dots, module).is_some_and(|s| p.files_of(&s).iter().any(|f| spaces.contains(f)));
        let class_like = p.global(file, name).iter().any(|t| matches!(t, Thing::Class(_)));
        let mut ours: HashMap<usize, Vec<Range<usize>>> = HashMap::new();
        if let Some(m) = p.module(file) {
            let vars = m.variables(name);
            let bound = vars.iter().filter(|v| v.kind == ScopeKind::Module).flat_map(|v| &v.uses).filter(|u| u.binds).map(|u| u.range.clone());
            ours.insert(file, bound.collect());
        }
        // An object can only be the module where the file has the module's name.
        let modules: HashSet<&str> = spaces.iter().map(|f| p.module_of(*f).rsplit('/').next().unwrap_or("")).collect();
        // `Err`: the type has to be asked for.
        let found: Vec<Result<Use, (usize, Range<usize>)>> = p.scan(&[name], |m| {
            let mut v = Vec::new();
            let here = spaces.contains(&m.file);
            let named = modules.iter().any(|w| w.is_empty() || has_word(m.text.as_bytes(), w));
            for var in m.variables(name).iter() {
                v.extend(self.variable_uses(m, var, name, here && var.kind == ScopeKind::Module, home.contains(&m.file), &from_ours).into_iter().map(Ok));
            }
            for n in occurrences(m, name) {
                let r = n.byte_range();
                if let Some(o) = object_of(n) {
                    let things = if matches!(o.kind(), "identifier" | "attribute") { p.eval(m, o) } else { vec![Thing::Unknown] };
                    let ours = |t: &Thing| matches!(t, Thing::Module(s) if p.files_of(s).iter().any(|f| spaces.contains(f)));
                    if things.iter().any(ours) {
                        v.push(Ok(Use::sure(m.file, r, Role::Use)));
                    } else if named && o.kind() == "identifier" && things.contains(&Thing::Unknown) && self.may_be_module(m, o) {
                        v.push(Err((m.file, r)));
                    }
                } else if let Some((dots, module, alias)) = imported(m, n) {
                    // `from m import name as other`: the variables above have `other`.
                    if alias && from_ours(m, dots, &module) {
                        v.push(Ok(Use::sure(m.file, r, Role::Import)));
                    }
                }
            }
            for (s, r) in in_strings(m, name) {
                let listed = here && content(m, s) == name && in_list_of_names(m, s, &["__all__"]);
                let typed = here && in_annotation(m, s) && self.is_first_name(m, r.start) && !self.shadowed(m, r.start, name);
                if listed || typed {
                    v.push(Ok(Use::sure(m.file, r, Role::Text)));
                }
            }
            let path = |before: &str| self.path_things(before).iter().any(|t| matches!(t, Thing::Module(s) if p.files_of(s).iter().any(|f| spaces.contains(f))));
            v.extend(text_uses(m, name, class_like, &path).into_iter().map(Ok));
            v
        });
        let (mut out, mut ask) = (Vec::new(), Vec::new());
        for f in found {
            match f {
                Ok(u) => out.push(u),
                Err(a) => ask.push(a),
            }
        }
        let mut asked = Vec::new();
        self.judge(ask, &ours, &mut asked).await;
        // An object of an unknown type is hardly a module: only what is known counts.
        out.extend(asked.into_iter().filter(|u| u.why.is_none()));
        tidy(out)
    }

    /// The name in front of `.name` was made by a call or passed in: `m = import_module(…)`.
    fn may_be_module(&self, m: &Module, o: Node) -> bool {
        m.method_of(o, m.src(o)).is_none()
    }

    /// The word is not behind a dot in its string.
    fn is_first_name(&self, m: &Module, at: usize) -> bool {
        !m.text[..at].ends_with('.')
    }

    /// Whether a function or class around the place has its own `name`.
    pub(crate) fn shadowed(&self, m: &Module, at: usize, name: &str) -> bool {
        m.variables(name).iter().any(|v| v.kind != ScopeKind::Module && v.is_bound() && v.scope.contains(&at))
    }

    /// The uses of one variable of a file, when it is the wanted name. `whole`: it is by the
    /// analysis of the modules. `home`: this is where the name is defined.
    fn variable_uses(&self, m: &Module, v: &Variable, name: &str, whole: bool, home: bool, from_ours: &dyn Fn(&Module, usize, &str) -> bool) -> Vec<Use> {
        // For each binding: whether it is an import of ours.
        let bindings: Vec<(Range<usize>, Binding, bool)> = v
            .uses
            .iter()
            .filter(|u| u.binds)
            .filter_map(|u| {
                let b = binding(m.leaf(u.range.start)?, &m.text);
                let ours = matches!(&b, Binding::From { dots, module, name: what, .. } if what == name && from_ours(m, *dots, module));
                Some((u.range.clone(), b, ours))
            })
            .collect();
        let pure = !bindings.is_empty() && bindings.iter().all(|b| b.2);
        if !(whole || pure) {
            // The file keeps its name; its imports of ours are changed only.
            let kept = bindings.into_iter().filter(|b| b.2 && matches!(b.1, Binding::From { alias: false, .. }));
            return kept.map(|b| Use::sure(m.file, b.0, Role::KeepLocal)).collect();
        }
        let role = |u: &syntax::NameUse| match bindings.iter().find(|b| b.0 == u.range) {
            Some((_, Binding::From { alias: false, .. } | Binding::Import { alias: false, .. }, false)) => Role::KeepImported,
            Some((_, Binding::From { .. } | Binding::Import { .. }, _)) => Role::Import,
            Some(_) if home => Role::Definition,
            _ => Role::Use,
        };
        v.uses.iter().map(|u| Use::sure(m.file, u.range.clone(), role(u))).collect()
    }
}

/// `from m import name`, `from m import name as x`: the dots, the module, and whether it gets
/// another name.
fn imported(m: &Module, n: Node) -> Option<(usize, String, bool)> {
    let d = n.parent().filter(|d| d.kind() == "dotted_name" && d.named_child_count() == 1)?;
    let p = d.parent()?;
    let (import, alias) = if p.kind() == "aliased_import" { (p.parent()?, true) } else { (p, false) };
    let module = import.child_by_field_name("module_name").filter(|x| import.kind() == "import_from_statement" && x.id() != d.id())?;
    let (dots, module) = crate::project::split_dots(&m.src(module).split_whitespace().collect::<String>());
    Some((dots, module, alias))
}

/// The class whose method the node is in, through functions inside the method.
pub(crate) fn enclosing_class(m: &Module, n: Node) -> Option<ClassId> {
    let mut cur = n;
    while let Some(p) = cur.parent() {
        if p.kind() == "function_definition" {
            if let Some(c) = m.class_around(p) {
                return Some(c);
            }
        }
        cur = p;
    }
    None
}

/// The library class a class of the project gets `name` from, for each base outside of it.
/// The second list: bases nothing could be found out about.
pub async fn in_libraries(finder: &Finder<'_>, family: &Family, name: &str) -> (Vec<String>, Vec<String>) {
    let (mut has, mut unknown) = (Vec::new(), Vec::new());
    let mut seen = HashSet::new();
    let mut files: HashMap<PathBuf, Option<(String, syntax::Tree)>> = HashMap::new();
    for o in &family.outside {
        if !seen.insert(o.name.clone()) {
            continue;
        }
        let place = finder.project.module(o.class.file).map(|m| {
            // The last name of `a.b.Base[int]`.
            let head = o.name.split(['[', '(']).next().unwrap_or("").trim_end();
            let last = head.rsplit('.').next().unwrap_or("").len();
            m.pos(o.range.start + head.len() - last)
        });
        let classes = match (finder.types, place) {
            (Some(t), Some(at)) => t.ancestry(&finder.project.path(o.class.file), at).await,
            _ => None,
        };
        let Some(classes) = classes.filter(|c| !c.is_empty()) else {
            unknown.push(o.name.clone());
            continue;
        };
        for c in classes.iter().filter(|c| c.name != "object" && finder.project.file(&c.path).is_none()) {
            let file = files.entry(c.path.clone()).or_insert_with(|| {
                let text = std::fs::read(&c.path).ok().and_then(crate::project::normal)?;
                let tree = syntax::parse_full(syntax::Lang::Python, &text, None)?;
                Some((text, tree))
            });
            let Some((text, tree)) = file else { continue };
            if class_has(tree, text, c.at, name) {
                has.push(c.name.clone());
                break;
            }
        }
    }
    (has, unknown)
}

/// Whether the class at a place of a library's file defines the name in its body.
fn class_has(tree: &syntax::Tree, text: &str, at: Pos, name: &str) -> bool {
    if !has_word(text.as_bytes(), name) {
        return false;
    }
    let line: usize = text.split_inclusive('\n').take(at.line).map(str::len).sum();
    let byte = line + text[line..].char_indices().nth(at.col).map_or(0, |c| c.0);
    let mut cur = tree.root_node().descendant_for_byte_range(byte, byte);
    while let Some(n) = cur {
        if n.kind() == "class_definition" {
            let body = n.byte_range();
            return syntax::variables(tree, text, name).iter().any(|v| v.kind == ScopeKind::Class && v.scope == body && v.is_bound());
        }
        cur = n.parent();
    }
    false
}
