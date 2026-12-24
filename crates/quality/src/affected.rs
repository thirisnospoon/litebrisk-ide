//! Tests for the changes: which tests can be affected by the code that changed. A change is
//! followed from the names it touches to everything that uses them: in the same file, through
//! imports, dotted paths in strings, decorators that register a function, pytest fixtures and
//! classes, until it reaches tests. What was recorded by a run with coverage is added to it.
//!
//! The result can be wrong only in what the code does not show (names made at run time, data
//! files), so those cases are named as doubts, and the caller offers all tests then.

use crate::facts::{Decorator, Def, Facts, Kind, MODULE};
use crate::project::{folder, is_python, is_test_file, is_test_path, File, Project};
use i18n::{tr, trf};
use std::collections::{HashMap, HashSet, VecDeque};

/// A file as it was and as it is; `None` where it is not there.
#[derive(Clone, Debug, Default)]
pub struct Change {
    pub rel: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

/// Tests to run, in one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chosen {
    pub rel: String,
    /// `["TestCart", "test_add"]`; empty for the whole file.
    pub scope: Vec<String>,
    /// Why, for people.
    pub why: String,
}

impl Chosen {
    pub fn node_id(&self) -> String {
        let mut s = self.rel.clone();
        for p in &self.scope {
            s.push_str("::");
            s.push_str(p);
        }
        s
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    pub tests: Vec<Chosen>,
    /// Test functions chosen, and in the whole project.
    pub count: usize,
    pub total: usize,
    /// Why the choice may lack something. Not empty: all tests are the safe answer.
    pub doubts: Vec<String>,
}

/// Files that configure tests or the environment they run in.
fn is_config(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel).to_lowercase();
    matches!(
        name.as_str(),
        "pyproject.toml" | "pytest.ini" | ".pytest.ini" | "pytest.toml" | "tox.ini" | "setup.cfg" | "setup.py" | "uv.lock" | "poetry.lock" | "pipfile" | "pipfile.lock" | ".env" | ".coveragerc" | "environment.yml" | "noxfile.py"
    ) || (name.starts_with("requirements") && (name.ends_with(".txt") || name.ends_with(".in")))
}

/// Files no test reads.
fn is_prose(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel).to_lowercase();
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    matches!(ext, "md" | "rst" | "png" | "jpg" | "jpeg" | "gif" | "svg" | "ico" | "webp" | "pdf") || matches!(name.as_str(), "license" | ".gitignore" | ".gitattributes" | ".editorconfig" | "changelog.txt")
}

/// A test function or a test method, as runners name them.
fn is_test(facts: &Facts, i: usize) -> bool {
    let d = &facts.defs[i];
    d.name.starts_with("test")
        && match d.kind {
            Kind::Function => d.parent == MODULE,
            Kind::Method => facts.defs[d.parent as usize].parent == MODULE,
            _ => false,
        }
}

fn fixture_name(d: &Def) -> Option<String> {
    let f = d.decorators.iter().find(|x| x.name == "fixture" || x.name.ends_with(".fixture"))?;
    let given = f.args.split("name").nth(1).and_then(|r| r.trim_start().strip_prefix('=')).map(|r| {
        let r = r.trim_start();
        let quote = r.chars().next().unwrap_or('"');
        r[1.min(r.len())..].split(quote).next().unwrap_or_default().to_string()
    });
    Some(given.filter(|g| syntax::classes::is_identifier(g)).unwrap_or_else(|| d.name.clone()))
}

fn autouse(d: &Def) -> bool {
    d.decorators.iter().any(|x| x.name.ends_with("fixture") && x.args.replace(' ', "").contains("autouse=True"))
}

/// Decorators that change a function without handing it to something else.
pub(crate) fn plain_decorator(name: &str) -> bool {
    matches!(
        name.rsplit('.').next().unwrap_or(name),
        "staticmethod" | "classmethod" | "property" | "cached_property" | "cache" | "lru_cache" | "wraps" | "contextmanager" | "asynccontextmanager" | "dataclass" | "abstractmethod" | "overload" | "final" | "override" | "total_ordering" | "singledispatch" | "no_type_check" | "runtime_checkable" | "deprecated" | "unique"
    )
}

/// A name of a file, or `Class.member` in a file of tests; "" for the whole module.
type Node = (usize, String);

