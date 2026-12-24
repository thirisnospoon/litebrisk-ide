//! The project's Python files as the refactorings read them: open documents with their unsaved
//! text, the rest from the disk; modules by the names they are imported with; and what a name
//! stands for, followed through imports from file to file. Nothing is run and nothing is
//! guessed: what cannot be followed is [`Thing::Unknown`].

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use syntax::{Node, ScopeKind, Tree, Variable};

/// Larger files are generated data: they are not read, and named when they have the name.
const MAX_FILE: u64 = 4 << 20;
/// Parsed files kept while one refactoring runs; the others are parsed again when needed.
const KEEP: usize = 400;
/// `from m import *` as it is written; most files have an import, few have one of these.
const STARS: &[&str] = &["import *", "import*", "import  *", "import\t*"];
/// How many imports are followed from one name to where it is defined.
const DEPTH: usize = 24;

/// The files that may have a word, by their paths in the project; `None`: any may.
pub type Narrow = Box<dyn Fn(&str) -> Option<HashSet<String>> + Send + Sync>;

pub struct Project {
    root: PathBuf,
    /// Paths relative to the root with `/`: Python files, then templates.
    files: Vec<String>,
    /// How many of them are Python files.
    code: usize,
    /// `pkg/mod` and `pkg` (its `__init__`) with their files: the code first, then its stub.
    modules: HashMap<String, Vec<usize>>,
    /// Every folder that has a Python file somewhere in it.
    folders: HashSet<String>,
    /// Folders imports start from.
    roots: Vec<String>,
    open: HashMap<usize, Arc<str>>,
    narrow: Option<Narrow>,
    cancel: Arc<AtomicBool>,
    cache: Mutex<Cache>,
    /// Files with the wanted name that could not be read as text.
    unread: Mutex<HashSet<usize>>,
    stars: OnceLock<Vec<(usize, String)>>,
    pub(crate) supers: Mutex<HashMap<crate::classes::ClassId, Arc<Vec<crate::classes::Base>>>>,
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What one search has looked at: names can lead back to themselves, and several ways to the
/// same one.
#[derive(Default)]
struct Seen {
    names: HashSet<(usize, String)>,
    /// Variables by their first use, with what they stand for.
    variables: HashMap<(usize, usize), Vec<Thing>>,
}

/// What a name or expression stands for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Thing {
    /// A module or package of the project, by its path without the extension.
    Module(String),
    /// A class of the project.
    Class(crate::classes::ClassId),
    /// Another name of a module of the project: a function, a variable.
    Name { file: usize, name: String },
    /// Something of a library, by its dotted name.
    Outside(String),
    Unknown,
}

/// How a name got its value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Binding {
    /// `from module import name`.
    From { dots: usize, module: String, name: String, alias: bool },
    /// `import a.b` (binds `a`), `import a.b as c` (binds the whole).
    Import { module: String, alias: bool },
    Class,
    Function,
    /// `name = other.name`.
    Alias(Range<usize>),
    Parameter,
    Other,
}

/// The parsed files that were used last.
#[derive(Default)]
struct Cache {
    files: HashMap<usize, (Arc<Module>, u64)>,
    uses: u64,
}

impl Cache {
    fn get(&mut self, file: usize) -> Option<Arc<Module>> {
        self.uses += 1;
        let (m, used) = self.files.get_mut(&file)?;
        *used = self.uses;
        Some(m.clone())
    }

    fn insert(&mut self, file: usize, m: Arc<Module>) {
        if self.files.len() >= KEEP {
            if let Some(oldest) = self.files.iter().min_by_key(|(_, (_, used))| *used).map(|(f, _)| *f) {
                self.files.remove(&oldest);
            }
        }
        self.uses += 1;
        self.files.insert(file, (m, self.uses));
    }
}

/// Whether a file, by its path in the project, is a template of Django or Jinja.
pub fn is_template(path: &str) -> bool {
    let ext = path.rsplit_once('.').map_or("", |e| e.1);
    matches!(ext, "html" | "htm" | "djhtml" | "jinja" | "jinja2" | "j2") || matches!(ext, "txt" | "xml") && path.split('/').any(|d| d == "templates")
}

