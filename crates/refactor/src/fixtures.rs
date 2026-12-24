//! pytest fixtures over the project: which definition a test's parameter asks for, and
//! everything that names a fixture.

use crate::calls::{in_decorators, in_function, FuncId};
use crate::project::{Module, Project};
use crate::uses::{callee, content, in_strings, tidy, Finder, Role, Use};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use syntax::fixtures;

/// Where fixtures of one name are, and which files see which of them.
pub struct Scopes {
    /// Files that define it.
    pub defined: BTreeSet<usize>,
    /// Files that have it by an import or `pytest_plugins`, with the file that defines it.
    brought: HashMap<usize, Vec<usize>>,
}

impl Scopes {
    pub fn new(p: &Project, name: &str) -> Scopes {
        let defined: BTreeSet<usize> = p.scan(&[name], |m| if fixtures::fixtures(&m.tree, &m.text).iter().any(|f| f.name == name) { vec![m.file] } else { Vec::new() }).into_iter().collect();
        let mut brought: HashMap<usize, Vec<usize>> = HashMap::new();
        // A name imported, `from fixtures import *`, and `pytest_plugins = ["pkg.fixtures"]`.
        let by_import = p.scan(&[name], |m| {
            let from = p.global(m.file, name).into_iter().filter_map(|t| match t {
                crate::project::Thing::Name { file, .. } if file != m.file && defined.contains(&file) => Some((m.file, file)),
                _ => None,
            });
            from.collect()
        });
        let by_star = p.star_imports().iter().flat_map(|(f, module)| p.files_of(module).iter().filter(|d| defined.contains(d)).map(|d| (*f, *d))).collect::<Vec<_>>();
        let by_plugin = p.scan(&["pytest_plugins"], |m| {
            let mut out = Vec::new();
            for v in m.variables("pytest_plugins").iter() {
                for u in v.uses.iter().filter(|u| u.binds) {
                    let value = m.leaf(u.range.start).and_then(|n| n.parent()).and_then(|a| a.child_by_field_name("right")).map(|r| r.byte_range());
                    let modules = value.and_then(|r| m.text.get(r)).unwrap_or("").split(['"', '\'']).skip(1).step_by(2);
                    for module in modules.filter_map(|s| p.resolve(m.file, 0, s)) {
                        out.extend(p.files_of(&module).iter().filter(|d| defined.contains(d)).map(|d| (m.file, *d)));
                    }
                }
            }
            out
        });
        for (f, d) in by_import.into_iter().chain(by_star).chain(by_plugin) {
            let v = brought.entry(f).or_default();
            if !v.contains(&d) {
                v.push(d);
            }
        }
        Scopes { defined, brought }
    }

    /// The files whose fixture a file sees, nearest first: its own, then those of the
    /// `conftest.py` files above it.
    pub fn seen_from(&self, p: &Project, file: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut look = |f: usize| {
            for d in self.defined.get(&f).into_iter().chain(self.brought.get(&f).into_iter().flatten()) {
                if !out.contains(d) {
                    out.push(*d);
                }
            }
        };
        look(file);
        let mut dir = p.rel(file).rsplit_once('/').map(|d| d.0);
        loop {
            let conftest = dir.map_or("conftest".to_string(), |d| format!("{d}/conftest"));
            p.files_of(&conftest).iter().for_each(|&f| look(f));
            match dir {
                Some(d) => dir = d.rsplit_once('/').map(|d| d.0),
                None => return out,
            }
        }
    }
}

/// The fixture a file sees under a name: the file that defines it.
pub fn provider(p: &Project, file: usize, name: &str) -> Option<usize> {
    Scopes::new(p, name).seen_from(p, file).first().copied()
}

impl Finder<'_> {
    /// The other fixtures of the name that belong with the one of `file`: those it overrides
    /// and those that override it.
    pub fn related_fixtures(&self, s: &Scopes, file: usize) -> Vec<usize> {
        let p = self.project;
        s.defined
            .iter()
            .copied()
            .filter(|&d| d != file)
            .filter(|&d| s.seen_from(p, d).contains(&file) || s.seen_from(p, file).contains(&d))
            .collect()
    }

    /// Everything that names the fixture `name` as the files `group` define it.
    pub async fn fixture(&self, s: &Scopes, group: &HashSet<usize>, name: &str) -> Vec<Use> {
        let p = self.project;
        let mut out: Vec<Use> = p.scan(&[name], |m| {
            let mut v = Vec::new();
            let seen = s.seen_from(p, m.file);
            let own: Vec<_> = fixtures::fixtures(&m.tree, &m.text).into_iter().filter(|f| f.name == name).collect();
            // A fixture that asks for its own name gets the one it overrides.
            let above = || seen.iter().find(|&&d| d != m.file).copied();
            for r in fixtures::requests(&m.tree, &m.text, name) {
                let def = m.leaf(r.start).and_then(crate::calls::def_of_parameter);
                let overriding = def.is_some_and(|d| own.iter().any(|f| f.at.start == d));
                let from = if overriding { above() } else { seen.first().copied() };
                if !from.is_some_and(|d| group.contains(&d)) {
                    continue;
                }
                match def {
                    Some(d) => {
                        v.extend(in_function(m, d, &r, name));
                        v.extend(in_decorators(m, d, name));
                    }
                    None => v.push(Use::sure(m.file, r, Role::Text)),
                }
            }
            if group.contains(&m.file) {
                for f in &own {
                    v.extend(self.fixture_name(m, f, name));
                }
            }
            if seen.first().is_some_and(|d| group.contains(d)) {
                for (text, r) in in_strings(m, name) {
                    if content(m, text) == name && crate::uses::argument_of(text).is_some_and(|c| callee(m, c) == "getfixturevalue") {
                        v.push(Use::sure(m.file, r, Role::Text));
                    }
                }
            }
            v
        });
        // The function itself is a name of its module: imports of it, `__all__`.
        for &f in group {
            let named_so = p.module(f).is_some_and(|m| fixtures::fixtures(&m.tree, &m.text).iter().any(|x| x.name == name && m.src_range(&x.at) == name && m.class_around_at(x.at.start).is_none()));
            if named_so {
                out.extend(self.global(f, name).await);
            }
        }
        tidy(out)
    }

    /// Where the fixture gets its name: `name="…"` of the decorator, else its function.
    fn fixture_name(&self, m: &Module, f: &fixtures::Fixture, name: &str) -> Option<Use> {
        if m.src_range(&f.at) == name {
            return Some(Use::sure(m.file, f.at.clone(), Role::Definition));
        }
        let outer = m.func_node(f.at.start)?.parent()?.byte_range();
        in_strings(m, name).into_iter().find(|(s, r)| r.start >= outer.start && r.end <= f.at.start && content(m, *s) == name).map(|(_, r)| Use::sure(m.file, r, Role::Text))
    }
}

impl Module {
    pub(crate) fn src_range(&self, r: &Range<usize>) -> &str {
        self.text.get(r.clone()).unwrap_or("")
    }

    pub(crate) fn class_around_at(&self, def: usize) -> Option<crate::classes::ClassId> {
        self.func_node(def).and_then(|n| self.class_around(n))
    }

    /// Whether the function is a test or fixture whose parameters are fixtures.
    pub(crate) fn asks_for(&self, f: FuncId, name: &str) -> bool {
        self.param_range(f.at, name).is_some_and(|r| fixtures::requested_at(&self.tree, &self.text, r.start).is_some())
    }
}