struct Search<'a> {
    p: &'a Project,
    /// Files that import a file: (importer, import).
    importers: HashMap<usize, Vec<(usize, usize)>>,
    /// Strings that name something in a file: (file of the string, its owner, the name).
    named: HashMap<usize, Vec<(usize, u32, Option<String>)>>,
    seen: HashMap<Node, Option<Node>>,
    queue: VecDeque<Node>,
}

/// The names a change touches: every definition whose code differs, and the names in
/// statements and imports that were added, removed or changed.
fn changed_names(old: &Facts, new: &Facts) -> HashSet<String> {
    let member = |f: &Facts, i: usize| -> Option<String> {
        let d = &f.defs[i];
        match d.parent {
            MODULE if !d.name.is_empty() => Some(d.name.clone()),
            p if p != MODULE && f.defs[p as usize].parent == MODULE && matches!(d.kind, Kind::Method | Kind::Attribute) => Some(f.qualified(i)),
            _ => None,
        }
    };
    let codes = |f: &Facts| -> HashMap<String, Vec<u64>> {
        let mut m: HashMap<String, Vec<u64>> = HashMap::new();
        for i in 0..f.defs.len() {
            if let Some(n) = member(f, i) {
                m.entry(n).or_default().push(f.defs[i].code);
            }
        }
        m
    };
    let (a, b) = (codes(old), codes(new));
    let mut out: HashSet<String> = a.iter().filter(|(k, v)| b.get(*k) != Some(v)).map(|(k, _)| k.clone()).collect();
    out.extend(b.keys().filter(|k| !a.contains_key(*k)).cloned());
    // A class with other bases: `Class.` stands for its first line.
    let heads = |f: &Facts| -> HashMap<String, (Vec<String>, Vec<Decorator>)> {
        f.defs.iter().filter(|d| d.kind == Kind::Class && d.parent == MODULE).map(|d| (format!("{}.", d.name), (d.bases.clone(), d.decorators.clone()))).collect()
    };
    let (heads_a, heads_b) = (heads(old), heads(new));
    out.extend(heads_a.iter().filter(|(k, v)| heads_b.get(*k).is_some_and(|b| b != *v)).map(|(k, _)| k.clone()));
    let statements = |f: &Facts| -> HashMap<u64, Vec<String>> {
        let of = |i: usize| f.uses.iter().filter(|u| !u.attr && u.owner == i as u32).map(|u| f.name(u.name).to_string()).collect();
        f.defs.iter().enumerate().filter(|(_, d)| d.kind == Kind::Statement).map(|(i, d)| (d.code, of(i))).collect()
    };
    let (a, b) = (statements(old), statements(new));
    let differ = a.iter().filter(|(k, _)| !b.contains_key(k)).chain(b.iter().filter(|(k, _)| !a.contains_key(k)));
    out.extend(differ.flat_map(|(_, names)| names.iter().cloned()));
    let imports = |f: &Facts| -> HashSet<(usize, String, Option<String>, String)> {
        f.imports.iter().map(|i| (i.level, i.module.clone(), i.name.clone(), i.bound.clone())).collect()
    };
    let (a, b) = (imports(old), imports(new));
    out.extend(a.symmetric_difference(&b).map(|i| i.3.clone()));
    out
}

impl<'a> Search<'a> {
    fn new(p: &'a Project) -> Self {
        let mut importers: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
        let mut named: HashMap<usize, Vec<(usize, u32, Option<String>)>> = HashMap::new();
        for (i, f) in p.files.iter().enumerate() {
            for (k, im) in f.facts.imports.iter().enumerate() {
                if let Some((t, _)) = p.target(i, im) {
                    importers.entry(t).or_default().push((i, k));
                }
            }
            for (s, owner) in f.facts.strings.iter().filter(|s| s.0.contains('.')) {
                if let Some((t, rest)) = p.dotted(s) {
                    named.entry(t).or_default().push((i, *owner, rest.map(str::to_string)));
                }
            }
        }
        Search { p, importers, named, seen: HashMap::new(), queue: VecDeque::new() }
    }

    fn push(&mut self, node: Node, from: Option<&Node>) {
        if !self.seen.contains_key(&node) {
            self.seen.insert(node.clone(), from.cloned());
            self.queue.push_back(node);
        }
    }

