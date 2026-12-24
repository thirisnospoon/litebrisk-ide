//! Classes and imports of the project's Python files, read when they are asked for: a scan of
//! routes needs only the files its views are in.

use crate::scan::{resolve_module, MAX_PY};
use crate::{line_col, ts, Index, Loc};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use tree_sitter::Node;

/// Names a file imports. `from X import a as b`: (b, X, Some(a)); `import X.Y as Z`:
/// (Z, X.Y, None); `import X.Y`: (X, X, None).
pub(crate) type Imports = Vec<(String, String, Option<String>)>;

/// How far base classes and names imported from module to module are followed.
pub(crate) const MAX_HOPS: usize = 8;

/// `name: annotation = value` in a class.
#[derive(Clone, Debug)]
pub(crate) struct Assign {
    pub name: String,
    pub annotation: Option<String>,
    pub value: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct Def {
    pub name: String,
    /// What follows each `@`.
    pub decorators: Vec<String>,
    /// 0-based line and column of its name.
    pub at: (usize, usize),
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Class {
    pub name: String,
    /// 0-based line and column of its name.
    pub at: (usize, usize),
    pub bases: Vec<String>,
    /// `table=True` of `class Item(SQLModel, table=True)`.
    pub keywords: Vec<(String, String)>,
    pub assigns: Vec<Assign>,
    pub defs: Vec<Def>,
    /// `class Meta:` inside it.
    pub meta: Vec<Assign>,
    /// What that `Meta` is made from; None without one.
    pub meta_bases: Option<Vec<String>>,
}

impl Class {
    pub fn value(&self, name: &str) -> Option<&str> {
        value_in(&self.assigns, name)
    }

    pub fn meta(&self, name: &str) -> Option<&str> {
        value_in(&self.meta, name)
    }
}

fn value_in<'a>(list: &'a [Assign], name: &str) -> Option<&'a str> {
    list.iter().rev().find(|a| a.name == name)?.value.as_deref()
}

pub(crate) struct PyFile {
    pub path: PathBuf,
    pub src: String,
    pub imports: Imports,
    pub classes: Vec<Class>,
}

impl PyFile {
    pub fn read(path: &Path) -> Option<PyFile> {
        if std::fs::metadata(path).ok()?.len() > MAX_PY {
            return None;
        }
        Some(PyFile::parse(path, std::fs::read_to_string(path).ok()?))
    }

    pub fn parse(path: &Path, src: String) -> PyFile {
        let mut f = PyFile { path: path.into(), src: String::new(), imports: Vec::new(), classes: Vec::new() };
        if let Some(tree) = ts::parse(&src) {
            f.imports = imports(tree.root_node(), &src);
            ts::walk(tree.root_node(), &mut |n| {
                if n.kind() == "class_definition" {
                    f.classes.extend(class(n, &src));
                }
            });
        }
        f.src = src;
        f
    }

    pub fn class(&self, name: &str) -> Option<&Class> {
        self.classes.iter().find(|c| c.name == name)
    }

    pub fn loc(&self, at: (usize, usize)) -> Loc {
        Loc { path: self.path.clone(), line: at.0, col: at.1 }
    }
}

pub(crate) fn imports(root: Node, s: &str) -> Imports {
    let mut out = Imports::new();
    let mut c = root.walk();
    for st in root.named_children(&mut c) {
        import_names(st, s, &mut out);
    }
    out
}

