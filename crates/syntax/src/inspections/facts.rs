//! What a module says about its classes, and the classes above one through other modules.

use super::{kids, src, walk};
use crate::signature::{params_of, Param};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tree_sitter::{Node, Tree};

/// Finds the modules a file imports.
pub trait Modules {
    /// The file of `module` as `from` imports it (`a.b`, `.b`), with what it says.
    fn load(&self, from: &Path, module: &str) -> Option<(PathBuf, Arc<ModuleFacts>)>;
}

/// An `__init__`.
#[derive(Clone, Debug)]
pub struct Init {
    /// After `self`.
    pub params: Vec<Param>,
    /// Attributes of `self` it sets.
    pub sets: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ClassFacts {
    pub name: String,
    /// Bases as written, subscripts taken off.
    pub bases: Vec<String>,
    pub metaclass: Option<String>,
    pub init: Option<Init>,
    /// Names bound in the class body.
    pub names: HashSet<String>,
    /// Attributes any method sets on `self`.
    pub attributes: HashSet<String>,
    /// By method: the names it reads of `self`, calls included.
    pub reads: HashMap<String, HashSet<String>>,
    pub abstracts: BTreeSet<String>,
    /// Attributes come and go by name.
    pub dynamic: bool,
    pub slots: bool,
    /// A decorator may add anything: `dataclass` writes `__init__`.
    pub decorated: bool,
    /// Of `typing` or `builtins`: nothing to look at.
    pub empty: bool,
}

impl ClassFacts {
    /// Whether a method uses `name` of `self`.
    pub fn uses(&self, name: &str) -> bool {
        self.attributes.contains(name) || self.reads.values().any(|r| r.contains(name))
    }

    /// Whether it may have more than its text says.
    pub fn changes_names(&self) -> bool {
        self.dynamic || self.decorated
    }
}

/// Where an imported name comes from: the module, and the name in it (`None`: the module).
type Imported = (String, Option<String>);

/// The classes and imports of a module.
#[derive(Debug, Default)]
pub struct ModuleFacts {
    classes: HashMap<String, Arc<ClassFacts>>,
    imports: HashMap<String, Imported>,
    stars: Vec<String>,
    /// Names bound at the top level in any other way.
    others: HashSet<String>,
}

/// A method of a class body, or the statement it is in.
pub(super) struct Def<'t> {
    pub node: Node<'t>,
    pub decorators: Vec<Node<'t>>,
}

/// The function or class of a statement, with its decorators.
pub(super) fn def_of(n: Node) -> Option<Def> {
    match n.kind() {
        "function_definition" | "class_definition" => Some(Def { node: n, decorators: Vec::new() }),
        "decorated_definition" => Some(Def { node: n.child_by_field_name("definition")?, decorators: kids(n).into_iter().filter(|k| k.kind() == "decorator").collect() }),
        _ => None,
    }
}

/// `@a.b(c)` → `a.b`.
pub(super) fn decorator_name<'a>(d: Node, text: &'a str) -> &'a str {
    let e = d.named_child(0);
    e.map_or("", |e| if e.kind() == "call" { e.child_by_field_name("function").map_or("", |f| src(f, text)) } else { src(e, text) })
}

pub(super) fn last_part(dotted: &str) -> &str {
    dotted.rsplit('.').next().unwrap_or(dotted)
}

pub(super) fn name_of<'a>(def: Node, text: &'a str) -> &'a str {
    def.child_by_field_name("name").map_or("", |n| src(n, text))
}

/// The function definitions directly in a class body.
pub(super) fn methods<'t>(class: Node<'t>) -> Vec<Def<'t>> {
    let body = class.child_by_field_name("body").map(kids).unwrap_or_default();
    body.into_iter().filter_map(def_of).filter(|d| d.node.kind() == "function_definition").collect()
}

/// What a method calls its object, `None` for a static method or one without parameters.
pub(super) fn self_name<'a>(d: &Def, text: &'a str) -> Option<&'a str> {
    if d.decorators.iter().any(|x| matches!(decorator_name(*x, text), "staticmethod" | "classmethod")) {
        return None;
    }
    let p = kids(d.node.child_by_field_name("parameters")?).into_iter().next()?;
    let id = match p.kind() {
        "identifier" => p,
        "typed_parameter" => p.named_child(0).filter(|n| n.kind() == "identifier")?,
        _ => return None,
    };
    Some(src(id, text))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Access {
    Set,
    Read,
}