    /// The definition `owner` in `file` uses something that is affected.
    fn reach(&mut self, file: usize, owner: u32, from: &Node) {
        let facts = &self.p.files[file].facts;
        if owner == MODULE {
            return self.push((file, String::new()), Some(from));
        }
        let top = facts.top(owner);
        let d = &facts.defs[top as usize];
        match d.kind {
            // Nothing imports what runs only as a script.
            Kind::Main => {}
            Kind::Statement => {
                // `app.include_router(api)`: what the statement names is changed by it.
                let names: Vec<String> = facts.uses.iter().filter(|u| !u.attr && u.owner == top).map(|u| facts.name(u.name).to_string()).collect();
                for n in names {
                    self.push((file, n), Some(from));
                }
            }
            Kind::Class if is_test_path(&self.p.files[file].rel) && owner != top => {
                let mut m = owner;
                while facts.defs[m as usize].parent != top {
                    m = facts.defs[m as usize].parent;
                }
                let name = if is_test(facts, m as usize) { facts.qualified(m as usize) } else { d.name.clone() };
                self.push((file, name), Some(from));
            }
            // All targets of `a, b = make()`.
            Kind::Variable => {
                let names: Vec<String> = facts.defs.iter().filter(|x| x.kind == Kind::Variable && x.range == d.range).map(|x| x.name.clone()).collect();
                for n in names {
                    self.push((file, n), Some(from));
                }
            }
            _ => self.push((file, d.name.clone()), Some(from)),
        }
    }

    /// Everything in `file` that reads `bound` (and `attr` of it, when given).
    fn readers(&self, file: usize, bound: &str, attr: Option<&str>) -> Vec<u32> {
        let f = &self.p.files[file].facts;
        let Some(id) = f.id(bound) else { return Vec::new() };
        let owners: Vec<u32> = f.uses.iter().filter(|u| !u.attr && u.name == id).map(|u| u.owner).collect();
        let Some(attr) = attr else { return owners };
        let Some(id) = f.id(attr) else { return Vec::new() };
        let with: HashSet<u32> = f.uses.iter().filter(|u| u.attr && u.name == id).map(|u| u.owner).collect();
        owners.into_iter().filter(|o| with.contains(o)).collect()
    }

    fn run(&mut self) {
        let p = self.p;
        while let Some(node) = self.queue.pop_front() {
            let (file, name) = &node;
            let file = *file;
            let facts = &p.files[file].facts;
            let whole = name.is_empty();
            // A test or a method of a test class: nothing uses it.
            if name.contains('.') {
                continue;
            }
            if whole {
                for n in facts.defs.iter().filter(|d| d.parent == MODULE && !d.name.is_empty()).map(|d| d.name.clone()).collect::<HashSet<_>>() {
                    self.push((file, n), Some(&node));
                }
            }
            for owner in self.readers(file, name, None) {
                self.reach(file, owner, &node);
            }
            for (from, k) in self.importers.get(&file).cloned().unwrap_or_default() {
                let im = &p.files[from].facts.imports[k];
                let taken = p.target(from, im).and_then(|t| t.1);
                if im.owner != MODULE {
                    // Imported where it is used, in a function.
                    if whole || taken.is_none_or(|n| n == "*" || n == name) {
                        self.reach(from, im.owner, &node);
                    }
                    continue;
                }
                let owners = match taken {
                    Some("*") => {
                        // Passed on to whoever imports it from there.
                        self.push((from, name.clone()), Some(&node));
                        self.readers(from, name, None)
                    }
                    Some(n) if whole || n == name => {
                        self.push((from, im.bound.clone()), Some(&node));
                        Vec::new()
                    }
                    Some(_) => Vec::new(),
                    None => self.readers(from, &im.bound, (!whole).then_some(name.as_str())),
                };
                for o in owners {
                    self.reach(from, o, &node);
                }
            }
            for (from, owner, n) in self.named.get(&file).cloned().unwrap_or_default() {
                if whole || n.is_none() || n.as_deref() == Some(name) {
                    self.reach(from, owner, &node);
                }
            }
            let defs: Vec<&Def> = facts.defs.iter().filter(|d| d.parent == MODULE && d.name == *name).collect();
            for d in defs {
                for dec in d.decorators.iter().filter(|d| !plain_decorator(&d.name) && d.name.contains('.')) {
                    // `@router.get("/")` puts the function into `router`.
                    let root = dec.name.split('.').next().unwrap_or_default();
                    if facts.defs.iter().any(|d| d.parent == MODULE && d.name == root) {
                        self.push((file, root.to_string()), Some(&node));
                    }
                    for im in facts.imports.iter().filter(|i| i.bound == root) {
                        if let Some((t, Some(n))) = p.target(file, im) {
                            self.push((t, n.to_string()), Some(&node));
                        }
                    }
                }
                if let Some(fixture) = fixture_name(d) {
                    self.fixture(file, &fixture, autouse(d), &node);
                }
            }
        }
    }