/// What an import statement brings, added to `out`.
pub(crate) fn import_names(st: Node, s: &str, out: &mut Imports) {
    let mut c = st.walk();
    match st.kind() {
        "import_from_statement" => {
            let Some(m) = st.child_by_field_name("module_name") else { return };
            let module = ts::text(m, s).to_string();
            for n in st.children_by_field_name("name", &mut c) {
                let (name, alias) = match n.kind() {
                    "aliased_import" => (n.child_by_field_name("name"), n.child_by_field_name("alias")),
                    _ => (Some(n), Some(n)),
                };
                if let (Some(name), Some(alias)) = (name, alias) {
                    out.push((ts::text(alias, s).to_string(), module.clone(), Some(ts::text(name, s).to_string())));
                }
            }
        }
        "import_statement" => {
            for n in st.children_by_field_name("name", &mut c) {
                if n.kind() == "aliased_import" {
                    if let (Some(name), Some(alias)) = (n.child_by_field_name("name"), n.child_by_field_name("alias")) {
                        out.push((ts::text(alias, s).to_string(), ts::text(name, s).to_string(), None));
                    }
                } else {
                    let full = ts::text(n, s).to_string();
                    let first = full.split('.').next().unwrap_or("").to_string();
                    out.push((first.clone(), first, None));
                    if full.contains('.') {
                        out.push((full.clone(), full, None));
                    }
                }
            }
        }
        _ => {}
    }
}

fn assign(st: Node, s: &str) -> Option<Assign> {
    let a = st.named_child(0).filter(|a| a.kind() == "assignment")?;
    let left = a.child_by_field_name("left").filter(|l| l.kind() == "identifier")?;
    let of = |k: &str| a.child_by_field_name(k).map(|n| ts::text(n, s).to_string());
    Some(Assign { name: ts::text(left, s).into(), annotation: of("type"), value: of("right") })
}

fn class(n: Node, s: &str) -> Option<Class> {
    let name = n.child_by_field_name("name")?;
    let mut out = Class { name: ts::text(name, s).into(), at: line_col(s, name.start_byte()), ..Default::default() };
    if let Some(list) = n.child_by_field_name("superclasses") {
        let mut c = list.walk();
        for b in list.named_children(&mut c) {
            if b.kind() == "keyword_argument" {
                if let (Some(k), Some(v)) = (b.child_by_field_name("name"), b.child_by_field_name("value")) {
                    out.keywords.push((ts::text(k, s).into(), ts::text(v, s).into()));
                }
            } else if b.kind() != "comment" {
                // `Generic[T]` is the class `Generic`.
                out.bases.push(ts::text(b, s).split('[').next().unwrap_or("").to_string());
            }
        }
    }
    let body = n.child_by_field_name("body")?;
    let mut c = body.walk();
    for st in body.named_children(&mut c) {
        match st.kind() {
            "expression_statement" => out.assigns.extend(assign(st, s)),
            "function_definition" => out.defs.extend(def(st, Vec::new(), s)),
            "decorated_definition" => {
                let Some(d) = st.child_by_field_name("definition").filter(|d| d.kind() == "function_definition") else { continue };
                let mut cc = st.walk();
                let decorators = st.named_children(&mut cc).filter(|d| d.kind() == "decorator").filter_map(|d| Some(ts::text(d.named_child(0)?, s).to_string())).collect();
                out.defs.extend(def(d, decorators, s));
            }
            "class_definition" if st.child_by_field_name("name").is_some_and(|n| ts::text(n, s) == "Meta") => {
                let Some(b) = st.child_by_field_name("body") else { continue };
                let mut cc = st.walk();
                let bases = st.child_by_field_name("superclasses").map(|l| l.named_children(&mut cc).map(|b| ts::text(b, s).to_string()).collect());
                out.meta_bases = Some(bases.unwrap_or_default());
                let mut cc = b.walk();
                out.meta = b.named_children(&mut cc).filter(|x| x.kind() == "expression_statement").filter_map(|x| assign(x, s)).collect();
            }
            _ => {}
        }
    }
    Some(out)
}

fn def(n: Node, decorators: Vec<String>, s: &str) -> Option<Def> {
    let name = n.child_by_field_name("name")?;
    Some(Def { name: ts::text(name, s).into(), decorators, at: line_col(s, name.start_byte()) })
}

pub(crate) fn join_module(module: &str, name: &str) -> String {
    if module.ends_with('.') {
        format!("{module}{name}")
    } else {
        format!("{module}.{name}")
    }
}

