//! The facts of every Python file of a project, and which file a module name means.

use crate::facts::{Facts, Import};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

/// Larger files are generated or data; they are left out.
const MAX_FILE: u64 = 2 << 20;

#[derive(Clone)]
pub struct File {
    /// Relative to the root, with `/`.
    pub rel: String,
    pub facts: Facts,
}

#[derive(Clone)]
pub struct Project {
    pub files: Vec<File>,
    by_rel: HashMap<String, usize>,
    /// Dotted names from every import root.
    modules: HashMap<String, usize>,
    sources: Vec<String>,
}

pub fn is_python(rel: &str) -> bool {
    rel.ends_with(".py")
}

/// `test_x.py`, `x_test.py`, `conftest.py`, and what lies in a folder of tests.
pub fn is_test_path(rel: &str) -> bool {
    let (dir, name) = rel.rsplit_once('/').unwrap_or(("", rel));
    is_test_file(rel) || name == "conftest.py" || dir.split('/').any(|d| d == "tests" || d == "test")
}

/// A file test runners collect from.
pub fn is_test_file(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    name.ends_with(".py") && (name.starts_with("test_") || name.ends_with("_test.py") || name == "tests.py")
}

/// `pkg/mod.py` → `pkg.mod`, `pkg/__init__.py` → `pkg`.
fn dotted(rel: &str) -> String {
    let stem = rel.strip_suffix(".py").unwrap_or(rel);
    let stem = stem.strip_suffix("/__init__").unwrap_or(stem);
    stem.replace('/', ".")
}

/// The folder of a file, "" at the root.
pub fn folder(rel: &str) -> &str {
    rel.rsplit_once('/').map_or("", |(d, _)| d)
}

/// `read` of the path and the text of every Python file, on several threads, in no order.
/// `texts` has the unsaved ones. `None` when it was cancelled.
pub fn each_python<T: Send>(
    root: &Path,
    files: &[String],
    texts: &HashMap<String, String>,
    cancel: &AtomicBool,
    read: impl Fn(&str, &str) -> Option<T> + Sync,
) -> Option<Vec<T>> {
    let python: Vec<&String> = files.iter().filter(|f| is_python(f)).collect();
    let next = AtomicUsize::new(0);
    let out = Mutex::new(Vec::with_capacity(python.len()));
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 8).min(python.len().max(1));
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                let mut mine = Vec::new();
                while !cancel.load(Ordering::Relaxed) {
                    let Some(rel) = python.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
                    let on_disk = || {
                        let path = root.join(rel);
                        let small = std::fs::metadata(&path).is_ok_and(|m| m.len() <= MAX_FILE);
                        small.then(|| std::fs::read(&path).ok()).flatten().map(|b| String::from_utf8_lossy(&b).into_owned())
                    };
                    let found = match texts.get(*rel) {
                        Some(t) => read(rel, t),
                        None => on_disk().and_then(|t| read(rel, &t)),
                    };
                    mine.extend(found);
                }
                out.lock().unwrap_or_else(|e| e.into_inner()).extend(mine);
            });
        }
    });
    (!cancel.load(Ordering::Relaxed)).then(|| out.into_inner().unwrap_or_else(|e| e.into_inner()))
}

impl Project {
    /// Reads the Python files among `files` on several threads. `texts`: unsaved files by
    /// relative path. None when cancelled.
    pub fn read(root: &Path, files: &[String], texts: &HashMap<String, String>, cancel: &AtomicBool) -> Option<Project> {
        let files = each_python(root, files, texts, cancel, |rel, text| Some(File { rel: rel.to_string(), facts: Facts::read(text)? }))?;
        let marked = project::Structure::load(root);
        let sources: Vec<String> = marked.sources.iter().chain(&marked.tests).filter(|s| !s.is_empty()).cloned().collect();
        Some(Self::new(files, &sources))
    }

    /// `sources`: folders modules are imported from besides the root and `src`.
    pub fn new(mut files: Vec<File>, sources: &[String]) -> Project {
        files.sort_by(|a, b| a.rel.cmp(&b.rel));
        let by_rel = files.iter().enumerate().map(|(i, f)| (f.rel.clone(), i)).collect();
        let mut modules = HashMap::new();
        for (i, f) in files.iter().enumerate() {
            modules.insert(dotted(&f.rel), i);
        }
        for (i, f) in files.iter().enumerate() {
            for s in sources.iter().map(String::as_str).chain(["src"]) {
                if let Some(rest) = f.rel.strip_prefix(s).and_then(|r| r.strip_prefix('/')) {
                    modules.entry(dotted(rest)).or_insert(i);
                }
            }
        }
        Project { files, by_rel, modules, sources: sources.to_vec() }
    }

    /// The project with other files besides its own.
    pub fn with(mut self, more: Vec<File>) -> Project {
        self.files.extend(more);
        Self::new(self.files, &self.sources)
    }

