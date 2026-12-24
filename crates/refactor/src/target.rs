//! What the name under the caret is, so that all of it can be found.

use crate::calls::{def_of_parameter, FuncId, Group};
use crate::classes::{ClassId, Family};
use crate::fixtures::{provider, Scopes};
use crate::project::{binding, Binding, Module, Thing};
use crate::uses::{argument_of, content, in_libraries, in_strings, object_of, tidy, Finder, Role, Use, Why};
use std::collections::HashSet;
use syntax::ScopeKind;

/// A caret may lead to a definition that is itself only a step further.
const STEPS: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// An attribute or method of a class of the project.
    Member { class: ClassId, name: String },
    /// A name of a module.
    Global { file: usize, name: String },
    Param { func: FuncId, name: String },
    /// A pytest fixture, by the file that defines it.
    Fixture { file: usize, name: String },
    /// A name of a function's own.
    Local { file: usize, at: usize, name: String },
    /// A module or package.
    Module { path: String },
    /// Defined in a library: its dotted name when it is known.
    Library(String),
}

impl Target {
    pub fn name(&self) -> &str {
        match self {
            Target::Member { name, .. } | Target::Global { name, .. } | Target::Param { name, .. } | Target::Fixture { name, .. } | Target::Local { name, .. } => name,
            Target::Module { path } => path.rsplit('/').next().unwrap_or(path),
            Target::Library(name) => name.rsplit('.').next().unwrap_or(name),
        }
    }
}

/// What else has the name for the same reason, for the question before a rename.
#[derive(Clone, Debug, Default)]
pub struct Relatives {
    /// Definitions that are overridden, or stand beside: as `Class.name` or a file.
    pub others: Vec<String>,
    /// Definitions below, which change in any case.
    pub below: usize,
    /// Classes of libraries that have the name: something outside the project calls it so.
    pub libraries: Vec<String>,
    /// Bases nothing is known about.
    pub unknown: Vec<String>,
}

/// Everything found for a target.
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub uses: Vec<Use>,
    /// The classes that share the member.
    pub family: Option<Family>,
    /// The functions whose parameter it is.
    pub group: Option<Group>,
    /// Calls that pass `**mapping`, where the parameter's name can be too.
    pub open_calls: usize,
}

enum Step {
    Is(Target),
    /// A type has to be asked for.
    Ask,
    Nothing,
}