    /// What asks for a fixture: in its file, and under the folder of a `conftest.py`.
    fn fixture(&mut self, file: usize, fixture: &str, autouse: bool, node: &Node) {
        let p = self.p;
        let rel = &p.files[file].rel;
        let conftest = rel.rsplit('/').next() == Some("conftest.py");
        let dir = folder(rel);
        for (i, f) in p.files.iter().enumerate() {
            let under = dir.is_empty() || f.rel.strip_prefix(dir).is_some_and(|r| r.starts_with('/'));
            // A fixture of an ordinary module is a plugin's: anybody may ask for it.
            let sees = if conftest || is_test_file(rel) { i == file || conftest && under } else { true };
            if !sees {
                continue;
            }
            if autouse && is_test_file(&f.rel) {
                self.push((i, String::new()), Some(node));
                continue;
            }
            let asks = |k: usize, d: &Def| (is_test(&f.facts, k) || fixture_name(d).is_some() || d.kind == Kind::Method) && d.params.iter().any(|x| x.name == fixture);
            let mut owners: Vec<u32> = f.facts.defs.iter().enumerate().filter(|(k, d)| asks(*k, d)).map(|(k, _)| k as u32).collect();
            // `usefixtures("name")` and `getfixturevalue("name")`.
            owners.extend(f.facts.strings.iter().filter(|s| s.0 == fixture).map(|s| s.1));
            for o in owners {
                self.reach(i, o, node);
            }
        }
    }

    /// "uses total (app/cart.py)", for the first step from a test towards the change, with
    /// the change itself when it is further away.
    fn why(&self, node: &Node) -> String {
        let label = |n: &Node| {
            let rel = &self.p.files[n.0].rel;
            if n.1.is_empty() { rel.clone() } else { format!("{} ({rel})", n.1) }
        };
        let Some(first) = self.seen.get(node).cloned().flatten() else { return tr("the test itself changed").into() };
        let mut last = first.clone();
        while let Some(Some(n)) = self.seen.get(&last) {
            last = n.clone();
        }
        if last == first {
            return trf("uses {name}", &[("name", &label(&first))]);
        }
        trf("uses {name}, which depends on {change}", &[("name", &label(&first)), ("change", &label(&last))])
    }
}

