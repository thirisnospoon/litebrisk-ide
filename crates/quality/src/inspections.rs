//! The own inspections (`syntax::inspections`) on files of a project: where the modules a file
//! imports lie, so that base classes are found in other files, the standard library and the
//! installed packages, and which fixtures the `conftest.py` files above it have. Files are
//! only read, each once until it changes.

use crate::project::is_test_path;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
use syntax::inspections::{check, Context, Finding, ModuleFacts, Modules};
use syntax::{parse_full, Lang, Tree};

/// Larger files are generated or data.
const MAX_FILE: u64 = 2 << 20;
/// Files kept; past it the memory is given back and filled anew.
const MAX_KEPT: usize = 600;

type Kept<T> = Mutex<HashMap<PathBuf, (Option<SystemTime>, Option<Arc<T>>)>>;

/// Checks files of one project.
pub struct Inspector {
    root: PathBuf,
    /// Folders modules are imported from, the first match wins.
    roots: Vec<PathBuf>,
    modules: Kept<ModuleFacts>,
    fixtures: Kept<Vec<String>>,
}

/// The standard library of the interpreter `python`, a virtual environment's included.
pub fn stdlib(python: &Path) -> Option<PathBuf> {
    let dir = python.parent()?;
    let venv = [Some(dir), dir.parent()].into_iter().flatten().find_map(|d| std::fs::read_to_string(d.join("pyvenv.cfg")).ok());
    let home = venv.and_then(|cfg| cfg.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == "home").map(|(_, v)| PathBuf::from(v.trim()))));
    let home = home.unwrap_or_else(|| dir.to_path_buf());
    let has_os = |d: PathBuf| d.join("os.py").is_file().then_some(d);
    let windows = has_os(home.join("Lib"));
    windows.or_else(|| std::fs::read_dir(home.parent()?.join("lib")).ok()?.flatten().find_map(|d| has_os(d.path())))
}

impl Inspector {
    /// `roots`: the folders the project's modules, the installed packages and the standard
    /// library ([`stdlib`]) are in.
    pub fn new(root: &Path, roots: Vec<PathBuf>) -> Inspector {
        Inspector { root: root.to_path_buf(), roots, modules: Default::default(), fixtures: Default::default() }
    }

    /// The problems of `text`, the text of `file`. Blocks: it reads the files of base classes.
    pub fn check(&self, file: &Path, tree: &Tree, text: &str) -> Vec<Finding> {
        let rel = file.strip_prefix(&self.root).unwrap_or(file).to_string_lossy().replace('\\', "/");
        let tests = is_test_path(&rel);
        let fixtures = if tests { self.outer_fixtures(file) } else { Vec::new() };
        check(tree, text, &Context { file, tests, modules: self, fixtures: &fixtures })
    }

    /// The fixtures (and what they take) of the `conftest.py` files from `file` up to the project's folder.
    fn outer_fixtures(&self, file: &Path) -> Vec<String> {
        let mut out = Vec::new();
        for dir in file.ancestors().skip(1).take_while(|d| d.starts_with(&self.root)) {
            let conftest = dir.join("conftest.py");
            if conftest != file && conftest.is_file() {
                let names = kept(&self.fixtures, &conftest, syntax::fixtures::parameters);
                out.extend(names.iter().flat_map(|n| n.iter().cloned()));
            }
        }
        out
    }

    /// The file of a module: `dir/a/b.py`, or the package `dir/a/b/`.
    fn file_of(dir: &Path, dotted: &str) -> Option<PathBuf> {
        let mut path = dir.to_path_buf();
        path.extend(dotted.split('.').filter(|p| !p.is_empty()));
        let package = path.join("__init__.py");
        if package.is_file() {
            return Some(package);
        }
        // `.` alone is the package itself.
        path.file_name()?;
        path.set_extension("py");
        path.is_file().then_some(path)
    }
}