impl Finder<'_> {
    /// What the name at a place stands for.
    pub async fn target(&self, file: usize, at: usize) -> Option<Target> {
        let (mut file, mut at) = (file, at);
        for _ in 0..STEPS {
            let step = self.step(&*self.project.module(file)?, at);
            match step {
                Step::Is(t) => return Some(t),
                Step::Nothing => return None,
                Step::Ask => {}
            }
            let m = self.project.module(file)?;
            let pos = m.pos(m.ident(at)?.start_byte());
            drop(m);
            let found = self.types?.definition(&self.project.path(file), pos).await?;
            let inside = found.iter().find_map(|l| Some((self.project.file(&l.path)?, l)));
            let Some((f, l)) = inside else {
                let name = found.first().map(|l| l.path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default())?;
                return Some(Target::Library(name));
            };
            let next = self.project.module(f)?.byte(l.start)?;
            if (f, next) == (file, at) {
                return None;
            }
            (file, at) = (f, next);
        }
        None
    }

    fn step(&self, m: &Module, at: usize) -> Step {
        let p = self.project;
        let Some(n) = m.ident(at) else { return self.in_text(m, at) };
        let name = m.src(n).to_string();
        let file = m.file;
        if let Some(o) = object_of(n) {
            let member = |c: ClassId| match p.provider(c, &name) {
                Some(class) => Step::Is(Target::Member { class, name: name.clone() }),
                None => Step::Ask,
            };
            if let Some((c, _)) = m.method_of(o, m.src(o)).filter(|_| o.kind() == "identifier") {
                return member(c);
            }
            if o.kind() == "call" && o.child_by_field_name("function").is_some_and(|f| m.src(f) == "super") {
                let above = crate::uses::enclosing_class(m, o).and_then(|c| p.ancestors(c).0.into_iter().find(|k| p.defines(*k, &name)));
                return above.map_or(Step::Ask, |class| Step::Is(Target::Member { class, name }));
            }
            let e = if o.kind() == "call" { o.child_by_field_name("function").unwrap_or(o) } else { o };
            if !matches!(e.kind(), "identifier" | "attribute") {
                return Step::Ask;
            }
            for t in p.eval(m, e) {
                match t {
                    Thing::Module(path) if e.id() == o.id() => return self.of_module(&path, &name),
                    Thing::Class(c) => return member(c),
                    _ => {}
                }
            }
            return Step::Ask;
        }
        let parent = n.parent();
        if let Some(k) = parent.filter(|k| k.kind() == "keyword_argument" && k.child_by_field_name("name").is_some_and(|x| x.id() == n.id())) {
            return self.keyword(m, k, &name);
        }
        if parent.is_some_and(|k| k.kind() == "keyword_pattern") {
            return Step::Ask;
        }
        // `from m import name`, `import name`, with or without `as`.
        let written = binding(n, &m.text);
        match &written {
            Binding::From { dots, module, name: what, alias: false } if *what == name => {
                if let Some(path) = p.resolve(file, *dots, module) {
                    return self.of_module(&path, &name);
                }
                return Step::Is(Target::Library(format!("{module}.{name}")));
            }
            Binding::Import { module, alias: false } => {
                return match p.resolve(file, 0, module) {
                    Some(path) => Step::Is(Target::Module { path }),
                    None => Step::Is(Target::Library(module.clone())),
                }
            }
            _ => {}
        }
        if let Some(i) = import_around(n) {
            let written = i.child_by_field_name("module_name");
            let of_from = written.filter(|w| w.byte_range().contains(&n.start_byte()));
            let upto = |from: usize| m.text.get(from..n.end_byte()).unwrap_or("").split_whitespace().collect::<String>();
            if let Some(w) = of_from {
                let (dots, module) = crate::project::split_dots(&upto(w.start_byte()));
                return p.resolve(file, dots, &module).map_or(Step::Is(Target::Library(module)), |path| Step::Is(Target::Module { path }));
            }
            let dotted = n.parent().filter(|d| d.kind() == "dotted_name");
            match (written, dotted) {
                // `from m import name as x`, on `name`.
                (Some(w), Some(_)) => {
                    let (dots, module) = crate::project::split_dots(m.src(w));
                    return match p.resolve(file, dots, &module) {
                        Some(path) => self.of_module(&path, &name),
                        None => Step::Is(Target::Library(format!("{module}.{name}"))),
                    };
                }
                (None, Some(d)) => {
                    let module = upto(d.start_byte());
                    return p.resolve(file, 0, &module).map_or(Step::Is(Target::Library(module)), |path| Step::Is(Target::Module { path }));
                }
                _ => {}
            }
        }
        let vars = m.variables(&name);
        let Some(v) = vars.iter().find(|v| v.uses.iter().any(|u| u.range == n.byte_range())) else { return Step::Ask };
        match v.kind {
            ScopeKind::Class => {
                let class = v.uses.iter().find_map(|u| {
                    let mut cur = m.leaf(u.range.start)?;
                    while let Some(p) = cur.parent() {
                        if p.kind() == "class_definition" && p.byte_range() == v.scope {
                            return Some(ClassId { file, at: p.child_by_field_name("name")?.start_byte() });
                        }
                        cur = p;
                    }
                    None
                });
                class.map_or(Step::Nothing, |class| Step::Is(Target::Member { class, name }))
            }
            ScopeKind::Function => {
                for u in v.uses.iter().filter(|u| u.binds) {
                    let Some(b) = m.leaf(u.range.start) else { continue };
                    if let Some(def) = def_of_parameter(b) {
                        let func = FuncId { file, at: def };
                        if m.asks_for(func, &name) {
                            // The fixture a fixture of the same name overrides is another one.
                            let own = syntax::fixtures::fixture_defined_at(&m.tree, &m.text, def).as_deref() == Some(name.as_str());
                            let seen = Scopes::new(p, &name).seen_from(p, file);
                            if let Some(f) = seen.into_iter().find(|f| !(own && *f == file)) {
                                return Step::Is(Target::Fixture { file: f, name });
                            }
                        }
                        return Step::Is(Target::Param { func, name });
                    }
                    if let Binding::From { dots, module, name: what, alias } = binding(b, &m.text) {
                        if !alias || what == name {
                            return match p.resolve(file, dots, &module) {
                                Some(path) => self.of_module(&path, &name),
                                None => Step::Is(Target::Library(format!("{module}.{name}"))),
                            };
                        }
                    }
                }
                Step::Is(Target::Local { file, at: n.start_byte(), name })
            }
            ScopeKind::Module => {
                if v.is_bound() {
                    if syntax::fixtures::fixture_defined_at(&m.tree, &m.text, n.start_byte()).as_deref() == Some(name.as_str()) {
                        return Step::Is(Target::Fixture { file, name });
                    }
                    return self.of_file(m, &name);
                }
                for t in p.global(file, &name) {
                    if let Some(t) = self.of_thing(t, &name) {
                        return Step::Is(t);
                    }
                }
                Step::Ask
            }
        }
    }

    /// The name of a module-level variable, followed to the module that has it first.
    fn of_file(&self, m: &Module, name: &str) -> Step {
        let vars = m.variables(name);
        let Some(v) = vars.iter().find(|v| v.kind == ScopeKind::Module && v.is_bound()) else { return Step::Ask };
        let here = || Step::Is(Target::Global { file: m.file, name: name.to_string() });
        let bindings: Vec<Binding> = v.uses.iter().filter(|u| u.binds).filter_map(|u| Some(binding(m.leaf(u.range.start)?, &m.text))).collect();
        let (mut found, mut library) = (Vec::new(), None);
        for b in &bindings {
            let Binding::From { dots, module, name: what, .. } = b else { return here() };
            if what != name {
                return here();
            }
            match self.project.resolve(m.file, *dots, module) {
                Some(path) => found.push(path),
                None => library = Some(format!("{module}.{name}")),
            }
        }
        found.dedup();
        match library {
            Some(l) if found.is_empty() => return Step::Is(Target::Library(l)),
            // `try: from fast import f`, `except ImportError: from .slow import f`.
            Some(_) => return here(),
            None => {}
        }
        match &found[..] {
            [one] if self.project.files_of(one).iter().all(|f| *f != m.file) => match self.of_module(one, name) {
                Step::Nothing | Step::Ask => here(),
                s => s,
            },
            _ => here(),
        }
    }

    fn of_module(&self, path: &str, name: &str) -> Step {
        for t in self.project.member(path, name) {
            if let Some(t) = self.of_thing(t, name) {
                return Step::Is(t);
            }
        }
        // A name the module itself has from a library or an assignment that was not followed.
        for &f in self.project.files_of(path) {
            if self.project.module(f).is_some_and(|m| m.variables(name).iter().any(|v| v.kind == ScopeKind::Module && v.is_bound())) {
                return Step::Is(Target::Global { file: f, name: name.to_string() });
            }
        }
        Step::Ask
    }

    fn of_thing(&self, t: Thing, name: &str) -> Option<Target> {
        match t {
            Thing::Class(c) if self.project.class_name(c) == name => Some(Target::Global { file: c.file, name: name.to_string() }),
            Thing::Name { file, name: own } if own == name => {
                let fixture = self.project.module(file).is_some_and(|m| syntax::fixtures::fixtures(&m.tree, &m.text).iter().any(|f| f.name == name && m.src_range(&f.at) == name));
                Some(if fixture { Target::Fixture { file, name: own } } else { Target::Global { file, name: own } })
            }
            Thing::Module(path) => Some(Target::Module { path }),
            Thing::Outside(n) if !n.starts_with("builtins.") => Some(Target::Library(n)),
            _ => None,
        }
    }

    /// `name=` in a call: the parameter of what is called.
    fn keyword(&self, m: &Module, k: syntax::Node, name: &str) -> Step {
        let p = self.project;
        let Some(f) = k.child_by_field_name("value").and_then(argument_of).and_then(|c| c.child_by_field_name("function")) else { return Step::Nothing };
        if !matches!(f.kind(), "identifier" | "attribute") {
            return Step::Ask;
        }
        for t in p.eval(m, f) {
            match t {
                Thing::Class(c) => {
                    let Some(init) = p.provider(c, "__init__") else {
                        return p.provider(c, name).map_or(Step::Ask, |class| Step::Is(Target::Member { class, name: name.to_string() }));
                    };
                    let Some(at) = p.members(init, "__init__").first().map(|r| r.start) else { return Step::Ask };
                    return Step::Is(Target::Param { func: FuncId { file: init.file, at }, name: name.to_string() });
                }
                Thing::Name { file, name: func } => {
                    let Some(d) = p.module(file) else { continue };
                    let vars = d.variables(&func);
                    let def = vars.iter().filter(|v| v.kind == ScopeKind::Module).flat_map(|v| &v.uses).find(|u| u.binds && d.func_node(u.range.start).is_some());
                    if let Some(u) = def.filter(|u| d.param_range(u.range.start, name).is_some()) {
                        return Step::Is(Target::Param { func: FuncId { file, at: u.range.start }, name: name.to_string() });
                    }
                }
                _ => {}
            }
        }
        Step::Ask
    }

    /// The caret in a string: `__all__`, `usefixtures("…")`.
    fn in_text(&self, m: &Module, at: usize) -> Step {
        if let Some(name) = syntax::fixtures::requested_at(&m.tree, &m.text, at) {
            return provider(self.project, m.file, &name).map_or(Step::Nothing, |file| Step::Is(Target::Fixture { file, name }));
        }
        let mut n = m.leaf(at);
        while let Some(s) = n.filter(|s| s.kind() != "string") {
            n = s.parent();
        }
        let Some(s) = n else { return Step::Nothing };
        let name = content(m, s);
        let listed = !name.is_empty() && in_strings(m, name).iter().any(|(x, _)| x.id() == s.id()) && m.variables("__all__").iter().any(|v| v.uses.iter().any(|u| {
            let whole = m.leaf(u.range.start).and_then(|n| n.parent()).map(|p| p.byte_range());
            whole.is_some_and(|w| w.contains(&s.start_byte()))
        }));
        if listed { self.of_file(m, name) } else { Step::Nothing }
    }

    // --- Before and after the question --------------------------------------------------

    /// What a rename of the target alone would leave behind.
    pub async fn relatives(&self, t: &Target) -> Relatives {
        let p = self.project;
        let names = |v: &[ClassId], name: &str| v.iter().map(|c| format!("{}.{name}", p.class_name(*c))).collect::<Vec<_>>();
        match t {
            Target::Member { class, name } => self.family_relatives(&p.family(&[*class], name, false), name, &names).await,
            Target::Param { func, name } => {
                let Some(g) = self.group(*func, false) else { return Relatives::default() };
                let Some(f) = g.family else { return Relatives::default() };
                // Constructors are not called through the base: each has its own parameters.
                if own_parameters(&g.name) {
                    return Relatives::default();
                }
                let takes = |c: &ClassId| {
                    let m = p.module(c.file);
                    m.is_some_and(|m| p.members(*c, &g.name).iter().any(|r| m.param_range(r.start, name).is_some()))
                };
                let mut own = f.clone();
                own.related.retain(takes);
                own.defs.retain(takes);
                self.family_relatives(&own, &g.name, &names).await
            }
            Target::Fixture { file, name } => {
                let s = Scopes::new(p, name);
                let others: Vec<String> = self.related_fixtures(&s, *file).into_iter().map(|f| p.rel(f).to_string()).collect();
                let builtin = syntax::fixtures::BUILTIN.contains(&name.as_str());
                Relatives { others, libraries: if builtin { vec!["pytest".into()] } else { Vec::new() }, ..Relatives::default() }
            }
            _ => Relatives::default(),
        }
    }

    async fn family_relatives(&self, f: &Family, name: &str, names: &(dyn Fn(&[ClassId], &str) -> Vec<String> + Sync)) -> Relatives {
        // The bases of what is above can be libraries too.
        let whole = if f.related.is_empty() { None } else { Some(self.project.family(&f.defs.iter().copied().collect::<Vec<_>>(), name, true)) };
        let all = whole.as_ref().unwrap_or(f);
        let (mut libraries, unknown) = in_libraries(self, all, name).await;
        libraries.dedup();
        Relatives { others: names(whole.as_ref().map_or(&f.related, |w| &w.related), name), below: f.defs.len().saturating_sub(1), libraries, unknown }
    }

    /// Everything that is the target. `whole`: with what it overrides.
    pub async fn find(&self, t: &Target, whole: bool) -> Found {
        let p = self.project;
        match t {
            Target::Member { class, name } => {
                let family = p.family(&[*class], name, whole);
                let mut uses = self.member(&family).await;
                for c in p.by_shape(&family) {
                    uses.extend(p.members(c, name).into_iter().map(|r| Use::maybe(c.file, r, Role::Definition, Why::Shape)));
                }
                Found { uses: tidy(uses), family: Some(family), ..Found::default() }
            }
            Target::Global { file, name } => Found { uses: self.global(*file, name).await, ..Found::default() },
            Target::Param { func, name } => {
                let whole = whole && p.module(func.file).and_then(|m| Some(m.src(m.leaf(func.at)?).to_string())).is_some_and(|n| !own_parameters(&n));
                let Some(mut g) = self.group(*func, whole) else { return Found::default() };
                if own_parameters(&g.name) {
                    // Only this class's own; what inherits it is called with its parameters.
                    let class = p.module(func.file).and_then(|m| m.class_around_at(func.at));
                    if let (Some(f), Some(c)) = (g.family.as_mut(), class) {
                        f.defs.retain(|d| *d == c);
                        let own = f.defs.clone();
                        f.all.retain(|k| p.provider(*k, &g.name).is_some_and(|d| own.contains(&d)));
                        g.defs.retain(|d| d.file == c.file && p.members(c, &g.name).iter().any(|r| r.start == d.at));
                    }
                }
                let (uses, open_calls) = self.parameter(&g, name).await;
                Found { uses, open_calls, group: Some(g), ..Found::default() }
            }
            Target::Fixture { file, name } => {
                let s = Scopes::new(p, name);
                let mut group = HashSet::from([*file]);
                if whole {
                    group.extend(self.related_fixtures(&s, *file));
                }
                Found { uses: self.fixture(&s, &group, name).await, ..Found::default() }
            }
            Target::Local { file, at, .. } => Found { uses: p.module(*file).map(|m| crate::calls::local_uses(&m, *at)).unwrap_or_default(), ..Found::default() },
            Target::Module { .. } | Target::Library(_) => Found::default(),
        }
    }
}