/// `ran`: tests that ran the changed code in the last run with coverage, as node ids.
pub fn select(mut project: Project, changes: &[Change], ran: &HashSet<String>) -> Selection {
    let mut starts: Vec<(String, String)> = Vec::new();
    let mut doubts = Vec::new();
    let mut ghosts = Vec::new();
    let mut data = Vec::new();
    for c in changes {
        if is_config(&c.rel) {
            doubts.push(trf("{file} changed", &[("file", &c.rel)]));
            continue;
        }
        if !is_python(&c.rel) {
            if !is_prose(&c.rel) {
                data.push(c.rel.clone());
            }
            continue;
        }
        let read = |t: &Option<String>| t.as_deref().and_then(Facts::read).unwrap_or_default();
        let (old, new) = (read(&c.old), read(&c.new));
        if new.broken {
            doubts.push(trf("{file} has a syntax error", &[("file", &c.rel)]));
        }
        let names = changed_names(&old, &new);
        if names.is_empty() {
            continue;
        }
        if c.rel.rsplit('/').next() == Some("conftest.py") {
            doubts.push(trf("{file} changed", &[("file", &c.rel)]));
        }
        starts.extend(names.into_iter().map(|n| (c.rel.clone(), n)));
        // A deleted file still has importers.
        if c.new.is_none() && project.file(&c.rel).is_none() {
            ghosts.push(File { rel: c.rel.clone(), facts: old });
        }
    }
    if !ghosts.is_empty() {
        project = project.with(ghosts);
    }
    let p = &project;
    let mut s = Search::new(p);
    for (rel, name) in &starts {
        let Some(f) = p.file(rel) else { continue };
        // Outside tests a class is one thing: a changed method is a changed class.
        let name = match name.split_once('.') {
            Some((class, m)) if !(is_test_path(rel) && m.starts_with("test")) => class.to_string(),
            _ => name.clone(),
        };
        // A class whose only change is in its tests is not a changed class.
        let in_tests = is_test_path(rel) && starts.iter().any(|(r, n)| r == rel && n.strip_prefix(&name).is_some_and(|r| r.starts_with(".test")));
        if in_tests && !starts.iter().any(|(r, n)| r == rel && n.strip_prefix(&name).is_some_and(|r| r.starts_with('.') && !r.starts_with(".test"))) {
            continue;
        }
        s.push((f, name), None);
    }
    for rel in &data {
        // A data file is found by its name in the code.
        let name = rel.rsplit('/').next().unwrap_or(rel);
        let stem = name.split('.').next().unwrap_or(name);
        let mut found = false;
        for (i, f) in p.files.iter().enumerate() {
            if name.split('.').all(|w| f.facts.words.contains(w)) && !stem.is_empty() {
                found = true;
                s.push((i, String::new()), None);
            }
        }
        if !found {
            doubts.push(trf("{file} changed, and no code names it", &[("file", rel)]));
        }
    }
    s.run();
    let reached: HashSet<usize> = s.seen.keys().map(|n| n.0).collect();
    if let Some(f) = reached.iter().copied().filter(|&f| p.files[f].facts.dynamic_import && !is_test_path(&p.files[f].rel)).min() {
        doubts.push(trf("{file} imports modules by names made at run time", &[("file", &p.files[f].rel)]));
    } else {
        // A changed module nobody imports by name may be loaded by one that builds names.
        let alone = starts.iter().filter_map(|(r, _)| p.file(r)).find(|f| !is_test_path(&p.files[*f].rel) && !s.importers.contains_key(f) && !s.named.contains_key(f));
        if let (Some(a), Some(d)) = (alone, p.files.iter().find(|f| f.facts.dynamic_import)) {
            doubts.push(trf("nothing imports {file}, but {other} imports modules by names made at run time", &[("file", &p.files[a].rel), ("other", &d.rel)]));
        }
    }
    let mut out = Selection { doubts, ..Default::default() };
    for (i, f) in p.files.iter().enumerate().filter(|(_, f)| is_test_file(&f.rel)) {
        let gone = changes.iter().any(|c| c.rel == f.rel && c.new.is_none());
        let tests: Vec<usize> = (0..f.facts.defs.len()).filter(|&k| is_test(&f.facts, k)).collect();
        if tests.is_empty() || gone {
            continue;
        }
        out.total += tests.len();
        let mut chosen: Vec<Chosen> = Vec::new();
        for &k in &tests {
            let scope: Vec<String> = f.facts.qualified(k).split('.').map(str::to_string).collect();
            let node = [scope.join("."), scope[0].clone(), String::new()].into_iter().map(|n| (i, n)).find(|n| s.seen.contains_key(n));
            let id = Chosen { rel: f.rel.clone(), scope: scope.clone(), why: String::new() }.node_id();
            let why = match node {
                Some(n) => s.why(&n),
                None if ran.contains(&id) => tr("ran the changed code in the last run with coverage").into(),
                None => continue,
            };
            chosen.push(Chosen { rel: f.rel.clone(), scope, why });
        }
        out.count += chosen.len();
        if chosen.len() == tests.len() {
            let why = chosen[0].why.clone();
            chosen = vec![Chosen { rel: f.rel.clone(), scope: Vec::new(), why }];
        }
        out.tests.append(&mut chosen);
    }
    out
}

/// Whether the code of the test `id` (a node id without parameters) depends on `change`.
pub fn reaches(project: &Project, change: &Change, id: &str) -> bool {
    let chosen = select(project.clone(), std::slice::from_ref(change), &HashSet::new()).tests;
    chosen.iter().map(Chosen::node_id).any(|c| id.strip_prefix(&c).is_some_and(|rest| rest.is_empty() || rest.starts_with("::")))
}

/// The changed lines of a file as they were (0-based): what a coverage run of the old text
/// recorded for them.
pub fn changed_lines(c: &Change) -> HashSet<usize> {
    let (old, new) = (c.old.as_deref().unwrap_or(""), c.new.as_deref().unwrap_or(""));
    let mut left: HashMap<&str, usize> = HashMap::new();
    for l in new.lines() {
        *left.entry(l.trim_end()).or_default() += 1;
    }
    let mut out = HashSet::new();
    for (i, l) in old.lines().enumerate() {
        match left.get_mut(l.trim_end()) {
            Some(n) if *n > 0 => *n -= 1,
            _ => {
                out.insert(i);
            }
        }
    }
    out
}