/// The attributes of the object `me` used in `body`, nested functions included.
pub(super) fn self_accesses(body: Node, me: &str, text: &str, mut f: impl FnMut(&str, Access, Range<usize>)) {
    walk(body, &mut |n, path| {
        if n.kind() != "attribute" {
            return true;
        }
        let object = n.child_by_field_name("object").filter(|o| o.kind() == "identifier" && src(*o, text) == me);
        if let (Some(_), Some(name)) = (object, n.child_by_field_name("attribute")) {
            f(src(name, text), access(n, path), name.byte_range());
        }
        true
    });
}

/// Whether `n` is a target. `x.a += 1` and `del x.a` need what is there.
fn access(n: Node, path: &[Node]) -> Access {
    let mut at = n;
    for p in path.iter().rev() {
        let is = |field: &str| p.child_by_field_name(field).is_some_and(|c| c.id() == at.id());
        match p.kind() {
            "pattern_list" | "tuple_pattern" | "list_pattern" | "list_splat_pattern" | "as_pattern_target" | "tuple" | "list" | "parenthesized_expression" => at = *p,
            "assignment" | "for_statement" | "for_in_clause" if is("left") => return Access::Set,
            "as_pattern" if is("alias") => return Access::Set,
            _ => return Access::Read,
        }
    }
    Access::Read
}

/// Names a statement of a class or module body binds, through `if`, `try` and `with`.
fn bound(n: Node, text: &str, out: &mut dyn FnMut(&str)) {
    match n.kind() {
        "expression_statement" => {
            for a in kids(n).into_iter().filter(|a| a.kind() == "assignment") {
                let mut at = Some(a);
                // `a = b = 1` nests on the right.
                while let Some(x) = at.filter(|x| x.kind() == "assignment") {
                    let mut targets = x.child_by_field_name("left").into_iter().collect::<Vec<_>>();
                    while let Some(t) = targets.pop() {
                        if t.kind() == "identifier" {
                            out(src(t, text));
                        } else if matches!(t.kind(), "pattern_list" | "tuple_pattern" | "list_pattern") {
                            targets.extend(kids(t));
                        }
                    }
                    at = x.child_by_field_name("right");
                }
            }
        }
        "function_definition" | "class_definition" => out(name_of(n, text)),
        "decorated_definition" => {
            if let Some(d) = def_of(n) {
                out(name_of(d.node, text));
            }
        }
        "import_statement" | "import_from_statement" => {
            for (name, _) in imported(n, text) {
                out(&name);
            }
        }
        "if_statement" | "elif_clause" | "else_clause" | "try_statement" | "except_clause" | "finally_clause" | "with_statement" | "for_statement" | "while_statement" | "block" => {
            for k in kids(n) {
                bound(k, text, out);
            }
        }
        _ => {}
    }
}

/// The names an import binds. `from m import *` is left out.
fn imported(n: Node, text: &str) -> Vec<(String, Imported)> {
    let mut out = Vec::new();
    let from = n.child_by_field_name("module_name").map(|m| src(m, text).to_string());
    let mut c = n.walk();
    for name in n.children_by_field_name("name", &mut c) {
        let (path, alias) = match name.kind() {
            "aliased_import" => (name.child_by_field_name("name").map_or("", |x| src(x, text)), name.child_by_field_name("alias").map(|a| src(a, text))),
            _ => (src(name, text), None),
        };
        match &from {
            Some(m) => out.push((alias.unwrap_or(path).to_string(), (m.clone(), Some(path.to_string())))),
            None => match alias {
                Some(a) => out.push((a.to_string(), (path.to_string(), None))),
                // `import a.b` binds `a`.
                None => {
                    let top = path.split('.').next().unwrap_or(path).to_string();
                    out.push((top.clone(), (top, None)));
                }
            },
        }
    }
    out
}

