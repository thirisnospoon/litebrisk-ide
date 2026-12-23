//! Code nobody uses: functions, classes, methods, module variables and files whose name is
//! read nowhere else in the project. A wrong answer here costs more than a missed one, so a
//! name counts as used when anything mentions it: code, a string, a template, a
//! configuration file. What a framework calls (decorated functions, hooks, tests, settings,
//! migrations) is left out, and what may be called from outside is a group of its own.

use crate::affected::plain_decorator;
use crate::facts::{Def, Facts, Kind, MODULE};
use crate::project::{is_python, is_test_file, is_test_path, Project};
use i18n::{mark, tr, trf};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Templates, configuration and data that may name code.
const TEXT_EXT: &[&str] = &[
    "html", "htm", "jinja", "jinja2", "j2", "txt", "xml", "toml", "cfg", "ini", "yaml", "yml", "json", "sh", "bat", "cmd", "ps1", "service", "conf", "env", "ipynb", "pyi", "in", "mako",
];
const MAX_TEXT: u64 = 1 << 20;

/// How sure it is, the surest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Certainty {
    Unused,
    /// Read only by code that is unused itself.
    ByUnused,
    ByTests,
    Outside,
}

impl Certainty {
    pub const ALL: [Certainty; 4] = [Certainty::Unused, Certainty::ByUnused, Certainty::ByTests, Certainty::Outside];