/// Pytest targets for the choice: whole files when naming every test would make the command
/// line too long; `None` when even that does.
pub fn targets(tests: &[Chosen]) -> Option<Vec<String>> {
    const MAX: usize = 20_000;
    let len = |v: &[String]| v.iter().map(|t| t.len() + 3).sum::<usize>();
    let by_test: Vec<String> = tests.iter().map(Chosen::node_id).collect();
    if len(&by_test) <= MAX {
        return Some(by_test);
    }
    let mut files: Vec<String> = tests.iter().map(|t| t.rel.clone()).collect();
    files.dedup();
    (len(&files) <= MAX).then_some(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::project;

    const CART: &str = "TAX = 0.2\n\ndef total(items):\n    return sum(items) * (1 + TAX)\n\ndef name(c):\n    return c.name\n\nclass Cart:\n    def add(self, x):\n        self.items.append(x)\n";

    fn shop() -> Vec<(&'static str, &'static str)> {
        vec![
            ("shop/__init__.py", "from .cart import total\n"),
            ("shop/cart.py", CART),
            ("shop/api.py", "from fastapi import APIRouter\nfrom . import cart\nrouter = APIRouter()\n\n@router.get('/')\ndef index():\n    return cart.name(1)\n"),
            ("shop/main.py", "from fastapi import FastAPI\nfrom shop.api import router\napp = FastAPI()\napp.include_router(router)\nif __name__ == '__main__':\n    app.run()\n"),
            ("shop/other.py", "def nothing():\n    pass\n"),
            ("tests/conftest.py", "import pytest\nfrom shop.main import app\n\n@pytest.fixture\ndef client():\n    return Client(app)\n\n@pytest.fixture(name='basket')\ndef make_basket():\n    from shop.cart import Cart\n    return Cart()\n"),
            ("tests/test_cart.py", "import shop\nfrom shop.cart import name\n\ndef test_total():\n    assert shop.total([1]) == 1.2\n\ndef test_name():\n    name(1)\n\ndef test_basket(basket):\n    pass\n"),
            ("tests/test_api.py", "class TestApi:\n    def test_index(self, client):\n        client.get('/')\n    def test_plain(self):\n        pass\n\ndef test_patched(mocker):\n    mocker.patch('shop.cart.total')\n"),
            ("tests/test_other.py", "from shop.other import nothing\n\ndef test_nothing():\n    nothing()\n"),
        ]
    }

    fn change(files: &mut Vec<(&'static str, &'static str)>, rel: &'static str, new: &'static str) -> Change {
        let f = files.iter_mut().find(|f| f.0 == rel).unwrap();
        let old = std::mem::replace(&mut f.1, new);
        Change { rel: rel.into(), old: Some(old.into()), new: Some(new.into()) }
    }

    fn ids(s: &Selection) -> Vec<String> {
        s.tests.iter().map(Chosen::node_id).collect()
    }

    fn after(rel: &'static str, new: &'static str) -> Selection {
        let mut files = shop();
        let c = change(&mut files, rel, new);
        select(project(&files), &[c], &HashSet::new())
    }

    #[test]
    fn a_change_is_followed_to_the_tests() {
        // Through a package's `__init__` and a string of `patch`.
        let s = after("shop/cart.py", Box::leak(CART.replace("sum(items)", "len(items)").into_boxed_str()));
        assert_eq!(ids(&s), ["tests/test_api.py::test_patched", "tests/test_cart.py::test_total"]);
        assert_eq!((s.count, s.total), (2, 7));
        assert!(s.doubts.is_empty(), "{:?}", s.doubts);
        assert!(s.tests[1].why.contains("total (shop/__init__.py)") && s.tests[1].why.contains("total (shop/cart.py)"), "{}", s.tests[1].why);
        // A constant reaches the function that reads it.
        let s = after("shop/cart.py", Box::leak(CART.replace("0.2", "0.3").into_boxed_str()));
        assert!(ids(&s).contains(&"tests/test_cart.py::test_total".to_string()));
        // Route → router → app → fixture → test; and directly.
        let s = after("shop/cart.py", Box::leak(CART.replace("c.name", "c.title").into_boxed_str()));
        assert_eq!(ids(&s), ["tests/test_api.py::TestApi::test_index", "tests/test_cart.py::test_name"]);
        // A method → its class → a fixture with another name.
        let s = after("shop/cart.py", Box::leak(CART.replace("append(x)", "insert(0, x)").into_boxed_str()));
        assert_eq!(ids(&s), ["tests/test_cart.py::test_basket"]);
    }

    #[test]
    fn comments_docs_and_other_files_choose_nothing() {
        let s = after("shop/cart.py", Box::leak(format!("# note\r\n{}", CART.replace('\n', "\r\n")).into_boxed_str()));
        assert_eq!((ids(&s), s.doubts), (vec![], vec![]));
        let docs = Change { rel: "README.md".into(), old: None, new: Some("x".into()) };
        assert_eq!(select(project(&shop()), &[docs], &HashSet::new()).doubts, Vec::<String>::new());
    }

    #[test]
    fn doubts_are_named() {
        let c = |rel: &str| Change { rel: rel.into(), old: Some("a".into()), new: Some("b".into()) };
        let s = select(project(&shop()), &[c("pyproject.toml"), c("shop/rates.json")], &HashSet::new());
        assert_eq!(s.doubts.len(), 2, "{:?}", s.doubts);
        let s = after("tests/conftest.py", "import pytest\n\n@pytest.fixture\ndef client():\n    return 1\n");
        assert_eq!(s.doubts.len(), 1);
        assert_eq!(ids(&s), ["tests/test_api.py::TestApi::test_index"]);
        // A plugin nobody imports, in a project that loads modules by name.
        let mut files = shop();
        files.push(("shop/load.py", "import importlib\ndef load(n):\n    return importlib.import_module(n)\n"));
        files.push(("shop/plugin.py", "def run():\n    return 1\n"));
        let c = change(&mut files, "shop/plugin.py", "def run():\n    return 2\n");
        assert_eq!(select(project(&files), &[c], &HashSet::new()).doubts.len(), 1);
    }

    #[test]
    fn changed_tests_new_and_deleted_files() {
        let s = after("tests/test_api.py", "class TestApi:\n    def test_index(self, client):\n        client.get('/x')\n    def test_plain(self):\n        pass\n\ndef test_patched(mocker):\n    mocker.patch('shop.cart.total')\n");
        assert_eq!(ids(&s), ["tests/test_api.py::TestApi::test_index"]);
        let mut files = shop();
        files.push(("tests/test_new.py", "def test_new(): pass\n"));
        let new = Change { rel: "tests/test_new.py".into(), old: None, new: Some("def test_new(): pass\n".into()) };
        assert_eq!(ids(&select(project(&files), &[new], &HashSet::new())), ["tests/test_new.py"]);
        let mut files = shop();
        let at = files.iter().position(|f| f.0 == "shop/other.py").unwrap();
        let gone = Change { rel: "shop/other.py".into(), old: Some(files.remove(at).1.into()), new: None };
        assert_eq!(ids(&select(project(&files), &[gone], &HashSet::new())), ["tests/test_other.py"]);
    }

    #[test]
    fn a_data_file_and_a_recorded_run() {
        let mut files = shop();
        files.push(("shop/rates.py", "import json\nRATES = json.load(open('rates.json'))\n"));
        files.push(("tests/test_rates.py", "from shop.rates import RATES\n\ndef test_rates():\n    assert RATES\n"));
        let c = Change { rel: "shop/rates.json".into(), old: Some("1".into()), new: Some("2".into()) };
        let s = select(project(&files), &[c], &HashSet::from(["tests/test_cart.py::test_name".to_string()]));
        assert_eq!(ids(&s), ["tests/test_cart.py::test_name", "tests/test_rates.py"]);
        assert!(s.doubts.is_empty());
    }

    #[test]
    fn long_command_lines_name_files() {
        let t = |i: usize| Chosen { rel: "tests/test_long.py".into(), scope: vec![format!("test_{i}")], why: String::new() };
        assert_eq!(targets(&[t(1)]).unwrap(), ["tests/test_long.py::test_1"]);
        assert_eq!(targets(&(0..2000).map(t).collect::<Vec<_>>()).unwrap(), ["tests/test_long.py"]);
        assert_eq!(changed_lines(&Change { rel: "a".into(), old: Some("a\nb\nc\n".into()), new: Some("a\nB\nc\n".into()) }), HashSet::from([1]));
    }
}