fn class_facts(def: &Def, text: &str) -> ClassFacts {
    let class = def.node;
    let mut out = ClassFacts { name: name_of(class, text).to_string(), ..Default::default() };
    out.decorated = !def.decorators.is_empty();
    for b in class.child_by_field_name("superclasses").map(kids).unwrap_or_default() {
        match b.kind() {
            "identifier" | "attribute" => out.bases.push(src(b, text).to_string()),
            "subscript" => out.bases.push(b.child_by_field_name("value").map_or("", |v| src(v, text)).to_string()),
            "keyword_argument" if b.child_by_field_name("name").is_some_and(|n| src(n, text) == "metaclass") => {
                out.metaclass = b.child_by_field_name("value").map(|v| src(v, text).to_string());
            }
            "keyword_argument" => {}
            // Made by a call or a condition: any class.
            _ => out.bases.push(String::new()),
        }
    }
    let Some(body) = class.child_by_field_name("body") else { return out };
    for s in kids(body) {
        bound(s, text, &mut |n| {
            out.names.insert(n.to_string());
        });
    }
    let whole = src(body, text);
    out.slots = out.names.contains("__slots__");
    out.dynamic = ["__dict__", "setattr(", "vars(", "locals("].iter().any(|w| whole.contains(w));
    out.dynamic |= ["__getattr__", "__getattribute__", "__setattr__"].iter().any(|n| out.names.contains(*n));
    for m in methods(class) {
        let name = name_of(m.node, text);
        if m.decorators.iter().any(|d| matches!(last_part(decorator_name(*d, text)), "abstractmethod" | "abstractproperty" | "abstractclassmethod" | "abstractstaticmethod")) {
            out.abstracts.insert(name.to_string());
        } else {
            // A second definition (a property's setter) takes its place.
            out.abstracts.remove(name);
        }
        let (Some(me), Some(body)) = (self_name(&m, text), m.node.child_by_field_name("body")) else { continue };
        let mut sets: Vec<String> = Vec::new();
        let reads = out.reads.entry(name.to_string()).or_default();
        self_accesses(body, me, text, |a, how, _| match how {
            Access::Read => {
                reads.insert(a.to_string());
            }
            Access::Set if sets.iter().any(|s| s == a) => {}
            Access::Set => sets.push(a.to_string()),
        });
        out.attributes.extend(sets.iter().cloned());
        if name == "__init__" {
            let params = m.node.child_by_field_name("parameters").map(|p| params_of(p, text)).unwrap_or_default();
            out.init = Some(Init { params: params.into_iter().skip(1).collect(), sets });
        }
    }
    out
}

/// Classes that are only marks for type checkers or the ABC machinery.
const MARKS: &[&str] = &["object", "abc.ABC", "typing.Generic", "typing.Protocol", "typing_extensions.Generic", "typing_extensions.Protocol"];

/// Deeper than any real hierarchy; a longer chain is a cycle.
const MAX_DEPTH: usize = 40;

impl ModuleFacts {
    pub fn of(tree: &Tree, text: &str) -> ModuleFacts {
        Self::of_tree(tree.root_node(), text)
    }

    pub(super) fn of_tree(root: Node, text: &str) -> ModuleFacts {
        let mut out = ModuleFacts::default();
        for s in kids(root) {
            match s.kind() {
                "import_statement" | "import_from_statement" => {
                    let mut c = s.walk();
                    if s.named_children(&mut c).any(|k| k.kind() == "wildcard_import") {
                        out.stars.extend(s.child_by_field_name("module_name").map(|m| src(m, text).to_string()));
                    }
                    out.imports.extend(imported(s, text));
                }
                _ => match def_of(s).filter(|d| d.node.kind() == "class_definition") {
                    Some(d) => {
                        let c = class_facts(&d, text);
                        // The name now means another class than for those above.
                        if out.classes.contains_key(&c.name) {
                            out.others.insert(c.name.clone());
                        }
                        out.classes.insert(c.name.clone(), Arc::new(c));
                    }
                    None => bound(s, text, &mut |n| {
                        out.others.insert(n.to_string());
                    }),
                },
            }
        }
        out
    }

    /// Whether the module binds `name` itself.
    pub(super) fn binds(&self, name: &str) -> bool {
        self.classes.contains_key(name) || self.imports.contains_key(name) || self.others.contains(name)
    }

    /// Everything the module binds.
    pub(crate) fn names(&self) -> impl Iterator<Item = &String> {
        self.classes.keys().chain(self.imports.keys()).chain(&self.others)
    }

    pub(crate) fn class(&self, name: &str) -> Option<&Arc<ClassFacts>> {
        self.classes.get(name).filter(|_| !self.others.contains(name))
    }

    pub(super) fn is_base(&self, name: &str) -> bool {
        self.classes.values().any(|c| c.bases.iter().any(|b| b == name))
    }