/// One parsed file.
pub struct Module {
    pub file: usize,
    pub text: Arc<str>,
    pub tree: Tree,
    lines: OnceLock<Vec<usize>>,
    vars: Mutex<HashMap<String, Arc<Vec<Variable>>>>,
    stars: OnceLock<Vec<(usize, String)>>,
}

impl Module {
    fn new(file: usize, text: Arc<str>, lang: syntax::Lang) -> Option<Module> {
        let tree = syntax::parse_full(lang, &text, None)?;
        Some(Module { file, text, tree, lines: OnceLock::new(), vars: Mutex::default(), stars: OnceLock::new() })
    }

    pub fn src(&self, n: Node) -> &str {
        self.text.get(n.byte_range()).unwrap_or("")
    }

    /// The variables of the file called `name`.
    pub fn variables(&self, name: &str) -> Arc<Vec<Variable>> {
        if let Some(v) = lock(&self.vars).get(name) {
            return v.clone();
        }
        let v = Arc::new(syntax::variables(&self.tree, &self.text, name));
        lock(&self.vars).insert(name.to_string(), v.clone());
        v
    }

    pub fn leaf(&self, byte: usize) -> Option<Node<'_>> {
        let n = self.tree.root_node().descendant_for_byte_range(byte, byte)?;
        // `type`, `match` and `print` as names have a keyword inside.
        n.parent().filter(|p| !n.is_named() && p.kind() == "identifier").or(Some(n))
    }

    /// The identifier at `byte`, also right after it.
    pub fn ident(&self, byte: usize) -> Option<Node<'_>> {
        let hit = |b: usize| self.leaf(b).filter(|n| n.kind() == "identifier");
        hit(byte).or_else(|| byte.checked_sub(1).and_then(hit))
    }

    fn line_starts(&self) -> &[usize] {
        self.lines.get_or_init(|| std::iter::once(0).chain(memchr::memchr_iter(b'\n', self.text.as_bytes()).map(|i| i + 1)).collect())
    }

    pub fn pos(&self, byte: usize) -> lint::Pos {
        let starts = self.line_starts();
        let line = starts.partition_point(|&s| s <= byte).saturating_sub(1);
        lint::Pos { line, col: self.text.get(starts[line]..byte).map_or(0, |t| t.chars().count()) }
    }

    pub fn byte(&self, p: lint::Pos) -> Option<usize> {
        let start = *self.line_starts().get(p.line)?;
        let line = &self.text[start..];
        let end = memchr::memchr(b'\n', line.as_bytes()).unwrap_or(line.len());
        line[..end].char_indices().map(|(i, _)| i).chain([end]).nth(p.col).map(|i| start + i)
    }

    /// `from module import *`: the dots and the module.
    pub fn stars(&self) -> &[(usize, String)] {
        self.stars.get_or_init(|| {
            let mut out = Vec::new();
            let mut stack = vec![self.tree.root_node()];
            while let Some(n) = stack.pop() {
                let mut c = n.walk();
                for k in n.named_children(&mut c) {
                    if k.kind() == "import_from_statement" {
                        let mut c = k.walk();
                        if k.named_children(&mut c).any(|w| w.kind() == "wildcard_import") {
                            out.extend(k.child_by_field_name("module_name").map(|m| split_dots(self.src(m))));
                        }
                    } else if matches!(k.kind(), "if_statement" | "elif_clause" | "else_clause" | "try_statement" | "except_clause" | "finally_clause" | "with_statement" | "block") {
                        stack.push(k);
                    }
                }
            }
            out
        })
    }
}

/// `..pkg.mod` as its dots and the rest.
pub fn split_dots(module: &str) -> (usize, String) {
    let rest = module.trim_start_matches(['.', ' ']);
    (module.len() - module.trim_start_matches('.').len(), rest.split_whitespace().collect())
}

