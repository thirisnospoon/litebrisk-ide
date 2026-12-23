//! Checking the packages a project declares against what its code imports: declared ones no
//! import was found of, and imported ones that are not declared. An import says a package is
//! used; the lack of one does not say it is not: tools, plugins, drivers and applications are
//! used by their name, so every such reason found is told with the package.

use i18n::{tr, trf};
use run::env::declared::{self, Declared};
use run::env::installed::{self, Dist};
use run::env::packages::normalize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use syntax::Lang;

/// Larger files are data or generated.
const MAX_FILE: u64 = 1 << 20;

/// A declared package that is not imported.
#[derive(Clone, Debug, PartialEq)]
pub struct Unused {
    pub file: PathBuf,
    pub declared: Declared,
    /// Why it may be needed all the same.
    pub doubt: Option<String>,
}

/// An imported package that is not declared.
#[derive(Clone, Debug, PartialEq)]
pub struct Missing {
    /// The distribution to declare.
    pub name: String,
    /// The version installed; `None`: it is not installed, and the name follows the import's.
    pub version: Option<String>,
    pub module: String,
    /// One import of it (relative path, 0-based line), and how many files have one.
    pub at: (String, usize),
    pub files: usize,
    /// The file to declare it in.
    pub target: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub unused: Vec<Unused>,
    pub missing: Vec<Missing>,
    /// The files that declare packages; empty: nothing to check against.
    pub files: Vec<PathBuf>,
    /// The environment's packages could be read: import names are known, not guessed.
    pub environment: bool,
}

/// What the project's code uses.
#[derive(Default)]
struct Usage {
    /// Dotted imports with the files (index) and first lines they are in.
    imports: BTreeMap<String, Vec<(usize, usize)>>,
    /// Imports that all have a fallback (`try: … except ImportError`) or are for type
    /// checkers: the package may be left out on purpose.
    required: HashSet<String>,
    /// Words of strings and configuration files, lower case, with a file that has them.
    words: HashMap<String, usize>,
}

/// Packages that are run or loaded, not imported.
const TOOLS: &[&str] = &[
    "autopep8", "bandit", "black", "build", "bumpversion", "codespell", "coverage", "cython", "daphne", "debugpy", "django-debug-toolbar", "djlint", "flake8", "gunicorn", "hatch",
    "hatchling", "honcho", "hypercorn", "ipykernel", "ipython", "isort", "jupyter", "jupyterlab", "mkdocs", "mypy", "nbconvert", "notebook", "nox", "pdm", "pip", "pip-tools",
    "pipenv", "poetry", "poetry-core", "pre-commit", "pyinstaller", "pylint", "pyright", "pytest", "pyupgrade", "ruff", "setuptools", "sphinx", "supervisor", "tox", "twine", "ty",
    "uv", "uvicorn", "uwsgi", "vulture", "waitress", "watchdog", "wheel", "yapf",
];

/// Packages another one loads by itself when they are there.
const LOADED: &[&str] = &[
    "aiomysql", "aiosqlite", "argon2-cffi", "asyncpg", "bcrypt", "brotli", "cchardet", "cryptography", "cx-oracle", "email-validator", "greenlet", "h5py", "hiredis", "httptools", "itsdangerous",
    "lxml", "mysqlclient", "openpyxl", "oracledb", "psycopg", "psycopg-binary", "psycopg2", "psycopg2-binary", "pyarrow", "pymysql", "pyodbc", "python-multipart", "redis", "tzdata",
    "uvloop", "watchfiles", "websockets", "xlrd", "xlsxwriter",
];

/// Names that say what a package is for.
fn plugin(name: &str) -> bool {
    ["pytest-", "flake8-", "pylint-", "mypy-", "sphinx-", "sphinxcontrib-", "mkdocs-", "types-", "tox-", "nox-", "jupyterlab-", "babel-", "pep8-"].iter().any(|p| name.starts_with(p))
        || name.ends_with("-stubs")
}