/// What an expression in `file` names: the file it lives in and its name there.
/// `items.router` with `from .routers import items` → (`routers/items.py`, `router`);
/// `views.detail` → (`views.py`, `detail`); a local name → (this file, name).
pub(crate) fn resolve_target(idx: &Index, file: &Path, imports: &Imports, expr: &str) -> Option<(PathBuf, String)> {
    let expr = expr.split('(').next().unwrap_or(expr).trim();
    let expr = expr.strip_suffix(".as_view").unwrap_or(expr);
    let segs: Vec<&str> = expr.split('.').filter(|s| !s.is_empty()).collect();
    let first = *segs.first()?;
    let Some((_, module, name)) = imports.iter().rev().find(|(b, _, _)| b == first) else {
        return Some((file.to_path_buf(), first.to_string()));
    };
    let (file, rest): (PathBuf, Vec<&str>) = match name {
        Some(name) => match resolve_module(idx, file, &join_module(module, name)) {
            Some(f) => (f, segs[1..].to_vec()),
            None => (resolve_module(idx, file, module)?, std::iter::once(name.as_str()).chain(segs[1..].iter().copied()).collect()),
        },
        None => (resolve_module(idx, file, module)?, segs[1..].to_vec()),
    };
    Some((file, rest.first()?.to_string()))
}

/// The files read so far.
pub(crate) struct Sources<'a> {
    pub idx: &'a Index,
    files: HashMap<PathBuf, Option<Rc<PyFile>>>,
}

/// A class and the file it is in.
#[derive(Clone)]
pub(crate) struct Found {
    pub file: Rc<PyFile>,
    ix: usize,
}

impl Found {
    pub fn class(&self) -> &Class {
        &self.file.classes[self.ix]
    }

    fn is(&self, other: &Found) -> bool {
        self.ix == other.ix && self.file.path == other.file.path
    }
}

impl<'a> Sources<'a> {
    pub fn new(idx: &'a Index) -> Sources<'a> {
        Sources { idx, files: HashMap::new() }
    }

    pub fn file(&mut self, path: &Path) -> Option<Rc<PyFile>> {
        self.files.entry(path.to_path_buf()).or_insert_with(|| PyFile::read(path).map(Rc::new)).clone()
    }

    /// Text that is not saved yet stands for the file at `path`.
    pub fn put(&mut self, path: &Path, src: String) {
        self.files.insert(path.to_path_buf(), Some(Rc::new(PyFile::parse(path, src))));
    }

    /// The class an expression in `file` names, through the modules that pass it on
    /// (`from .item import Item` in `models/__init__.py`).
    pub fn class(&mut self, file: &Rc<PyFile>, expr: &str) -> Option<Found> {
        let mut file = file.clone();
        let mut expr = expr.to_string();
        for _ in 0..MAX_HOPS {
            let (path, name) = resolve_target(self.idx, &file.path, &file.imports, &expr)?;
            let next = if path == file.path { file.clone() } else { self.file(&path)? };
            if let Some(ix) = next.classes.iter().position(|c| c.name == name) {
                return Some(Found { file: next, ix });
            }
            if !next.imports.iter().any(|(b, ..)| *b == name) {
                return None;
            }
            (file, expr) = (next, name);
        }
        None
    }

    /// The class itself and those it is made from, nearest first, and the names of the bases
    /// that are not in the project.
    pub fn family(&mut self, c: &Found) -> (Vec<Found>, Vec<String>) {
        let mut all = vec![c.clone()];
        let mut outside = Vec::new();
        let mut i = 0;
        while i < all.len() && all.len() < 64 {
            let c = all[i].clone();
            for b in &c.class().bases {
                match self.class(&c.file, b) {
                    Some(f) if all.iter().any(|a| a.is(&f)) => {}
                    Some(f) => all.push(f),
                    None => outside.push(b.rsplit('.').next().unwrap_or(b).to_string()),
                }
            }
            i += 1;
        }
        (all, outside)
    }
}