/// How the identifier `n`, which binds a name, gives it its value.
pub fn binding(n: Node, text: &str) -> Binding {
    let src = |n: Node| text.get(n.byte_range()).unwrap_or("").to_string();
    let joined = |n: Node| src(n).split_whitespace().collect::<String>();
    let Some(p) = n.parent() else { return Binding::Other };
    let statement = |import: Node, what: String, alias: bool| match import.child_by_field_name("module_name") {
        Some(m) => {
            let (dots, module) = split_dots(&joined(m));
            Binding::From { dots, module, name: what, alias }
        }
        None if import.kind() == "import_statement" => Binding::Import { module: what, alias },
        None => Binding::Other,
    };
    match p.kind() {
        "class_definition" => Binding::Class,
        "function_definition" => Binding::Function,
        "aliased_import" => match (p.parent(), p.child_by_field_name("name")) {
            (Some(i), Some(what)) => statement(i, joined(what), true),
            _ => Binding::Other,
        },
        "dotted_name" => match p.parent() {
            Some(i) if matches!(i.kind(), "import_statement" | "import_from_statement") => statement(i, joined(p), false),
            _ => Binding::Other,
        },
        "assignment" if p.child_by_field_name("left").is_some_and(|l| l.id() == n.id()) => match p.child_by_field_name("right") {
            Some(r) if matches!(r.kind(), "identifier" | "attribute") => Binding::Alias(r.byte_range()),
            _ => Binding::Other,
        },
        "parameters" | "lambda_parameters" | "typed_parameter" | "default_parameter" | "typed_default_parameter" => Binding::Parameter,
        "list_splat_pattern" | "dictionary_splat_pattern" => match p.parent().map(|g| g.kind()) {
            Some("parameters" | "lambda_parameters" | "typed_parameter") => Binding::Parameter,
            _ => Binding::Other,
        },
        _ => Binding::Other,
    }
}

/// The text of a file as an editor has it: line breaks as `\n`, no byte order mark. `None`:
/// not UTF-8.
pub(crate) fn normal(bytes: Vec<u8>) -> Option<String> {
    let t = String::from_utf8(bytes).ok()?;
    let t = t.strip_prefix('\u{feff}').map_or(t.clone(), str::to_string);
    Some(if t.contains('\r') { t.replace("\r\n", "\n") } else { t })
}