/// Builds of one package under several names import the same.
pub(crate) fn family(name: &str) -> String {
    let n = normalize(name);
    let base = ["-headless", "-binary", "-gpu", "-cpu", "-contrib-python", "-c"].iter().find_map(|s| n.strip_suffix(s)).map(str::to_string);
    base.map(|b| if b == "opencv" { "opencv-python".into() } else { b }).unwrap_or(n)
}

/// `import a.b` uses what is imported as `a`, `a.b` or `a.b.c`.
pub(crate) fn covers(module: &str, import: &str) -> bool {
    let inside = |outer: &str, inner: &str| inner == outer || inner.strip_prefix(outer).is_some_and(|r| r.starts_with('.'));
    inside(module, import) || inside(import, module)
}

/// Checks the project. `files`: its files relative to `root`; `python`: its interpreter;
/// `is_stdlib`: whether a top-level module is Python's own. `None` when cancelled. Blocks:
/// it reads every Python file.
pub fn check(root: &Path, files: &[String], python: Option<&Path>, is_stdlib: fn(&str) -> bool, cancel: &AtomicBool) -> Option<Report> {
    let declaring = declared::files(root);
    let mut entries: Vec<(PathBuf, Declared)> = Vec::new();
    for f in &declaring {
        // A file that is not UTF-8 cannot be edited here either.
        let text = std::fs::read_to_string(f).unwrap_or_default();
        entries.extend(declared::declared(f, &text).into_iter().map(|d| (f.clone(), d)));
    }
    let dists = python.and_then(installed::dists);
    let mut report = Report { files: declaring, environment: dists.is_some(), ..Default::default() };
    if report.files.is_empty() {
        return Some(report);
    }
    let usage = usage(root, files, cancel)?;
    let dists = dists.unwrap_or_default();
    let modules: HashMap<&String, Vec<String>> = dists.iter().map(|(n, d)| (n, d.modules())).collect();
    let own = own_name(root);
    for (file, d) in &entries {
        if own.as_deref() != Some(normalize(&d.name).as_str()) {
            if let Some(doubt) = unused(d, &entries, &dists, &modules, &usage, files) {
                report.unused.push(Unused { file: file.clone(), declared: d.clone(), doubt });
            }
        }
    }
    report.missing = missing(files, &entries, &dists, &modules, &usage, is_stdlib, &report.files);
    // The surest first.
    report.unused.sort_by_key(|u| (u.doubt.is_some(), normalize(&u.declared.name)));
    Some(report)
}

/// The project's own name: `mypkg[dev]` in its extras is no other package.
pub(crate) fn own_name(root: &Path) -> Option<String> {
    let text = std::fs::read_to_string(root.join("pyproject.toml")).ok()?;
    let at = text.lines().skip_while(|l| l.trim() != "[project]").skip(1).take_while(|l| !l.trim_start().starts_with('['));
    at.filter_map(|l| l.split_once('=')).find(|(k, _)| k.trim() == "name").map(|(_, v)| normalize(v.trim().trim_matches(['"', '\''])))
}

