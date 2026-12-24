//! What an update of a package breaks: its public API read from the files of two versions
//! (stubs before code, nothing is imported or run), how the two differ, and the places of a
//! project that use what was removed or changed.

mod compare;
mod read;
mod uses;

pub use compare::{compare, Change, Finding, Report, Severity};
pub use uses::{read as read_uses, Call, Use, UseKind};

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// How many re-exports and base classes are followed.
const HOPS: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    Position,
    Any,
    Name,
    /// `*args`
    Args,
    /// `**kwargs`
    Kwargs,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Param {
    name: String,
    how: How,
    /// As written.
    default: Option<String>,
}

impl Param {
    fn required(&self) -> bool {
        self.default.is_none() && !matches!(self.how, How::Args | How::Kwargs)
    }
}

#[derive(Clone, Debug, Default)]
struct Function {
    /// Without `self` and `cls`.
    params: Vec<Param>,
    /// Several signatures (`@overload`): none of them is compared.
    overloads: bool,
    is_async: bool,
    property: bool,
    returns: Option<String>,
    /// It warns that it, or a way to call it, goes away: the text of the warning.
    warns: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct Class {
    /// As written, without type arguments.
    bases: Vec<String>,
    members: HashMap<String, Item>,
    /// The fields of a dataclass: its constructor.
    fields: Option<Vec<Param>>,
    /// Attributes are made at run time (`__getattr__`), or a metaclass or decorator may add some.
    dynamic: bool,
    warns: Option<String>,
}

#[derive(Clone, Debug)]
enum Item {
    Function(Function),
    Class(Class),
    Value,
    /// From another module: its name there, empty for the module itself.
    From(String, String),
}

#[derive(Debug, Default)]
struct Module {
    names: HashMap<String, Item>,
    exports: Option<Vec<String>>,
    /// `from x import *`
    stars: Vec<String>,
    dynamic: bool,
}

/// The modules of one version of a package.
#[derive(Debug, Default)]
pub struct Package {
    modules: BTreeMap<String, Module>,
    /// Modules with machine code and no stub.
    compiled: BTreeSet<String>,
    /// The outermost names.
    roots: HashSet<String>,
}

/// What a dotted path is in a version.
#[derive(Debug)]
enum Found<'a> {
    Module,
    /// The item and the module it is defined in.
    Item(&'a Item, String),
    /// The shortest part of the path that is not there.
    Missing(String),
    /// Machine code, names made at run time, or something of another package.
    Unseen,
}

impl Package {
    /// `files`: path in the package's root (`pkg/sub.py`, `/`) and text; `binaries`: paths of
    /// compiled modules.
    pub fn read(files: &BTreeMap<String, String>, binaries: &[String]) -> Package {
        let mut p = Package::default();
        for (path, text) in files {
            let Some(stem) = path.strip_suffix(".pyi").or_else(|| path.strip_suffix(".py")) else { continue };
            // A stub says more than the code: annotations, and what compiled modules have.
            if path.ends_with(".py") && files.contains_key(&format!("{stem}.pyi")) {
                continue;
            }
            // `pkg-stubs/x.pyi` describes `pkg/x`.
            let name = module_name(stem).replacen("-stubs", "", 1);
            if name.split('.').any(|n| !syntax::classes::is_identifier(n)) {
                continue;
            }
            let is_package = stem.ends_with("/__init__");
            p.modules.insert(name.clone(), read::module(text, &name, is_package));
        }
        for b in binaries {
            // `pkg/_core.cp312-win_amd64.pyd`
            let (dir, file) = b.rsplit_once('/').map_or(("", b.as_str()), |(d, f)| (d, f));
            let stem = file.split('.').next().unwrap_or(file);
            let name = if dir.is_empty() { stem.to_string() } else { format!("{}.{stem}", dir.replace('/', ".")) };
            if !p.modules.contains_key(&name) {
                p.compiled.insert(name);
            }
        }
        p.roots = p.modules.keys().chain(&p.compiled).filter_map(|m| m.split('.').next()).map(str::to_string).collect();
        p
    }

    pub fn is_empty(&self) -> bool {
        self.modules.is_empty()
    }

    /// The outermost names a project imports the package by.
    pub fn roots(&self) -> &HashSet<String> {
        &self.roots
    }

    /// Compiled modules nothing is known of.
    pub fn compiled(&self) -> usize {
        self.compiled.len()
    }

    fn is_module(&self, name: &str) -> bool {
        self.modules.contains_key(name)
    }

    /// `pkg.sub.Class.method`; `f()` is what a call gives.
    fn find(&self, path: &str) -> Found<'_> {
        self.follow(path, HOPS)
    }