/// Whether a rename of the name at `byte` stays within one function: a variable of its own.
/// A parameter does not (calls can name it), nor does an import under its own name.
pub fn in_place(tree: &syntax::Tree, text: &str, byte: usize) -> bool {
    let root = tree.root_node();
    let leaf = |b: usize| root.descendant_for_byte_range(b, b).filter(|n| n.kind() == "identifier");
    let Some(n) = leaf(byte).or_else(|| leaf(byte.checked_sub(1)?)) else { return false };
    let vars = syntax::variables(tree, text, text.get(n.byte_range()).unwrap_or(""));
    let Some(v) = vars.iter().find(|v| v.uses.iter().any(|u| u.range == n.byte_range())) else { return false };
    let elsewhere = |b: syntax::Node| match binding(b, text) {
        // No call names the object of a method.
        Binding::Parameter => def_of_parameter(b).is_some() && !matches!(text.get(b.byte_range()), Some("self" | "cls" | "mcs")),
        Binding::From { alias, .. } | Binding::Import { alias, .. } => !alias,
        _ => false,
    };
    v.kind == ScopeKind::Function && !v.uses.iter().filter(|u| u.binds).filter_map(|u| leaf(u.range.start)).any(elsewhere)
}

/// Methods a subclass defines with other parameters as a matter of course.
pub(crate) fn own_parameters(method: &str) -> bool {
    matches!(method, "__init__" | "__new__" | "__init_subclass__" | "__post_init__")
}

fn import_around(n: syntax::Node) -> Option<syntax::Node> {
    let mut cur = n;
    while let Some(p) = cur.parent() {
        match p.kind() {
            "import_statement" | "import_from_statement" | "future_import_statement" => return Some(p),
            "dotted_name" | "aliased_import" | "relative_import" => cur = p,
            _ => return None,
        }
    }
    None
}