/// `Some` when nothing imports `d`, with the reason it may still be used.
fn unused(
    d: &Declared,
    entries: &[(PathBuf, Declared)],
    dists: &HashMap<String, Dist>,
    modules: &HashMap<&String, Vec<String>>,
    usage: &Usage,
    files: &[String],
) -> Option<Option<String>> {
    let name = normalize(&d.name);
    let dist = dists.get(&name);
    let mods = modules.get(&name).filter(|m| !m.is_empty()).cloned().unwrap_or_else(|| installed::modules_for_dist(&d.name));
    let imported = usage.imports.keys().any(|i| mods.iter().any(|m| covers(m, i)) || dist.is_none() && family(&installed::dist_for_module(i)) == family(&name));
    if imported {
        return None;
    }
    let groups = dist.map(Dist::entry_point_groups).unwrap_or_default();
    if name.starts_with("types-") || name.ends_with("-stubs") {
        return Some(Some(tr("types for the type checker").into()));
    }
    // Named in a setting, a string or a tool's configuration.
    let named = mods.iter().map(|m| m.to_lowercase()).chain([name.clone(), name.replace('-', "_")]).find_map(|w| usage.words.get(&w));
    if let Some(f) = named.and_then(|i| files.get(*i)) {
        return Some(Some(trf("named in {file}", &[("file", f)])));
    }
    if plugin(&name) || groups.iter().any(|g| !matches!(g.as_str(), "console_scripts" | "gui_scripts")) {
        return Some(Some(tr("a plugin: another tool loads it").into()));
    }
    if TOOLS.contains(&name.as_str()) || groups.iter().any(|g| g == "console_scripts") {
        return Some(Some(tr("a tool: run as a command, not imported").into()));
    }
    let by = entries.iter().map(|(_, e)| normalize(&e.name)).find(|n| *n != name && dists.get(n).is_some_and(|d| d.requires().contains(&name)));
    if let Some(by) = by {
        return Some(Some(trf("{package} uses it", &[("package", &by)])));
    }
    if LOADED.contains(&name.as_str()) {
        return Some(Some(tr("often loaded by another package").into()));
    }
    if dist.is_none() {
        return Some(Some(tr("not installed: the name it is imported by is a guess").into()));
    }
    Some(None)
}

fn is_test_path(p: &str) -> bool {
    let name = p.rsplit('/').next().unwrap_or(p);
    name.starts_with("test_") || name.ends_with("_test.py") || name == "conftest.py" || p.split('/').any(|d| matches!(d, "tests" | "test"))
}

fn missing(
    files: &[String],
    entries: &[(PathBuf, Declared)],
    dists: &HashMap<String, Dist>,
    modules: &HashMap<&String, Vec<String>>,
    usage: &Usage,
    is_stdlib: fn(&str) -> bool,
    declaring: &[PathBuf],
) -> Vec<Missing> {
    // Any file or folder of the project may be a module, from its root or a source folder.
    let local: HashSet<&str> = files.iter().filter(|f| f.ends_with(".py") || f.ends_with(".pyi")).flat_map(|f| f.trim_end_matches(".pyi").trim_end_matches(".py").split('/')).collect();
    let known: HashSet<String> = entries.iter().map(|(_, d)| family(&d.name)).collect();
    let mut found: BTreeMap<String, Missing> = BTreeMap::new();
    let mut in_files: HashMap<String, HashSet<usize>> = HashMap::new();
    for (import, places) in &usage.imports {
        let top = import.split('.').next().unwrap_or(import);
        if !usage.required.contains(import) || is_stdlib(top) || top.starts_with('_') || local.contains(top) {
            continue;
        }
        let mut from: Vec<&String> = modules.iter().filter(|(_, m)| m.iter().any(|m| covers(m, import))).map(|(n, _)| *n).collect();
        from.sort();
        // `import google` or one of several builds: any of them declared is enough.
        if from.iter().any(|n| known.contains(&family(n))) || known.contains(&family(&installed::dist_for_module(import))) {
            continue;
        }
        // Not installed and declared under a name that is not known to import this.
        let (name, version) = match from.first() {
            Some(n) => (dists[*n].name().unwrap_or_else(|| n.to_string()), Some(dists[*n].version.clone()).filter(|v| !v.is_empty())),
            None => (installed::dist_for_module(import), None),
        };
        let key = normalize(&name);
        in_files.entry(key.clone()).or_default().extend(places.iter().map(|(f, _)| *f));
        let (f, line) = places[0];
        found.entry(key).or_insert_with(|| Missing { name, version, module: top.to_string(), at: (files[f].clone(), line), files: 0, target: PathBuf::new() });
    }
    let (main, dev) = sole_target(declaring, entries);
    let mut out: Vec<Missing> = found
        .into_iter()
        .filter_map(|(key, mut m)| {
            let files_of = &in_files[&key];
            m.files = files_of.len();
            let tests_only = files_of.iter().all(|i| is_test_path(&files[*i]));
            m.target = dev.as_ref().filter(|_| tests_only).or(main.as_ref())?.clone();
            Some(m)
        })
        .collect();
    out.sort_by_key(|m| normalize(&m.name));
    out
}