    pub fn title(self) -> &'static str {
        match self {
            Certainty::Unused => mark("Nothing uses it"),
            Certainty::ByUnused => mark("Only unused code uses it"),
            Certainty::ByTests => mark("Only tests use it"),
            Certainty::Outside => mark("May be used from outside the project"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum What {
    Function,
    Method,
    Class,
    Variable,
    File,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Unused {
    pub rel: String,
    /// `Class.method`; the file's name for a file.
    pub name: String,
    pub what: What,
    /// The name's place, 0-based.
    pub line: usize,
    pub col: usize,
    /// The whole definition, in bytes.
    pub range: std::ops::Range<usize>,
    pub certainty: Certainty,
    pub note: String,
}

impl Unused {
    /// What the baseline remembers: a place that survives edits.
    pub fn key(&self) -> String {
        if self.what == What::File { self.rel.clone() } else { format!("{}::{}", self.rel, self.name) }
    }
}

/// Names that frameworks and tools look up in a module.
const MODULE_NAMES: &[&str] = &[
    "app", "application", "urlpatterns", "app_name", "handler400", "handler403", "handler404", "handler500", "register", "pytest_plugins", "pytestmark", "revision", "down_revision", "branch_labels", "depends_on", "collect_ignore", "collect_ignore_glob", "default_app_config", "celery", "main", "setup", "lambda_handler", "handler", "bind", "workers", "load_tests", "setUpModule", "tearDownModule", "setup_module", "teardown_module", "setup_function", "teardown_function", "fields", "extensions", "project", "copyright", "author", "release", "version", "logger", "log",
];

/// Folders whose modules a framework finds by itself.
const LOADED_DIRS: &[&str] = &["migrations", "alembic", "versions", "commands", "templatetags", "docs", "examples", "scripts", "bin", "tools", "notebooks", "plugins", "hooks"];

/// Modules frameworks and tools find by name.
const LOADED_FILES: &[&str] = &[
    "__init__.py", "__main__.py", "setup.py", "conftest.py", "manage.py", "wsgi.py", "asgi.py", "admin.py", "apps.py", "models.py", "signals.py", "receivers.py", "urls.py", "tasks.py", "celery.py", "celeryconfig.py", "settings.py", "translation.py", "noxfile.py", "fabfile.py", "dodo.py", "locustfile.py", "env.py", "context_processors.py", "sitecustomize.py", "main.py", "app.py",
];

fn file_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

fn in_loaded_dir(rel: &str) -> bool {
    rel.rsplit_once('/').is_some_and(|(d, _)| d.split('/').any(|d| LOADED_DIRS.contains(&d)))
}

fn is_settings(rel: &str) -> bool {
    let name = file_name(rel).to_lowercase();
    ["settings", "config", "conf", "constants"].iter().any(|s| name.contains(s)) || rel.split('/').any(|d| d == "settings" || d == "config")
}

fn dunder(n: &str) -> bool {
    n.len() > 4 && n.starts_with("__") && n.ends_with("__")
}

/// Every word of the project's texts besides Python code: templates, configuration, notebooks.
pub fn text_words(root: &Path, files: &[String], cancel: &AtomicBool) -> HashSet<String> {
    let mut out = HashSet::new();
    for f in files.iter().filter(|f| !is_python(f)) {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let name = file_name(f).to_lowercase();
        let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
        if !(TEXT_EXT.contains(&ext) || ["dockerfile", "makefile", "procfile", "justfile", "jenkinsfile"].iter().any(|n| name.starts_with(n))) {
            continue;
        }
        let path = root.join(f);
        if std::fs::metadata(&path).map_or(true, |m| m.len() > MAX_TEXT) {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else { continue };
        for w in String::from_utf8_lossy(&bytes).split(|c: char| c != '_' && !c.is_alphanumeric()).filter(|w| w.len() > 1) {
            if !out.contains(w) {
                out.insert(w.to_string());
            }
        }
    }
    out
}

/// Whether the project is a library, whose public names others import: `pyproject.toml` or
/// `setup.py` builds a package and nothing in it starts a server or a script.
pub fn is_library(root: &Path, files: &[String]) -> bool {
    let built = std::fs::read_to_string(root.join("pyproject.toml")).is_ok_and(|t| t.contains("[build-system]") || t.contains("[tool.poetry]"))
        || root.join("setup.py").is_file();
    built && !files.iter().any(|f| matches!(file_name(f), "manage.py" | "wsgi.py" | "asgi.py"))
}

/// Who reads a name, over the whole project.
#[derive(Default)]
struct Readers {
    /// (file, owner) of every place, with whether it reads an attribute.
    code: Vec<(usize, u32)>,
    /// A string, a template, an `__all__`: somebody we cannot follow.
    mentioned: bool,
}

struct Names<'a> {
    readers: HashMap<&'a str, Readers>,
    prefixes: Vec<&'a str>,
    /// Classes by name, with their file.
    classes: HashMap<&'a str, Vec<(usize, usize)>>,
}

impl<'a> Names<'a> {
    fn new(p: &'a Project, words: &'a HashSet<String>) -> Self {
        let mut readers: HashMap<&str, Readers> = HashMap::new();
        let mut prefixes = HashSet::new();
        let mut classes: HashMap<&str, Vec<(usize, usize)>> = HashMap::new();
        // Only names that are defined somewhere matter.
        for f in &p.files {
            for d in &f.facts.defs {
                readers.entry(&d.name).or_default();
            }
        }
        for (i, f) in p.files.iter().enumerate() {
            for u in &f.facts.uses {
                if let Some(r) = readers.get_mut(f.facts.name(u.name)) {
                    r.code.push((i, u.owner));
                }
            }
            for im in &f.facts.imports {
                if let Some(r) = im.name.as_deref().and_then(|n| readers.get_mut(n)) {
                    r.code.push((i, im.owner));
                }
            }
            for w in f.facts.words.iter().map(|w| &**w).chain(f.facts.exports.iter().flatten().map(String::as_str)) {
                if let Some(r) = readers.get_mut(w) {
                    r.mentioned = true;
                }
            }
            prefixes.extend(f.facts.prefixes.iter().map(|p| p.rsplit('.').next().unwrap_or(p)).filter(|p| p.len() >= 3));
            for (k, d) in f.facts.defs.iter().enumerate().filter(|(_, d)| d.kind == Kind::Class) {
                classes.entry(&d.name).or_default().push((i, k));
            }
        }
        for w in words {
            if let Some(r) = readers.get_mut(w.as_str()) {
                r.mentioned = true;
            }
        }
        Names { readers, prefixes: prefixes.into_iter().collect(), classes }
    }

    fn mentioned(&self, name: &str) -> bool {
        self.readers.get(name).is_some_and(|r| r.mentioned) || self.prefixes.iter().any(|p| name.starts_with(p))
    }
}

/// A class's ancestors: whether one of them, or of its descendants, has the member, and the
/// first base that is not in the project.
fn family(p: &Project, names: &Names, file: usize, class: usize, member: &str) -> (bool, Option<String>) {
    let has = |f: usize, c: usize| p.files[f].facts.defs.iter().any(|d| d.parent == c as u32 && d.name == member);
    let mut outside = None;
    let mut seen = HashSet::from([(file, class)]);
    let mut stack = vec![(file, class)];
    while let Some((f, c)) = stack.pop() {
        for b in &p.files[f].facts.defs[c].bases {
            if b.contains('=') && !b.contains('[') {
                // `metaclass=M`
                continue;
            }
            let base = b.split('[').next().unwrap_or(b);
            let base = base.rsplit('.').next().unwrap_or(base).trim();
            if matches!(base, "object" | "ABC" | "Generic" | "Exception" | "ValueError" | "RuntimeError") {
                continue;
            }
            match names.classes.get(base) {
                Some(found) => {
                    for &at in found {
                        if seen.insert(at) {
                            if has(at.0, at.1) {
                                return (true, None);
                            }
                            stack.push(at);
                        }
                    }
                }
                None => outside = outside.or_else(|| Some(b.clone())),
            }
        }
    }
    // Somebody below overrides it: called through this one's name by a base we do not see.
    let name = p.files[file].facts.defs[class].name.as_str();
    let below = p.files.iter().enumerate().any(|(i, f)| {
        f.facts.defs.iter().enumerate().any(|(k, d)| {
            d.kind == Kind::Class && d.bases.iter().any(|b| b.split('[').next().unwrap_or(b).rsplit('.').next() == Some(name)) && has(i, k)
        })
    });
    (below, outside)
}

/// Whether frameworks, runners or Python itself may use the definition without naming it.
fn called_by_others(rel: &str, facts: &Facts, d: &Def) -> bool {
    let n = d.name.as_str();
    dunder(n)
        || n == "_"
        || n.starts_with("pytest_")
        || d.decorators.iter().any(|x| !plain_decorator(&x.name))
        || d.parent == MODULE && MODULE_NAMES.contains(&n)
        || is_test_file(rel) && (n.starts_with("test") || n.starts_with("Test") || n.ends_with("Test") || n.ends_with("Tests"))
        || matches!(n, "setUp" | "tearDown" | "setUpClass" | "tearDownClass" | "setup_method" | "teardown_method" | "setup_class" | "teardown_class" | "asyncSetUp" | "asyncTearDown")
        || facts.exports.as_ref().is_some_and(|e| e.iter().any(|x| x == n))
}

/// `words`: see [`text_words`]. `library`: public names may have users elsewhere.
/// `used`: the baseline, keys of [`Unused::key`].
pub fn find(p: &Project, words: &HashSet<String>, library: bool, used: &HashSet<String>) -> Vec<Unused> {
    let names = Names::new(p, words);
    let mut out: Vec<(usize, Option<usize>, Unused)> = unused_files(p, words).into_iter().map(|(i, u)| (i, None, u)).collect();
    let dead_files: HashSet<usize> = out.iter().map(|o| o.0).collect();
    // Definitions that could be reported, with the reason to be careful.
    let mut open: Vec<(usize, usize, Option<String>)> = Vec::new();
    for (i, f) in p.files.iter().enumerate() {
        let facts = &f.facts;
        if facts.broken || dead_files.contains(&i) || in_loaded_dir(&f.rel) || file_name(&f.rel) == "conftest.py" {
            continue;
        }
        for (k, d) in facts.defs.iter().enumerate() {
            let top = d.parent == MODULE;
            let what_ok = match d.kind {
                Kind::Function => top,
                Kind::Class => top,
                Kind::Method => facts.defs[d.parent as usize].parent == MODULE,
                Kind::Variable => top && !facts.namespace && !is_settings(&f.rel) && file_name(&f.rel) != "setup.py",
                Kind::Attribute | Kind::Statement | Kind::Main => false,
            };
            if !what_ok || names.mentioned(&d.name) || called_by_others(&f.rel, facts, d) {
                continue;
            }
            let mut careful = None;
            if d.kind == Kind::Method {
                let class = d.parent as usize;
                let c = &facts.defs[class];
                if c.bases.iter().any(|b| b.split('[').next().unwrap_or(b).ends_with("Protocol")) || d.decorators.iter().any(|x| x.name.ends_with("abstractmethod")) {
                    continue;
                }
                let (related, outside) = family(p, &names, i, class, &d.name);
                if related {
                    continue;
                }
                careful = outside.map(|b| trf("{base} may call it", &[("base", &b)]));
            } else if d.kind == Kind::Class {
                // Django models, admin classes and the like are found through their base.
                let outside = d.bases.iter().find(|b| b.contains('.') && !b.contains('='));
                careful = outside.map(|b| trf("{base} may know of it", &[("base", b)]));
            }
            if careful.is_none() && library && !d.name.starts_with('_') && !is_test_path(&f.rel) && !f.rel.split('/').any(|d| d.starts_with('_') && !d.starts_with("__")) {
                careful = Some(tr("public in a library").into());
            }
            open.push((i, k, careful));
        }
    }
    // Reads by code that is unused itself do not count: repeat until nothing changes.
    let mut dead: HashSet<(usize, usize)> = HashSet::new();
    let mut found: HashMap<(usize, usize), Certainty> = HashMap::new();
    loop {
        let before = found.len();
        for (i, k, _) in &open {
            if found.contains_key(&(*i, *k)) {
                continue;
            }
            let d = &p.files[*i].facts.defs[*k];
            let same = |f: usize, o: u32| f == *i && p.files[f].facts.within(o, *k as u32);
            let readers: Vec<(usize, u32)> = names.readers.get(d.name.as_str()).map(|r| r.code.iter().copied().filter(|&(f, o)| !same(f, o)).collect()).unwrap_or_default();
            let is_dead = |&(f, o): &(usize, u32)| {
                dead_files.contains(&f) || {
                    let mut o = o;
                    loop {
                        if o == MODULE {
                            break false;
                        }
                        if dead.contains(&(f, o as usize)) {
                            break true;
                        }
                        o = p.files[f].facts.defs[o as usize].parent;
                    }
                }
            };
            let certainty = if readers.is_empty() {
                Certainty::Unused
            } else if readers.iter().all(is_dead) {
                Certainty::ByUnused
            } else if !is_test_path(&p.files[*i].rel) && readers.iter().all(|r| is_dead(r) || is_test_path(&p.files[r.0].rel)) {
                Certainty::ByTests
            } else {
                continue;
            };
            found.insert((*i, *k), certainty);
        }
        dead.extend(found.keys().copied());
        if found.len() == before {
            break;
        }
    }
    for (i, k, careful) in open {
        let Some(&certainty) = found.get(&(i, k)) else { continue };
        let f = &p.files[i];
        // The members of an unused class go with it.
        let mut parent = f.facts.defs[k].parent;
        let mut inside = false;
        while parent != MODULE {
            inside |= dead.contains(&(i, parent as usize));
            parent = f.facts.defs[parent as usize].parent;
        }
        if inside {
            continue;
        }
        let d = &f.facts.defs[k];
        let what = match d.kind {
            Kind::Function => What::Function,
            Kind::Method => What::Method,
            Kind::Class => What::Class,
            _ => What::Variable,
        };
        let u = Unused {
            rel: f.rel.clone(),
            name: f.facts.qualified(k),
            what,
            line: d.line,
            col: d.col,
            range: d.range.clone(),
            certainty: if careful.is_some() { Certainty::Outside } else { certainty },
            note: careful.unwrap_or_default(),
        };
        out.push((i, Some(k), u));
    }
    let mut out: Vec<Unused> = out.into_iter().map(|o| o.2).filter(|u| !used.contains(&u.key())).collect();
    out.sort_by(|a, b| (a.certainty, &a.rel, a.line).cmp(&(b.certainty, &b.rel, b.line)));
    out
}

/// Modules nothing imports or names, which do nothing when run either.
fn unused_files(p: &Project, words: &HashSet<String>) -> Vec<(usize, Unused)> {
    let mut used: HashSet<usize> = HashSet::new();
    let mut tests: HashSet<usize> = HashSet::new();
    let mut mentioned: HashSet<&str> = words.iter().map(String::as_str).collect();
    let mut dynamic = Vec::new();
    for (i, f) in p.files.iter().enumerate() {
        for im in &f.facts.imports {
            if let Some((t, _)) = p.target(i, im).filter(|t| t.0 != i) {
                if is_test_path(&f.rel) { tests.insert(t) } else { used.insert(t) };
            }
        }
        mentioned.extend(f.facts.words.iter().map(|w| &**w));
        // `import_module(f"app.plugins.{name}")`
        dynamic.extend(f.facts.prefixes.iter().filter(|p| p.contains('.')).map(|p| p.trim_end_matches(|c| c != '.').trim_end_matches('.').replace('.', "/")));
    }
    let mut out = Vec::new();
    for (i, f) in p.files.iter().enumerate() {
        let name = file_name(&f.rel);
        let stem = name.trim_end_matches(".py");
        let facts = &f.facts;
        let runs = facts.defs.iter().any(|d| d.kind == Kind::Main || d.kind == Kind::Statement) || facts.uses.iter().any(|u| u.owner == MODULE);
        let registers = facts.defs.iter().any(|d| d.decorators.iter().any(|x| !plain_decorator(&x.name)));
        if used.contains(&i)
            || facts.broken
            || facts.defs.is_empty()
            || runs
            || registers
            || LOADED_FILES.contains(&name)
            || in_loaded_dir(&f.rel)
            || is_test_path(&f.rel)
            || is_settings(&f.rel)
            || mentioned.contains(stem)
            || dynamic.iter().any(|d| f.rel.contains(&format!("{d}/")))
        {
            continue;
        }
        out.push((
            i,
            Unused {
                rel: f.rel.clone(),
                name: name.to_string(),
                what: What::File,
                line: 0,
                col: 0,
                range: 0..0,
                certainty: if tests.contains(&i) { Certainty::ByTests } else { Certainty::Unused },
                note: String::new(),
            },
        ));
    }
    out
}

/// The baseline "this is used", kept in the project's state folder.
pub fn baseline_file(root: &Path) -> PathBuf {
    project::state_file(root, "used.json")
}

pub fn load_baseline(root: &Path) -> HashSet<String> {
    std::fs::read_to_string(baseline_file(root)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_baseline(root: &Path, used: &HashSet<String>) -> std::io::Result<()> {
    let mut all: Vec<&String> = used.iter().collect();
    all.sort();
    crate::save_state(root, &baseline_file(root), &all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::project;

    fn found(files: &[(&str, &str)], words: &[&str], library: bool) -> Vec<(String, Certainty)> {
        let words = words.iter().map(|w| w.to_string()).collect();
        find(&project(files), &words, library, &HashSet::new()).into_iter().map(|u| (u.key(), u.certainty)).collect()
    }

    fn at(k: &str, c: Certainty) -> (String, Certainty) {
        (k.to_string(), c)
    }

    #[test]
    fn groups_by_certainty() {
        let files = [
            ("core/a.py", "import json\nLIMIT = 3\nOLD = 4\n\ndef used():\n    return LIMIT\n\ndef lost():\n    return helper()\n\ndef helper():\n    return helper\n\ndef checked():\n    pass\n\nclass Gone:\n    def m(self):\n        pass\n\nclass Kept:\n    def called(self): pass\n    def forgotten(self): pass\n    def __repr__(self): return ''\n"),
            ("core/b.py", "from core.a import used, Kept\nused()\nKept().called()\n"),
            ("tests/test_a.py", "from core.a import checked\n\ndef test_it():\n    checked()\n"),
        ];
        use Certainty::*;
        assert_eq!(
            found(&files, &[], false),
            [
                at("core/a.py::OLD", Unused),
                at("core/a.py::lost", Unused),
                at("core/a.py::Gone", Unused),
                at("core/a.py::Kept.forgotten", Unused),
                at("core/a.py::helper", ByUnused),
                at("core/a.py::checked", ByTests),
            ]
        );
        // The names of a library may have users elsewhere; private ones do not.
        let lib = found(&[("lib/x.py", "def public(): pass\ndef _private(): pass\n"), ("lib/__init__.py", "import lib.x\n")], &[], true);
        assert_eq!(lib, [at("lib/x.py::_private", Unused), at("lib/x.py::public", Outside)]);
    }

    #[test]
    fn what_frameworks_use_is_left_out() {
        let files = [
            ("web/views.py", "from flask import Blueprint\nimport web.sig\nbp = Blueprint('x')\n__all__ = ['exported']\n\n@bp.route('/')\ndef index(): pass\n\n@receiver(saved)\ndef on_save(sender): pass\n\n@app.task\ndef send(): pass\n\ndef exported(): pass\ndef in_template(): pass\ndef by_getattr(): pass\ndef handle_get(): pass\n\ndef go(o, k):\n    getattr(o, 'by_getattr')\n    return getattr(o, f'handle_{k}')\ngo(1, 2)\n"),
            ("web/sig.py", "class Hook(base.View):\n    def get(self, request): pass\n\nclass Shape:\n    def area(self): pass\nclass Square(Shape):\n    def area(self): pass\nHook, Square\n"),
            ("web/settings.py", "DEBUG = True\n"),
            ("web/migrations/0001_x.py", "class Migration: pass\ndef forwards(a): pass\n"),
            ("web/management/commands/load.py", "class Command: pass\n"),
            ("tests/conftest.py", "import pytest\n@pytest.fixture\ndef client(): pass\ndef pytest_configure(): pass\n"),
            ("tests/test_v.py", "class TestV:\n    def setup_method(self): pass\n    def test_a(self): pass\ndef test_b(client): pass\n"),
        ];
        // A method of a class with a base from a package may be called by it.
        assert_eq!(found(&files, &["in_template"], false), [at("web/sig.py::Hook.get", Certainty::Outside)]);
    }

    #[test]
    fn files_nobody_imports() {
        let files = [
            ("app/old.py", "def f(): pass\n"),
            ("app/script.py", "def f(): pass\nif __name__ == '__main__':\n    f()\n"),
            ("app/named.py", "def g(): pass\n"),
            ("app/plug/a.py", "def h(): pass\n"),
            ("app/run.py", "import importlib\nimportlib.import_module(f'app.plug.{n}')\n"),
        ];
        assert_eq!(found(&files, &["named", "g", "h"], false), [at("app/old.py", Certainty::Unused)]);
    }

    #[test]
    fn the_baseline_hides_what_is_used() {
        let p = project(&[("a.py", "def f(): pass\ndef g(): pass\nprint(1)\n")]);
        let used = HashSet::from(["a.py::f".to_string()]);
        let left = find(&p, &HashSet::new(), false, &used);
        assert_eq!(left.iter().map(|u| u.key()).collect::<Vec<_>>(), ["a.py::g"]);
        assert_eq!((left[0].line, left[0].col), (1, 4));
    }
}