    fn follow(&self, path: &str, hops: usize) -> Found<'_> {
        if hops == 0 {
            return Found::Unseen;
        }
        let mut parts = path.split('.');
        let mut module = parts.next().unwrap_or_default().to_string();
        if !self.is_module(&module) {
            // A namespace package (`google.cloud`) has no file of its own.
            let inside = format!("{module}.");
            let known = self.modules.keys().chain(&self.compiled).any(|m| m.starts_with(&inside));
            if !known {
                return if self.compiled.contains(&module) || !self.roots.contains(&module) { Found::Unseen } else { Found::Missing(module) };
            }
        }
        while let Some(part) = parts.next() {
            let name = part.trim_end_matches("()");
            let sub = format!("{module}.{name}");
            let own = self.modules.get(&module);
            match own.and_then(|m| m.names.get(name)) {
                // `from . import sub` names the module inside.
                Some(Item::From(m, n)) if *m == module && n == name => {}
                Some(Item::From(m, n)) => {
                    let rest: Vec<&str> = parts.collect();
                    let calls = &part[name.len()..];
                    let there = if n.is_empty() { m.clone() } else { format!("{m}.{n}") };
                    let to = std::iter::once(format!("{there}{calls}").as_str()).chain(rest).collect::<Vec<_>>().join(".");
                    if !self.roots.contains(m.split('.').next().unwrap_or(m)) {
                        return Found::Unseen;
                    }
                    return match self.follow(&to, hops - 1) {
                        // Said with the name the project uses.
                        Found::Missing(gone) => {
                            let inside = gone.strip_prefix(&there).filter(|r| r.starts_with('.')).unwrap_or_default();
                            Found::Missing(format!("{sub}{inside}"))
                        }
                        f => f,
                    };
                }
                Some(item) => return self.inside(item, module, sub, part.ends_with("()"), parts, hops),
                None => {}
            }
            let is_sub = self.is_module(&sub) || {
                let inside = format!("{sub}.");
                self.modules.range(inside.clone()..).next().is_some_and(|(m, _)| m.starts_with(&inside))
            };
            if is_sub {
                module = sub;
                continue;
            }
            if self.compiled.contains(&sub) {
                return Found::Unseen;
            }
            let Some(own) = own else { return Found::Missing(sub) };
            let rest: Vec<&str> = parts.collect();
            let mut unseen = own.dynamic;
            for star in &own.stars {
                let to = std::iter::once(format!("{star}.{part}").as_str()).chain(rest.iter().copied()).collect::<Vec<_>>().join(".");
                match self.follow(&to, hops - 1) {
                    Found::Missing(_) => {}
                    Found::Unseen => unseen = true,
                    f => return f,
                }
            }
            return if unseen { Found::Unseen } else { Found::Missing(sub) };
        }
        Found::Module
    }

    /// The rest of a path, inside `item` of `module`.
    fn inside<'a, 'p>(&'a self, item: &'a Item, module: String, at: String, called: bool, mut rest: impl Iterator<Item = &'p str>, hops: usize) -> Found<'a> {
        let (mut item, mut module, mut at, mut called) = (item, module, at, called);
        loop {
            if called {
                match item {
                    // An instance: its attributes are those of the class.
                    Item::Class(_) => {}
                    Item::Function(f) => {
                        let Some(returns) = f.returns.as_deref().filter(|r| r.split('.').all(syntax::classes::is_identifier)) else { return Found::Unseen };
                        match self.follow(&format!("{module}.{returns}"), hops - 1) {
                            Found::Item(i @ Item::Class(_), m) => (item, module) = (i, m),
                            _ => return Found::Unseen,
                        }
                    }
                    _ => return Found::Unseen,
                }
            }
            let Some(part) = rest.next() else { return Found::Item(item, module) };
            let name = part.trim_end_matches("()");
            let Item::Class(c) = item else { return Found::Unseen };
            match self.member(c, &module, name, hops - 1) {
                Member::Has(i, m) => (item, module) = (i, m),
                Member::Lacks => return Found::Missing(format!("{at}.{name}")),
                Member::Unseen => return Found::Unseen,
            }
            at = format!("{at}.{name}");
            called = part.ends_with("()");
        }
    }

    fn member<'a>(&'a self, c: &'a Class, module: &str, name: &str, hops: usize) -> Member<'a> {
        if let Some(i) = c.members.get(name) {
            return Member::Has(i, module.to_string());
        }
        if hops == 0 {
            return Member::Unseen;
        }
        let mut unseen = c.dynamic;
        for b in &c.bases {
            // These add nothing a program names.
            if matches!(b.rsplit('.').next().unwrap_or(b), "object" | "ABC" | "Protocol" | "Generic") {
                continue;
            }
            match self.follow(&format!("{module}.{b}"), hops - 1) {
                Found::Item(Item::Class(base), m) => match self.member(base, &m, name, hops - 1) {
                    Member::Lacks => {}
                    Member::Unseen => unseen = true,
                    has => return has,
                },
                _ => unseen = true,
            }
        }
        if unseen { Member::Unseen } else { Member::Lacks }
    }

    /// The parameters of a class's constructor; `None` when they cannot be told.
    fn constructor<'a>(&'a self, c: &'a Class, module: &str) -> Option<Function> {
        for name in ["__init__", "__new__"] {
            match self.member(c, module, name, HOPS) {
                Member::Has(Item::Function(f), _) => return Some(f.clone()),
                Member::Lacks => {}
                _ => return None,
            }
        }
        // The fields of the base classes come first: those are not put together here.
        let plain = c.bases.iter().all(|b| b == "object");
        c.fields.clone().filter(|_| plain).map(|params| Function { params, ..Default::default() })
    }
}

enum Member<'a> {
    Has(&'a Item, String),
    Lacks,
    Unseen,
}

/// `pkg/sub/__init__` → `pkg.sub`
fn module_name(stem: &str) -> String {
    stem.strip_suffix("/__init__").unwrap_or(stem).replace('/', ".")
}

fn is_public(name: &str) -> bool {
    !name.starts_with('_') || (name.starts_with("__") && name.ends_with("__"))
}

#[cfg(test)]
mod tests;