/// The file a package of the program goes in, and the one for tests, if there is one.
pub(crate) fn sole_target(declaring: &[PathBuf], entries: &[(PathBuf, Declared)]) -> (Option<PathBuf>, Option<PathBuf>) {
    let named = |f: &PathBuf, words: &[&str]| f.file_name().is_some_and(|n| words.iter().any(|w| n.to_string_lossy().to_lowercase().contains(w)));
    let dev = declaring.iter().find(|f| named(f, &["dev", "test"]));
    // The file that has the most packages is the one the project works with.
    let count = |f: &PathBuf| entries.iter().filter(|(e, _)| e == f).count();
    let main = declaring.iter().filter(|f| Some(*f) != dev).max_by_key(|f| (count(f), !named(f, &["pyproject"]))).or(dev);
    (main.cloned(), dev.cloned())
}

/// The modules `text` cannot do without, dotted as in [`Usage`], with the place of each name.
pub(crate) fn uses(tree: &syntax::Tree, text: &str) -> Vec<(String, std::ops::Range<usize>)> {
    let mut out = Vec::new();
    let mut cursor = tree.walk();
    loop {
        let n = cursor.node();
        let import = matches!(n.kind(), "import_statement" | "import_from_statement");
        if import && !n.has_error() && !optional(n, text) {
            out.extend(imported(n, text).into_iter().map(|(m, at)| (m, at.byte_range())));
        }
        if !import && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return out;
            }
        }
    }
}

/// The modules an import statement names, each with the node of its name. `from google.cloud
/// import storage`: the name may be a package.
fn imported<'t>(n: syntax::Node<'t>, text: &str) -> Vec<(String, syntax::Node<'t>)> {
    let src = |n: syntax::Node| text.get(n.byte_range()).unwrap_or("").split_whitespace().collect::<String>();
    let mut c = n.walk();
    let names = n.children_by_field_name("name", &mut c).map(|x| if x.kind() == "aliased_import" { x.child_by_field_name("name").unwrap_or(x) } else { x });
    if n.kind() == "import_statement" {
        return names.map(|x| (src(x), x)).filter(|(m, _)| !m.is_empty()).collect();
    }
    let Some(at) = n.child_by_field_name("module_name").filter(|m| m.kind() != "relative_import") else { return Vec::new() };
    let module = src(at);
    let names: Vec<String> = names.map(src).collect();
    if names.is_empty() || !module.contains('.') && module != "google" {
        return vec![(module, at)];
    }
    names.into_iter().map(|name| (format!("{module}.{name}"), at)).collect()
}

/// Files of settings and commands where a package can be named.
fn is_config(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let lower = name.to_ascii_lowercase();
    let at_root = !path.contains('/');
    lower.starts_with("dockerfile")
        || lower.starts_with("docker-compose")
        || matches!(lower.as_str(), "procfile" | "makefile" | "justfile" | "setup.cfg" | "tox.ini" | "pytest.ini" | ".pre-commit-config.yaml" | "mkdocs.yml" | "alembic.ini")
        || lower.ends_with(".sh")
        || path.starts_with(".github/workflows/")
        || at_root && [".toml", ".ini", ".cfg", ".yml", ".yaml", ".bat", ".ps1"].iter().any(|e| lower.ends_with(e)) && lower != "environment.yml" && lower != "poetry.lock"
}