/// What `read` finds in the file at `path`, remembered until the file changes.
fn kept<T>(all: &Kept<T>, path: &Path, read: impl FnOnce(&Tree, &str) -> T) -> Option<Arc<T>> {
    let meta = std::fs::metadata(path).ok()?;
    let at = meta.modified().ok();
    if let Some((_, found)) = all.lock().unwrap_or_else(|e| e.into_inner()).get(path).filter(|(t, _)| *t == at) {
        return found.clone();
    }
    let text = (meta.len() <= MAX_FILE).then(|| std::fs::read(path).ok()).flatten().map(|b| String::from_utf8_lossy(&b).into_owned());
    let found = text.and_then(|text| Some(Arc::new(read(&parse_full(Lang::Python, &text, None)?, &text))));
    let mut all = all.lock().unwrap_or_else(|e| e.into_inner());
    if all.len() >= MAX_KEPT {
        all.clear();
    }
    all.insert(path.to_path_buf(), (at, found.clone()));
    found
}

impl Modules for Inspector {
    fn load(&self, from: &Path, module: &str) -> Option<(PathBuf, Arc<ModuleFacts>)> {
        let name = module.trim_start_matches('.');
        let path = match module.len() - name.len() {
            // Scripts and tests import what lies beside them.
            0 => self.roots.iter().map(PathBuf::as_path).chain(from.parent()).find_map(|r| Self::file_of(r, name))?,
            dots => Self::file_of(from.ancestors().nth(dots)?, name)?,
        };
        let facts = kept(&self.modules, &path, ModuleFacts::of)?;
        Some((path, facts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bases_and_fixtures_in_other_files() {
        let root = std::env::temp_dir().join(format!("litebrisk-inspector-{}", std::process::id())).join("проєкт 1");
        let write = |rel: &str, text: &str| {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, text).unwrap();
            p
        };
        write("app/__init__.py", "from .base import Thing as Base\n");
        write("app/base.py", "from abc import abstractmethod\nimport abc\n\nclass Thing(abc.ABC):\n    def __init__(self, size):\n        self.size = size\n\n    def show(self):\n        return self.size\n\n    @abstractmethod\n    def go(self): ...\n");
        write("conftest.py", "import pytest\n\n@pytest.fixture\ndef shop(): ...\n");
        let text = "from app import Base\n\nclass Box(Base):\n    def __init__(self, size):\n        self.x = 1\n\nBox(1)\n";
        let file = write("main.py", text);
        let i = Inspector::new(&root, vec![root.clone()]);
        let codes = |file: &Path, text: &str| i.check(file, &parse_full(Lang::Python, text, None).unwrap(), text).iter().map(|f| f.problem.code()).collect::<Vec<_>>();
        assert_eq!(codes(&file, text), ["abstract-methods", "missing-super-init"]);
        // From inside the package, and a base that is not found.
        let text = text.replace("from app import Base", "from .base import Thing as Base");
        assert_eq!(codes(&root.join("app").join("b.py"), &text), ["abstract-methods", "missing-super-init"]);
        assert!(codes(&file, &text.replace(".base", "gone")).is_empty());
        // A fixture of the conftest above may be overridden by a parameter.
        let test = "import pytest\n\n@pytest.mark.parametrize('shop, gone', [(1, 2)])\ndef test_a(): ...\n";
        assert_eq!(codes(&root.join("tests").join("test_a.py"), test), ["parametrize-names"]);
        // The base was changed.
        let later = SystemTime::now() + std::time::Duration::from_secs(5);
        let base = write("app/base.py", "class Thing:\n    def go(self): ...\n");
        std::fs::File::options().write(true).open(&base).unwrap().set_modified(later).unwrap();
        assert!(codes(&file, &text.replace(".base", "app")).is_empty());
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn the_standard_library() {
        let dir = std::env::temp_dir().join(format!("litebrisk-stdlib-{}", std::process::id()));
        for d in ["py/Lib", "venv/Scripts", "usr/bin", "usr/lib/python3.12"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        std::fs::write(dir.join("py/Lib/os.py"), "").unwrap();
        std::fs::write(dir.join("usr/lib/python3.12/os.py"), "").unwrap();
        std::fs::write(dir.join("venv/pyvenv.cfg"), format!("home = {}\nversion = 3.12\n", dir.join("py").display())).unwrap();
        assert_eq!(stdlib(&dir.join("venv").join("Scripts").join("python.exe")), Some(dir.join("py").join("Lib")));
        assert_eq!(stdlib(&dir.join("py").join("python.exe")), Some(dir.join("py").join("Lib")));
        assert_eq!(stdlib(&dir.join("usr").join("bin").join("python3")), Some(dir.join("usr").join("lib").join("python3.12")));
        assert_eq!(stdlib(&dir.join("gone").join("python")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