    /// The import `dotted` goes through: `t.Generic` after `import typing as t` →
    /// `typing.Generic`.
    fn full_name(&self, dotted: &str) -> Option<String> {
        let (head, rest) = dotted.split_once('.').map_or((dotted, ""), |(h, r)| (h, r));
        let (module, name) = self.imports.get(head)?;
        let mut out = module.clone();
        for part in name.iter().map(String::as_str).chain([rest]).filter(|p| !p.is_empty()) {
            out.push('.');
            out.push_str(part);
        }
        Some(out)
    }
}

/// A class with the file and module it was found in.
type Found = (Arc<ClassFacts>, PathBuf, Option<Arc<ModuleFacts>>);

/// Looks for the class `dotted` names in the module `facts` of `file`.
fn find(dotted: &str, file: &Path, facts: &ModuleFacts, modules: &dyn Modules, depth: usize) -> Option<Found> {
    if depth > 8 || dotted.is_empty() {
        return None;
    }
    let mark = |name: &str| Some((Arc::new(ClassFacts { name: last_part(name).to_string(), empty: true, ..Default::default() }), PathBuf::new(), None));
    if let Some(full) = facts.full_name(dotted).filter(|f| MARKS.contains(&f.as_str())) {
        return mark(&full);
    }
    if !dotted.contains('.') {
        if let Some(c) = facts.class(dotted) {
            return Some((c.clone(), file.to_path_buf(), None));
        }
        if facts.others.contains(dotted) {
            return None;
        }
    }
    let (head, rest) = dotted.split_once('.').unwrap_or((dotted, ""));
    if let Some((module, name)) = facts.imports.get(head) {
        let join = |a: &str, b: &str| if a.ends_with('.') { format!("{a}{b}") } else { format!("{a}.{b}") };
        // `from m import Base`: a class of `m`, or `from package import module`.
        let (module, class) = match name {
            Some(n) if rest.is_empty() => (module.clone(), n.clone()),
            Some(n) => match rest.rsplit_once('.') {
                Some((mid, class)) => (join(&join(module, n), mid), class.to_string()),
                None => (join(module, n), rest.to_string()),
            },
            None => match rest.rsplit_once('.') {
                Some((mid, class)) => (join(module, mid), class.to_string()),
                None => (module.clone(), rest.to_string()),
            },
        };
        let (path, facts) = modules.load(file, &module)?;
        return within(&class, path, facts, modules, depth);
    }
    if dotted == "object" {
        return mark(dotted);
    }
    // `from m import *`, when it is the only thing the name can be from.
    if !dotted.contains('.') {
        for m in &facts.stars {
            let (path, facts) = modules.load(file, m)?;
            if let Some(found) = within(dotted, path, facts, modules, depth) {
                return Some(found);
            }
        }
    }
    None
}

/// The class `name` of a loaded module, which may import it from elsewhere.
fn within(name: &str, path: PathBuf, facts: Arc<ModuleFacts>, modules: &dyn Modules, depth: usize) -> Option<Found> {
    let (c, file, module) = find(name, &path, &facts, modules, depth + 1)?;
    let here = file == path;
    Some((c, file, module.or(here.then_some(facts))))
}

/// The classes above `class` of `file`, the nearest first. `None` when one of them cannot be
/// found, a class of `builtins` among them: then nothing certain can be said about `class`.
pub(super) fn ancestors(class: &ClassFacts, file: &Path, facts: &ModuleFacts, modules: &dyn Modules) -> Option<Vec<Arc<ClassFacts>>> {
    fn add(class: &ClassFacts, file: &Path, facts: &ModuleFacts, modules: &dyn Modules, depth: usize, out: &mut Vec<(PathBuf, Arc<ClassFacts>)>) -> Option<()> {
        if depth > MAX_DEPTH {
            return None;
        }
        for b in &class.bases {
            let (c, path, module) = find(b, file, facts, modules, 0)?;
            // As Python orders them: a base that several classes share comes after them all.
            out.retain(|(p, o)| !(*p == path && o.name == c.name));
            out.push((path.clone(), c.clone()));
            add(&c, &path, module.as_deref().unwrap_or(facts), modules, depth + 1, out)?;
        }
        Some(())
    }
    let mut out = Vec::new();
    add(class, file, facts, modules, 0, &mut out)?;
    Some(out.into_iter().map(|(_, c)| c).filter(|c| !c.empty).collect())
}