fn usage(root: &Path, files: &[String], cancel: &AtomicBool) -> Option<Usage> {
    let mut u = Usage::default();
    for (i, f) in files.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let (py, notebook, config) = (f.ends_with(".py") || f.ends_with(".pyi"), f.ends_with(".ipynb"), is_config(f));
        if !(py || notebook || config) {
            continue;
        }
        let path = root.join(f);
        if std::fs::metadata(&path).map_or(true, |m| m.len() > MAX_FILE) {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else { continue };
        let text = String::from_utf8_lossy(&bytes);
        if py {
            u.python(&text, i);
        } else if notebook {
            u.python(&notebook_code(&text), i);
        } else if f == "pyproject.toml" {
            u.words_of(&tool_tables(&text), i);
        } else {
            u.words_of(&text, i);
        }
    }
    Some(u)
}

/// `pyproject.toml` without the tables that declare packages: being declared is no use.
fn tool_tables(text: &str) -> String {
    let mut keep = false;
    let mut out = String::new();
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with('[') && t.ends_with(']') && !t.contains(['"', '\'', ',']) {
            let s = t.trim_matches(['[', ']']).trim();
            keep = s == "build-system" || s.starts_with("project.scripts") || s.starts_with("tool.") && !s.ends_with("dependencies") && !matches!(s, "tool.uv" | "tool.poetry");
        }
        if keep {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

/// The code cells of a notebook; line numbers are not the file's.
fn notebook_code(json: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let mut out = String::new();
    for cell in v["cells"].as_array().into_iter().flatten().filter(|c| c["cell_type"] == "code") {
        let lines: Vec<&str> = match &cell["source"] {
            serde_json::Value::Array(a) => a.iter().filter_map(|l| l.as_str()).collect(),
            serde_json::Value::String(s) => s.split_inclusive('\n').collect(),
            _ => Vec::new(),
        };
        // Magics are not Python.
        for l in lines.iter().filter(|l| !l.trim_start().starts_with(['%', '!'])) {
            out.push_str(l.trim_end_matches('\n'));
            out.push('\n');
        }
    }
    out
}

impl Usage {
    fn words_of(&mut self, text: &str, file: usize) {
        for w in text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))) {
            self.word(w, file);
        }
    }

    /// A word and, dotted, the packages it is inside of (`corsheaders.middleware.X`).
    fn word(&mut self, w: &str, file: usize) {
        let w = w.trim_matches(['.', '-']);
        if w.is_empty() || w.len() > 200 {
            return;
        }
        let w = w.to_lowercase();
        for (i, _) in w.match_indices('.') {
            self.words.entry(w[..i].to_string()).or_insert(file);
        }
        self.words.entry(w).or_insert(file);
    }

    fn import(&mut self, module: &str, file: usize, line: usize, required: bool) {
        let module: String = module.split_whitespace().collect();
        if module.is_empty() {
            return;
        }
        if required {
            self.required.insert(module.clone());
        }
        let places = self.imports.entry(module).or_default();
        if places.last().is_none_or(|(f, _)| *f != file) {
            places.push((file, line));
        }
    }

    fn python(&mut self, text: &str, file: usize) {
        let Some(tree) = syntax::parse_full(Lang::Python, text, None) else { return };
        let mut cursor = tree.walk();
        // Every node once, parents first.
        loop {
            let n = cursor.node();
            let src = |n: syntax::Node| text.get(n.byte_range()).unwrap_or("").to_string();
            let line = n.start_position().row;
            let descend = match n.kind() {
                "import_statement" | "import_from_statement" => {
                    let required = !optional(n, text);
                    for (module, _) in imported(n, text) {
                        self.import(&module, file, line, required);
                    }
                    false
                }
                "string" => {
                    let s = src(n);
                    let s = s.trim_start_matches(|c: char| c.is_ascii_alphabetic()).trim_matches(['"', '\'']);
                    // A dotted name, a command or a database address; prose names nothing.
                    if s.len() < 200 && !s.contains('\n') && s.split(' ').count() < 4 {
                        self.words_of(s, file);
                    }
                    false
                }
                _ => true,
            };
            if descend && cursor.goto_first_child() {
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    return;
                }
            }
        }
    }
}