    pub fn file(&self, rel: &str) -> Option<usize> {
        self.by_rel.get(rel).copied()
    }

    /// The file of the module `name`, imported in the file `from`.
    pub fn module(&self, from: usize, name: &str) -> Option<usize> {
        if name.is_empty() {
            return None;
        }
        // Scripts and tests import what lies beside them.
        let beside = || {
            let dir = folder(&self.files[from].rel);
            let path = name.replace('.', "/");
            let at = if dir.is_empty() { path } else { format!("{dir}/{path}") };
            self.file(&format!("{at}.py")).or_else(|| self.file(&format!("{at}/__init__.py")))
        };
        self.modules.get(name).copied().or_else(beside)
    }

    /// The file `import`'s module is, and the name taken from it (`None`: the module itself,
    /// also for `from package import module`).
    pub fn target<'a>(&self, from: usize, import: &'a Import) -> Option<(usize, Option<&'a str>)> {
        let name = import.name.as_deref();
        if import.level > 0 {
            let mut dir = folder(&self.files[from].rel);
            for _ in 1..import.level {
                dir = folder(dir);
            }
            let mut base = dir.to_string();
            for part in import.module.split('.').filter(|p| !p.is_empty()) {
                if !base.is_empty() {
                    base.push('/');
                }
                base.push_str(part);
            }
            let find = |at: &str| self.file(&format!("{at}.py")).or_else(|| self.file(&format!("{at}/__init__.py")));
            if let Some(n) = name.filter(|n| *n != "*") {
                if let Some(f) = find(&if base.is_empty() { n.to_string() } else { format!("{base}/{n}") }) {
                    return Some((f, None));
                }
            }
            return Some((find(&base).or_else(|| self.file("__init__.py").filter(|_| base.is_empty()))?, name));
        }
        if let Some(n) = name.filter(|n| *n != "*") {
            if let Some(f) = self.module(from, &format!("{}.{n}", import.module)) {
                return Some((f, None));
            }
        }
        Some((self.module(from, &import.module)?, name))
    }

    /// A dotted path in a string (`"app.tasks.send"`): the module's file and what is left.
    pub fn dotted<'a>(&self, path: &'a str) -> Option<(usize, Option<&'a str>)> {
        let mut end = path.len();
        loop {
            if let Some(&f) = self.modules.get(&path[..end]) {
                let rest = path[end..].trim_start_matches('.').split('.').next().filter(|r| !r.is_empty());
                return Some((f, rest));
            }
            end = path[..end].rfind('.')?;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn project(files: &[(&str, &str)]) -> Project {
        let files = files.iter().map(|(rel, text)| File { rel: rel.to_string(), facts: Facts::read(text).unwrap() }).collect();
        Project::new(files, &["lib".to_string()])
    }

    #[test]
    fn modules_are_found_from_every_root() {
        let p = project(&[
            ("app/__init__.py", ""),
            ("app/core/__init__.py", ""),
            ("app/core/db.py", ""),
            ("app/views.py", "from .core import db\nfrom .core.db import x\nfrom . import core\nfrom ..app import views\nimport app.core.db\nfrom app.core import db as d, nothing\n"),
            ("src/pkg/a.py", ""),
            ("lib/tool.py", ""),
            ("tests/helpers.py", ""),
            ("tests/test_a.py", "import helpers\nimport pkg.a\nimport tool\nimport json\n"),
        ]);
        let at = |rel: &str| {
            let i = p.file(rel).unwrap();
            p.files[i].facts.imports.iter().map(|im| p.target(i, im).map(|(f, n)| (p.files[f].rel.as_str(), n))).collect::<Vec<_>>()
        };
        assert_eq!(
            at("app/views.py"),
            [
                Some(("app/core/db.py", None)),
                Some(("app/core/db.py", Some("x"))),
                Some(("app/core/__init__.py", None)),
                Some(("app/views.py", None)),
                Some(("app/core/db.py", None)),
                Some(("app/core/db.py", None)),
                Some(("app/core/__init__.py", Some("nothing"))),
            ]
        );
        assert_eq!(at("tests/test_a.py"), [Some(("tests/helpers.py", None)), Some(("src/pkg/a.py", None)), Some(("lib/tool.py", None)), None]);
        assert_eq!(p.dotted("app.core.db.query.x").map(|(f, r)| (p.files[f].rel.as_str(), r)), Some(("app/core/db.py", Some("query"))));
        assert_eq!(p.dotted("nowhere.x"), None);
    }

    #[test]
    fn test_paths() {
        assert!(is_test_file("a/test_x.py") && is_test_file("x_test.py") && is_test_file("shop/tests.py"));
        assert!(!is_test_file("a/latest.py") && !is_test_file("tests/helpers.py"));
        assert!(is_test_path("tests/helpers.py") && is_test_path("conftest.py") && !is_test_path("app/contest.py"));
    }
}