impl Project {
    /// `files`: the project's files relative to `root`, with `/`; others than Python and
    /// templates are skipped. `roots`: folders imports start from, besides the root and `src`. `open`: the
    /// texts of open documents.
    pub fn new(root: &Path, files: &[String], roots: &[String], open: Vec<(PathBuf, String)>, narrow: Option<Narrow>, cancel: Arc<AtomicBool>) -> Project {
        let templates = files.iter().filter(|f| is_template(f));
        let mut files: Vec<String> = files.iter().filter(|f| f.ends_with(".py") || f.ends_with(".pyi")).cloned().collect();
        let code = files.len();
        let mut modules: HashMap<String, Vec<usize>> = HashMap::new();
        let mut folders = HashSet::new();
        for (i, f) in files.iter().enumerate() {
            modules.entry(stem(f).to_string()).or_default().push(i);
            let mut dir = f.as_str();
            while let Some((d, _)) = dir.rsplit_once('/') {
                if !folders.insert(d.to_string()) {
                    break;
                }
                dir = d;
            }
        }
        files.extend(templates.cloned());
        for v in modules.values_mut() {
            v.sort_by_key(|&i| files[i].ends_with(".pyi"));
        }
        let mut all: Vec<String> = roots.iter().map(|r| r.trim_matches('/').to_string()).chain([String::new(), "src".into()]).collect();
        let mut seen = HashSet::new();
        all.retain(|r| seen.insert(r.clone()));
        let by_path: HashMap<&str, usize> = files.iter().enumerate().map(|(i, f)| (f.as_str(), i)).collect();
        let open = open
            .into_iter()
            .filter_map(|(p, t)| Some((*by_path.get(relative(root, &p)?.as_str())?, Arc::from(t))))
            .collect();
        Project {
            root: root.to_path_buf(),
            files,
            code,
            modules,
            folders,
            roots: all,
            open,
            narrow,
            cancel,
            cache: Mutex::default(),
            unread: Mutex::default(),
            stars: OnceLock::new(),
            supers: Mutex::default(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn path(&self, file: usize) -> PathBuf {
        self.root.join(&self.files[file])
    }

    pub fn rel(&self, file: usize) -> &str {
        &self.files[file]
    }

    /// The file at a path given by a language server or an editor.
    pub fn file(&self, path: &Path) -> Option<usize> {
        let rel = relative(&self.root, path)?;
        self.files.iter().position(|f| *f == rel).or_else(|| self.files.iter().position(|f| cfg!(windows) && f.eq_ignore_ascii_case(&rel)))
    }

    /// The number of Python files: their indices come first.
    pub fn len(&self) -> usize {
        self.code
    }

    pub fn is_empty(&self) -> bool {
        self.code == 0
    }

    pub fn is_open(&self, file: usize) -> bool {
        self.open.contains_key(&file)
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// Files that have the name and could not be read as UTF-8 text.
    pub fn unread(&self) -> Vec<PathBuf> {
        let mut v: Vec<usize> = lock(&self.unread).iter().copied().collect();
        v.sort_unstable();
        v.into_iter().map(|f| self.path(f)).collect()
    }

    /// The text of a file; `None` when it cannot be read or is not `wanted`.
    fn text(&self, file: usize, wanted: &dyn Fn(&[u8]) -> bool) -> Option<Arc<str>> {
        if let Some(t) = self.open.get(&file) {
            return wanted(t.as_bytes()).then(|| t.clone());
        }
        let path = self.path(file);
        let large = std::fs::metadata(&path).ok()?.len() > MAX_FILE;
        let bytes = std::fs::read(&path).ok()?;
        if !wanted(&bytes) {
            return None;
        }
        let text = if large { None } else { normal(bytes) };
        if text.is_none() {
            lock(&self.unread).insert(file);
        }
        text.map(Arc::from)
    }

    /// The parsed file; `None` when it cannot be read.
    pub fn module(&self, file: usize) -> Option<Arc<Module>> {
        self.module_if(file, &|_| true)
    }

    fn module_if(&self, file: usize, wanted: &dyn Fn(&[u8]) -> bool) -> Option<Arc<Module>> {
        let known = lock(&self.cache).get(file);
        if let Some(m) = known {
            return wanted(m.text.as_bytes()).then_some(m);
        }
        let lang = if file < self.code { syntax::Lang::Python } else { syntax::Lang::Html };
        let m = Arc::new(Module::new(file, self.text(file, wanted)?, lang)?);
        lock(&self.cache).insert(file, m.clone());
        Some(m)
    }

    /// Runs `f` on every file with one of the words, on several threads; the results are in the
    /// order of the files. Stops early when cancelled.
    pub fn scan<T: Send>(&self, words: &[&str], f: impl Fn(&Module) -> Vec<T> + Sync) -> Vec<T> {
        let mut files: Vec<usize> = words.iter().flat_map(|w| self.may_have(w, 0..self.code)).collect();
        files.sort_unstable();
        files.dedup();
        self.each(&files, |i| Some(f(&*self.module_if(i, &|t| has_any(t, words))?)))
    }

    /// The same for files with the text also inside of longer words.
    pub(crate) fn scan_part<T: Send>(&self, part: &str, f: impl Fn(&Module) -> Vec<T> + Sync) -> Vec<T> {
        self.scan_in(0..self.code, part, f)
    }

    /// The same for the templates.
    pub(crate) fn scan_templates<T: Send>(&self, part: &str, f: impl Fn(&Module) -> Vec<T> + Sync) -> Vec<T> {
        self.scan_in(self.code..self.files.len(), part, f)
    }

    fn scan_in<T: Send>(&self, files: Range<usize>, part: &str, f: impl Fn(&Module) -> Vec<T> + Sync) -> Vec<T> {
        let has = |t: &[u8]| memchr::memmem::find(t, part.as_bytes()).is_some();
        self.each(&self.may_have(part, files), |i| Some(f(&*self.module_if(i, &has)?)))
    }

    fn may_have(&self, text: &str, files: Range<usize>) -> Vec<usize> {
        match self.narrow.as_ref().and_then(|n| n(text)) {
            Some(some) => files.filter(|&i| self.is_open(i) || some.contains(&self.files[i])).collect(),
            None => files.collect(),
        }
    }

    pub(crate) fn each<T: Send>(&self, files: &[usize], f: impl Fn(usize) -> Option<Vec<T>> + Sync) -> Vec<T> {
        let next = AtomicUsize::new(0);
        let threads = std::thread::available_parallelism().map_or(4, usize::from).min(8).min(files.len().max(1));
        let mut parts: Vec<(usize, Vec<T>)> = std::thread::scope(|s| {
            let workers: Vec<_> = (0..threads)
                .map(|_| {
                    s.spawn(|| {
                        let mut out = Vec::new();
                        while !self.cancelled() {
                            let k = next.fetch_add(1, Ordering::Relaxed);
                            let Some(&i) = files.get(k) else { break };
                            out.extend(f(i).filter(|v| !v.is_empty()).map(|v| (k, v)));
                        }
                        out
                    })
                })
                .collect();
            workers.into_iter().flat_map(|w| w.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
        });
        parts.sort_by_key(|p| p.0);
        parts.into_iter().flat_map(|p| p.1).collect()
    }

    // --- Modules ------------------------------------------------------------------------

    /// The files of a module or package: its code and its stub.
    pub fn files_of(&self, module: &str) -> &[usize] {
        self.modules.get(module).map_or(&[], Vec::as_slice)
    }

    fn is_module(&self, stem: &str) -> bool {
        self.modules.contains_key(stem) || self.folders.contains(stem)
    }

    /// The module path of a file (`pkg/mod`, `pkg` for its `__init__`).
    pub fn module_of(&self, file: usize) -> &str {
        stem(&self.files[file])
    }

    /// The dotted name a file is imported by.
    pub fn dotted(&self, file: usize) -> String {
        self.dotted_path(self.module_of(file))
    }

    pub fn dotted_path(&self, stem: &str) -> String {
        let mut roots: Vec<&String> = self.roots.iter().filter(|r| !r.is_empty() && !self.files_are_package(r)).collect();
        roots.sort_by_key(|r| std::cmp::Reverse(r.len()));
        let under = roots.into_iter().find_map(|r| stem.strip_prefix(r.as_str())?.strip_prefix('/'));
        under.unwrap_or(stem).replace('/', ".")
    }

    fn files_are_package(&self, dir: &str) -> bool {
        self.modules.contains_key(dir)
    }

    /// The module an import of `file` names, by its path; `None`: not of this project.
    pub fn resolve(&self, file: usize, dots: usize, module: &str) -> Option<String> {
        let path = module.replace('.', "/");
        let dir = self.files[file].rsplit_once('/').map_or("", |d| d.0);
        let join = |base: &str| match (base.is_empty(), path.is_empty()) {
            (true, _) => path.clone(),
            (_, true) => base.to_string(),
            _ => format!("{base}/{path}"),
        };
        if dots > 0 {
            let mut base = dir;
            for _ in 1..dots {
                if base.is_empty() {
                    return None;
                }
                base = base.rsplit_once('/').map_or("", |d| d.0);
            }
            let full = join(base);
            return (full.is_empty() || self.is_module(&full)).then_some(full);
        }
        if path.is_empty() {
            return None;
        }
        if let Some(found) = self.roots.iter().map(|r| join(r)).find(|m| self.is_module(m)) {
            return Some(found);
        }
        if index::imports::is_stdlib(module.split('.').next().unwrap_or("")) {
            return None;
        }
        // A folder of its own in a bigger repository, or a script next to its module.
        let mut base = dir;
        while !base.is_empty() {
            let full = join(base);
            if self.is_module(&full) {
                return Some(full);
            }
            base = base.rsplit_once('/').map_or("", |d| d.0);
        }
        None
    }

    /// The module an absolute import from the project's root names.
    pub(crate) fn resolve_top(&self, module: &str) -> Option<String> {
        let path = module.replace('.', "/");
        let under = |r: &String| if r.is_empty() { path.clone() } else { format!("{r}/{path}") };
        self.roots.iter().map(under).find(|m| !path.is_empty() && self.modules.contains_key(m))
    }

    /// The files with `from m import *` and the modules of the project they name.
    pub fn star_imports(&self) -> &[(usize, String)] {
        self.stars.get_or_init(|| {
            self.scan(STARS, |m| m.stars().iter().filter_map(|(dots, module)| Some((m.file, self.resolve(m.file, *dots, module)?))).collect())
        })
    }

    // --- Names --------------------------------------------------------------------------

    /// What the module-level name `name` of a file stands for.
    pub fn global(&self, file: usize, name: &str) -> Vec<Thing> {
        let mut seen = Seen::default();
        self.global_in(file, name, 0, &mut seen)
    }

    fn global_in(&self, file: usize, name: &str, depth: usize, seen: &mut Seen) -> Vec<Thing> {
        if depth > DEPTH || !seen.names.insert((file, name.to_string())) {
            return Vec::new();
        }
        let Some(m) = self.module(file) else { return vec![Thing::Unknown] };
        let vars = m.variables(name);
        if let Some(v) = vars.iter().find(|v| v.kind == ScopeKind::Module && v.is_bound()) {
            return self.variable_in(&m, v, name, depth, seen);
        }
        let mut out = Vec::new();
        for (dots, from) in m.stars() {
            match self.resolve(file, *dots, from) {
                Some(module) if !name.starts_with('_') => {
                    let found = self.member_in(&module, name, depth + 1, seen);
                    out.extend(found.into_iter().filter(|t| *t != Thing::Unknown));
                }
                Some(_) => {}
                None => out.push(Thing::Unknown),
            }
        }
        out
    }

    /// What a variable stands for, by everything that gives it a value.
    pub fn variable(&self, m: &Module, v: &Variable) -> Vec<Thing> {
        let name = v.uses.first().and_then(|u| m.text.get(u.range.clone())).unwrap_or("").to_string();
        self.variable_in(m, v, &name, 0, &mut Seen::default())
    }

    fn variable_in(&self, m: &Module, v: &Variable, name: &str, depth: usize, seen: &mut Seen) -> Vec<Thing> {
        let Some(key) = v.uses.first().map(|u| (m.file, u.range.start)) else { return Vec::new() };
        if let Some(known) = seen.variables.get(&key) {
            return known.clone();
        }
        // Nothing while it is being worked out: `node = node.next` leads back here.
        seen.variables.insert(key, Vec::new());
        let found = self.bound_to(m, v, name, depth, seen);
        seen.variables.insert(key, found.clone());
        found
    }

    fn bound_to(&self, m: &Module, v: &Variable, name: &str, depth: usize, seen: &mut Seen) -> Vec<Thing> {
        let mut out: Vec<Thing> = Vec::new();
        let own = || if v.kind == ScopeKind::Module { Thing::Name { file: m.file, name: name.to_string() } } else { Thing::Unknown };
        for u in v.uses.iter().filter(|u| u.binds) {
            let Some(n) = m.leaf(u.range.start) else { continue };
            let found = match binding(n, &m.text) {
                Binding::Class => vec![Thing::Class(crate::classes::ClassId { file: m.file, at: u.range.start })],
                Binding::From { dots, module, name, .. } => match self.resolve(m.file, dots, &module) {
                    Some(module) => self.member_in(&module, &name, depth + 1, seen),
                    None => vec![Thing::Outside(format!("{module}.{name}"))],
                },
                Binding::Import { module, alias } => {
                    let bound = if alias { module.as_str() } else { module.split('.').next().unwrap_or("") };
                    vec![self.resolve(m.file, 0, bound).map_or_else(|| Thing::Outside(bound.to_string()), Thing::Module)]
                }
                Binding::Alias(r) if depth < DEPTH => {
                    let mut to = m.tree.root_node().descendant_for_byte_range(r.start, r.end).map(|e| self.eval_in(m, e, depth + 1, seen)).unwrap_or_default();
                    // Only a class or module under another name is the same thing.
                    to.retain(|t| matches!(t, Thing::Class(_) | Thing::Module(_)));
                    if to.is_empty() {
                        to.push(own());
                    }
                    to
                }
                _ => vec![own()],
            };
            for t in found {
                if !out.contains(&t) {
                    out.push(t);
                }
            }
        }
        out
    }

    /// `module.name`: a name of the module, else a module in the package.
    pub fn member(&self, module: &str, name: &str) -> Vec<Thing> {
        self.member_in(module, name, 0, &mut Seen::default())
    }

    fn member_in(&self, module: &str, name: &str, depth: usize, seen: &mut Seen) -> Vec<Thing> {
        let mut out = Vec::new();
        for &f in self.files_of(module) {
            for t in self.global_in(f, name, depth, seen) {
                if !out.contains(&t) {
                    out.push(t);
                }
            }
        }
        if out.is_empty() {
            let sub = if module.is_empty() { name.to_string() } else { format!("{module}/{name}") };
            out.push(if self.is_module(&sub) { Thing::Module(sub) } else { Thing::Unknown });
        }
        out
    }

    /// What an expression stands for: a name, `a.b.c`, `Generic[T]`, a quoted annotation.
    pub fn eval(&self, m: &Module, n: Node) -> Vec<Thing> {
        self.eval_in(m, n, 0, &mut Seen::default())
    }

    fn eval_in(&self, m: &Module, n: Node, depth: usize, seen: &mut Seen) -> Vec<Thing> {
        // `a.b.c`: from the first name on. A loop, since generated code may go deep.
        let mut parts: Vec<String> = Vec::new();
        let mut cur = n;
        let mut things = loop {
            match cur.kind() {
                "identifier" => {
                    let name = m.src(cur);
                    let vars = m.variables(name);
                    let v = vars.iter().find(|v| v.uses.iter().any(|u| u.range == cur.byte_range()));
                    break match v {
                        Some(v) if v.is_bound() => self.variable_in(m, v, name, depth, seen),
                        _ => {
                            let found = self.global_in(m.file, name, depth, seen);
                            if found.is_empty() {
                                vec![Thing::Outside(format!("builtins.{name}"))]
                            } else {
                                found
                            }
                        }
                    };
                }
                "attribute" => {
                    let (Some(o), Some(a)) = (cur.child_by_field_name("object"), cur.child_by_field_name("attribute")) else { return vec![Thing::Unknown] };
                    parts.push(m.src(a).to_string());
                    cur = o;
                }
                "subscript" => match cur.child_by_field_name("value") {
                    Some(v) => cur = v,
                    None => return vec![Thing::Unknown],
                },
                "type" | "parenthesized_expression" | "generic_type" => match cur.named_child(0) {
                    Some(v) => cur = v,
                    None => return vec![Thing::Unknown],
                },
                _ => return vec![Thing::Unknown],
            }
        };
        while let Some(name) = parts.pop() {
            let mut next = Vec::new();
            for t in things {
                match t {
                    // `import a` then `a.b.c`.
                    Thing::Module(p) => next.extend(self.member_in(&p, &name, depth, seen)),
                    Thing::Outside(p) => next.push(Thing::Outside(format!("{p}.{name}"))),
                    Thing::Class(c) => next.extend(self.nested_class(c, &name).map(Thing::Class).or(Some(Thing::Unknown))),
                    Thing::Name { .. } | Thing::Unknown => next.push(Thing::Unknown),
                }
            }
            next.dedup();
            things = next;
        }
        things
    }
}

fn has_any(text: &[u8], words: &[&str]) -> bool {
    words.is_empty() || words.iter().any(|w| has_word(text, w))
}

/// Whether the whole word is in the text.
pub(crate) fn has_word(text: &[u8], word: &str) -> bool {
    // A byte over 127 belongs to a letter in nearly every identifier: taken for a part of one.
    let part = |b: Option<&u8>| b.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
    memchr::memmem::find_iter(text, word.as_bytes()).any(|i| !part(i.checked_sub(1).and_then(|i| text.get(i))) && !part(text.get(i + word.len())))
}

/// `pkg/mod.py` as `pkg/mod`, `pkg/__init__.py` as `pkg`.
pub(crate) fn stem(f: &str) -> &str {
    let s = f.strip_suffix(".pyi").or_else(|| f.strip_suffix(".py")).unwrap_or(f);
    if s == "__init__" {
        return "";
    }
    s.strip_suffix("/__init__").unwrap_or(s)
}

fn relative(root: &Path, path: &Path) -> Option<String> {
    let slashes = |p: &Path| p.to_string_lossy().replace('\\', "/");
    if let Ok(r) = path.strip_prefix(root) {
        return Some(slashes(r));
    }
    // A server may write the drive's letter in the other case.
    let (r, p) = (slashes(root), slashes(path));
    let r = r.trim_end_matches('/');
    let same = cfg!(windows) && p.get(..r.len()).is_some_and(|h| h.eq_ignore_ascii_case(r));
    same.then(|| p[r.len()..].strip_prefix('/').map(str::to_string)).flatten()
}