/// An import with a way around it: in `try` with an `except ImportError`, or under
/// `if TYPE_CHECKING`.
fn optional(n: syntax::Node, text: &str) -> bool {
    let mut at = n;
    while let Some(p) = at.parent() {
        let src = |n: syntax::Node| text.get(n.byte_range()).unwrap_or("");
        if p.kind() == "try_statement" {
            let mut c = p.walk();
            let handled = p.children(&mut c).filter(|k| k.kind() == "except_clause").any(|k| {
                let head = src(k).lines().next().unwrap_or("");
                head.contains("ImportError") || head.contains("ModuleNotFoundError") || head.trim_end().trim_end_matches(':').trim() == "except"
            });
            if handled {
                return true;
            }
        }
        if p.kind() == "if_statement" && p.child_by_field_name("condition").is_some_and(|c| src(c).ends_with("TYPE_CHECKING")) {
            return true;
        }
        at = p;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Project(PathBuf, Vec<String>);

    impl Project {
        fn new(tag: &str, files: &[(&str, &str)]) -> Project {
            let d = std::env::temp_dir().join(format!("litebrisk-reqs-{tag}-{} ü", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            for (name, text) in files {
                let p = d.join(name);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, text).unwrap();
            }
            let names = files.iter().map(|f| f.0.to_string()).filter(|f| !f.starts_with(".venv")).collect();
            Project(d, names)
        }

        /// Installs `dist` with its files and metadata; the environment's Python.
        fn install(&self, dist: &str, version: &str, record: &str, extra: &[(&str, &str)]) -> PathBuf {
            let venv = self.0.join(".venv");
            let info = venv.join("Lib").join("site-packages").join(format!("{}-{version}.dist-info", dist.replace('-', "_")));
            std::fs::create_dir_all(&info).unwrap();
            std::fs::write(venv.join("pyvenv.cfg"), "home = x\n").unwrap();
            std::fs::write(info.join("RECORD"), record).unwrap();
            let requires = extra.iter().find(|e| e.0 == "requires").map_or("", |e| e.1);
            std::fs::write(info.join("METADATA"), format!("Name: {dist}\nVersion: {version}\n{requires}\n")).unwrap();
            if let Some((_, t)) = extra.iter().find(|e| e.0 == "entry_points.txt") {
                std::fs::write(info.join("entry_points.txt"), t).unwrap();
            }
            venv.join("Scripts").join("python.exe")
        }

        fn check(&self, python: Option<&Path>) -> Report {
            check(&self.0, &self.1, python, |m| matches!(m, "os" | "sys" | "typing" | "importlib"), &AtomicBool::new(false)).unwrap()
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn unused_of(r: &Report) -> Vec<(&str, Option<&str>)> {
        r.unused.iter().map(|u| (u.declared.name.as_str(), u.doubt.as_deref())).collect()
    }

    #[test]
    fn metadata_says_what_a_package_is_imported_as() {
        let p = Project::new(
            "meta",
            &[
                ("requirements.txt", "Pillow==10.0\nidle-lib==1.0\nodd-name==2.0\ngunicorn\npytest-cov\ndjango-cors==4.0\nstubby-stubs\nhelper==1\nrun-me==1\n"),
                ("app/main.py", "import os\nfrom PIL import Image\nimport strange.sub\nimport app.other\nimport extra_dep\nINSTALLED_APPS = ['corsheaders']\n"),
                ("app/other.py", "from . import main\n"),
            ],
        );
        p.install("Pillow", "10.0", "PIL/__init__.py,,\n", &[]);
        p.install("idle-lib", "1.0", "idle_lib/__init__.py,,\n", &[]);
        p.install("odd-name", "2.0", "strange/__init__.py,,\n", &[("requires", "Requires-Dist: helper (>=1) ; extra == 'x'\n")]);
        p.install("django-cors", "4.0", "corsheaders/__init__.py,,\n", &[]);
        p.install("helper", "1", "helper.py,,\n", &[]);
        p.install("run-me", "1", "run_me.py,,\n", &[("entry_points.txt", "[console_scripts]\nrun = run_me:main\n")]);
        let py = p.install("Extra-Dep", "3.1", "extra_dep.py,,\n", &[]);
        let r = p.check(Some(&py));
        assert!(r.environment);
        let got = unused_of(&r);
        assert_eq!(got[0], ("idle-lib", None), "{got:?}");
        let doubt = |n: &str| got.iter().find(|g| g.0 == n).unwrap_or_else(|| panic!("{n}: {got:?}")).1.unwrap();
        assert!(doubt("django-cors").contains("app/main.py"));
        assert!(doubt("gunicorn").contains("tool") && doubt("run-me").contains("tool"));
        assert!(doubt("pytest-cov").contains("plugin") && doubt("stubby-stubs").contains("types"));
        assert!(doubt("helper").contains("odd-name"));
        assert!(!got.iter().any(|g| matches!(g.0, "Pillow" | "odd-name")));
        assert_eq!(r.missing.len(), 1, "{:?}", r.missing);
        let m = &r.missing[0];
        assert_eq!((m.name.as_str(), m.version.as_deref(), &m.at, m.files), ("Extra-Dep", Some("3.1"), &("app/main.py".to_string(), 4), 1));
        assert!(m.target.ends_with("requirements.txt"));
    }

    #[test]
    fn without_an_environment_the_table_helps() {
        let p = Project::new(
            "table",
            &[
                ("requirements.txt", "opencv-python-headless\nPyYAML\nscikit-learn\nrich\n"),
                ("requirements-dev.txt", "black\n"),
                ("a.py", "import cv2, yaml\r\nfrom sklearn import svm\r\nimport requests\r\n"),
                ("tests/test_a.py", "import freezegun\nimport requests\n"),
            ],
        );
        let r = p.check(None);
        assert!(!r.environment);
        assert_eq!(unused_of(&r).len(), 2, "{:?}", r.unused);
        assert!(r.unused.iter().all(|u| u.doubt.is_some()), "nothing is certain: {:?}", r.unused);
        let got: Vec<_> = r.missing.iter().map(|m| (m.name.as_str(), m.target.file_name().unwrap().to_string_lossy().into_owned(), m.files)).collect();
        assert_eq!(got, [("freezegun", "requirements-dev.txt".into(), 1), ("requests", "requirements.txt".into(), 2)]);
    }

    #[test]
    fn imports_that_do_not_count_as_missing() {
        let p = Project::new(
            "optional",
            &[
                ("pyproject.toml", "[project]\nname = \"mine\"\ndependencies = [\"google-cloud-storage\"]\n[project.optional-dependencies]\nall = [\"mine[x]\"]\n"),
                (
                    "src/mine/a.py",
                    "try:\n    import ujson\nexcept ImportError:\n    ujson = None\nfrom typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    import pandas\nfrom google.cloud import storage\nimport mine\nimport \nfrom x import (\n",
                ),
                ("n.ipynb", "{\"cells\": [{\"cell_type\": \"code\", \"source\": [\"%pip install x\\n\", \"import seaborn as sns\"]}, {\"cell_type\": \"markdown\", \"source\": \"import no\"}]}"),
                ("bad.ipynb", "{"),
            ],
        );
        let py = p.install("google-cloud-storage", "2", "google/cloud/storage/__init__.py,,\n", &[]);
        p.install("google-cloud-other", "2", "google/cloud/other/__init__.py,,\n", &[]);
        let r = p.check(Some(&py));
        assert!(r.unused.is_empty(), "{:?}", r.unused);
        assert_eq!(r.missing.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["seaborn"]);
    }

    #[test]
    fn nothing_declared_and_cancelled() {
        let p = Project::new("none", &[("a.py", "import rich\n")]);
        assert_eq!(p.check(None), Report::default());
        let p = Project::new("cancel", &[("requirements.txt", "rich\n"), ("a.py", "")]);
        assert_eq!(check(&p.0, &p.1, None, |_| false, &AtomicBool::new(true)), None);
    }
}
