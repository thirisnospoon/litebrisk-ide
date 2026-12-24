//! Building the [`Index`]: one pass over the project's files, a tree-sitter parse of the
//! Python files that can declare routes, then the routes joined across files (Django
//! `include()`, FastAPI `include_router`, Flask `register_blueprint`).

use crate::classes::{self, join_module, resolve_target, Imports, Sources};
use crate::drf::{self, Register, Router};
use crate::{line_col, ts, Framework, Index, Loc, Route};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Python files over this size are not read (generated code, data).
pub(crate) const MAX_PY: u64 = 1 << 20;

/// Decorator methods that declare a route, and the HTTP method they stand for.
fn deco_methods(m: &str) -> Option<Vec<String>> {
    Some(match m {
        "get" | "post" | "put" | "delete" | "patch" | "head" | "options" | "trace" => vec![m.to_ascii_uppercase()],
        "websocket" => vec!["WS".into()],
        // `methods=` decides; GET without it.
        "route" | "api_route" => Vec::new(),
        _ => return None,
    })
}

#[derive(Default)]
struct Obj {
    fw: Option<Framework>,
    prefix: String,
    /// A Flask blueprint's name (its endpoints are `name.func`).
    blueprint: Option<String>,
}

enum UrlTarget {
    View { handler: String, name: Option<String> },
    Include { module: String, namespace: Option<String> },
    /// `include(router.urls)`: the router as written.
    Router { expr: String, namespace: Option<String> },
    /// `include([path(...)])`, `include(api_patterns)`, `urlpatterns = [...] + api_patterns`.
    List { list: UrlList, namespace: Option<String> },
}

/// A list of addresses in a urls file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum UrlList {
    /// By its variable, as written where it is used.
    Named(String),
    /// Written inside the `include(...)` that starts at this byte.
    Inside(usize),
}

impl UrlList {
    fn main() -> UrlList {
        UrlList::Named("urlpatterns".into())
    }
}

struct UrlEntry {
    /// The list it is in.
    list: UrlList,
    route: String,
    target: UrlTarget,
    at: (usize, usize),
}

struct DecoRoute {
    obj: String,
    methods: Vec<String>,
    path: String,
    name: Option<String>,
    func: String,
    at: (usize, usize),
    def_at: (usize, usize),
}

struct Include {
    includer: String,
    expr: String,
    prefix: String,
}

#[derive(Default)]
struct FileInfo {
    path: PathBuf,
    src: String,
    imports: Imports,
    urls: Vec<UrlEntry>,
    has_urlpatterns: bool,
    app_name: Option<String>,
    root_urlconf: Option<String>,
    objs: HashMap<String, Obj>,
    deco: Vec<DecoRoute>,
    includes: Vec<Include>,
    /// Routers of Django REST Framework by their variable, with where each is made.
    routers: HashMap<String, (Router, (usize, usize))>,
    registers: Vec<Register>,
    /// `router.registry.extend(other.registry)`: both routers as written.
    extends: Vec<(String, String)>,
    template_dirs: Vec<String>,
}

/// Words that make a Python file worth parsing (any case); the last one is for the models.
const WEB_WORDS: [&str; 10] = ["defaultrouter", "simplerouter", "urlpatterns", "root_urlconf", "fastapi", "flask", "apirouter", "blueprint", "jinja2templates", "django"];

pub fn scan(root: &Path) -> Index {
    scan_files(&project::FileList::scan(root))
}

/// [`scan`] over a file list the caller already has (no second walk of the project).
pub fn scan_files(list: &project::FileList) -> Index {
    let root = list.root.as_path();
    let words = aho_corasick::AhoCorasick::builder().ascii_case_insensitive(true).build(WEB_WORDS).expect("fixed words");
    let mut idx = Index { root: root.to_path_buf(), ..Default::default() };
    let (mut tdirs, mut sdirs) = (BTreeSet::new(), BTreeSet::new());
    for rel in &list.files {
        let parts: Vec<&str> = rel.split('/').collect();
        let dirs = &parts[..parts.len().saturating_sub(1)];
        if let Some(i) = dirs.iter().position(|p| *p == "templates") {
            tdirs.insert(root.join(parts[..=i].join("/")));
        }
        if let Some(i) = dirs.iter().position(|p| *p == "static") {
            sdirs.insert(root.join(parts[..=i].join("/")));
        }
        if rel.ends_with(".py") {
            idx.py_files.push(root.join(rel));
        } else if rel.ends_with(".http") || rel.ends_with(".rest") {
            idx.http_files.push(root.join(rel));
        }
    }
    let mut infos: Vec<FileInfo> = Vec::new();
    let mut models = crate::django::Builder::default();
    for p in &idx.py_files {
        if std::fs::metadata(p).map(|m| m.len() > MAX_PY).unwrap_or(true) {
            continue;
        }
        let Ok(bytes) = std::fs::read(p) else { continue };
        // One case-insensitive pass over the bytes; only files with a word are decoded.
        let (mut routes, mut django) = (false, false);
        for m in words.find_iter(&bytes) {
            let last = m.pattern().as_usize() == WEB_WORDS.len() - 1;
            django |= last;
            routes |= !last;
            if routes && django {
                break;
            }
        }
        // A model without fields of its own may name Django nowhere.
        django |= p.file_name().is_some_and(|n| n == "models.py") || p.parent().and_then(|d| d.file_name()).is_some_and(|d| d == "models");
        if !routes && !django {
            continue;
        }
        let Ok(src) = String::from_utf8(bytes) else { continue };
        if django {
            models.add(p, &src);
        }
        if !routes {
            continue;
        }
        if let Some(info) = read_file(p, src) {
            infos.push(info);
        }
    }
    for info in &infos {
        for d in &info.template_dirs {
            for base in [root, info.path.parent().unwrap_or(root)] {
                let dir = base.join(d);
                if dir.is_dir() {
                    tdirs.insert(dir);
                }
            }
        }
    }
    idx.template_dirs = tdirs.into_iter().collect();
    idx.static_dirs = sdirs.into_iter().collect();
    let under = |dirs: &[PathBuf]| list.files.iter().map(|r| root.join(r)).filter(|p| dirs.iter().any(|d| p.starts_with(d))).collect();
    idx.template_files = under(&idx.template_dirs);
    idx.static_files = under(&idx.static_dirs);
    let mut routes = django_routes(&idx, &infos);
    routes.extend(decorator_routes(&idx, &infos));
    routes.sort_by(|a, b| (a.framework, &a.path, &a.methods).cmp(&(b.framework, &b.path, &b.methods)));
    idx.routes = routes;
    idx.django = models.finish(&idx);
    idx
}

pub(crate) fn pos(src: &str, n: tree_sitter::Node) -> (usize, usize) {
    line_col(src, n.start_byte())
}

fn read_file(path: &Path, src: String) -> Option<FileInfo> {
    let tree = ts::parse(&src)?;
    let s = src.as_str();
    let mut info = FileInfo { path: path.to_path_buf(), has_urlpatterns: s.contains("urlpatterns"), ..Default::default() };
    let root = tree.root_node();
    info.imports = classes::imports(root, s);
    let mut c = root.walk();
    for st in root.named_children(&mut c) {
        if st.kind() != "expression_statement" {
            continue;
        }
        let Some(a) = st.named_child(0) else { continue };
        if info.has_urlpatterns && matches!(a.kind(), "assignment" | "augmented_assignment") {
            if let (Some(left), Some(right)) = (a.child_by_field_name("left").filter(|l| l.kind() == "identifier"), a.child_by_field_name("right")) {
                // Another name of the same list is not a use of it.
                if a.kind() == "augmented_assignment" || right.kind() != "identifier" {
                    parts_of_list(right, &UrlList::Named(ts::text(left, s).into()), s, &mut info.urls);
                }
            }
        }
        if a.kind() != "assignment" {
            continue;
        }
        let (Some(left), Some(right)) = (a.child_by_field_name("left"), a.child_by_field_name("right")) else { continue };
        if left.kind() != "identifier" {
            continue;
        }
        let var = ts::text(left, s).to_string();
        match var.as_str() {
            "app_name" => info.app_name = ts::string_value(right, s),
            "ROOT_URLCONF" => info.root_urlconf = ts::string_value(right, s),
            _ => {}
        }
        if right.kind() != "call" {
            continue;
        }
        let (pos_args, kw) = ts::args(right);
        let kw_str = |k: &str| ts::kwarg(&kw, k, s).and_then(|v| ts::string_value(v, s));
        let obj = match ts::call_name(right, s).unwrap_or("") {
            "FastAPI" => Some(Obj { fw: Some(Framework::FastApi), ..Default::default() }),
            "APIRouter" => Some(Obj { fw: Some(Framework::FastApi), prefix: kw_str("prefix").unwrap_or_default(), blueprint: None }),
            "Flask" => {
                info.template_dirs.extend(kw_str("template_folder"));
                Some(Obj { fw: Some(Framework::Flask), ..Default::default() })
            }
            "Blueprint" => {
                info.template_dirs.extend(kw_str("template_folder"));
                let name = pos_args.first().and_then(|n| ts::string_value(*n, s)).or_else(|| kw_str("name"));
                Some(Obj { fw: Some(Framework::Flask), prefix: kw_str("url_prefix").unwrap_or_default(), blueprint: name })
            }
            "Jinja2Templates" => {
                info.template_dirs.extend(kw_str("directory").or_else(|| pos_args.first().and_then(|n| ts::string_value(*n, s))));
                None
            }
            _ => None,
        };
        if let Some(o) = obj {
            info.objs.insert(var, o);
        } else if let Some(r) = Router::of(right, s) {
            info.routers.insert(var, (r, pos(s, right)));
        }
    }
    let has_urlpatterns = info.has_urlpatterns;
    ts::walk(root, &mut |n| match n.kind() {
        "call" => {
            if has_urlpatterns {
                info.urls.extend(url_entry(n, s));
                if let Some(what) = included(n, s).map(|(what, _)| what) {
                    if is_list(what) {
                        parts_of_list(what, &UrlList::Inside(n.start_byte()), s, &mut info.urls);
                    }
                }
            }
            info.extends.extend(registry_edge(n, s));
            info.registers.extend(Register::of(n, s));
            include_edge(n, s, &mut info.includes);
        }
        "decorated_definition" => deco_routes(n, s, &mut info.deco),
        _ => {}
    });
    info.src = src;
    Some(info)
}

/// The routers and other lists a list is made of: `router.urls`, `[...] + api_patterns`,
/// `[*router.urls]`.
fn parts_of_list(value: tree_sitter::Node, list: &UrlList, s: &str, out: &mut Vec<UrlEntry>) {
    let mut stack = vec![value];
    while let Some(n) = stack.pop() {
        let target = match n.kind() {
            "attribute" => ts::text(n, s).strip_suffix(".urls").map(|expr| UrlTarget::Router { expr: expr.into(), namespace: None }),
            "identifier" => Some(UrlTarget::List { list: UrlList::Named(ts::text(n, s).into()), namespace: None }),
            "binary_operator" => {
                stack.extend(["left", "right"].iter().filter_map(|f| n.child_by_field_name(f)));
                None
            }
            "list" => {
                let mut c = n.walk();
                stack.extend(n.named_children(&mut c).filter(|e| e.kind() == "list_splat").filter_map(|e| e.named_child(0)));
                None
            }
            _ => None,
        };
        if let Some(target) = target {
            out.push(UrlEntry { list: list.clone(), route: String::new(), target, at: pos(s, n) });
        }
    }
}

fn is_list(n: tree_sitter::Node) -> bool {
    matches!(n.kind(), "list" | "binary_operator")
}

/// What an `include(...)` includes and the application's name beside it:
/// `include((router.urls, "shop"))`.
fn included<'t>(call: tree_sitter::Node<'t>, s: &str) -> Option<(tree_sitter::Node<'t>, Option<String>)> {
    if call.kind() != "call" || ts::call_name(call, s) != Some("include") {
        return None;
    }
    let first = *ts::args(call).0.first()?;
    Some(match first.kind() {
        "tuple" => (first.named_child(0)?, first.named_child(1).and_then(|n| ts::string_value(n, s))),
        _ => (first, None),
    })
}

/// The list an address is written in.
fn list_of(call: tree_sitter::Node, s: &str) -> UrlList {
    let mut up = call.parent();
    while let Some(p) = up {
        match p.kind() {
            "call" if ts::call_name(p, s) == Some("include") => return UrlList::Inside(p.start_byte()),
            "assignment" | "augmented_assignment" => {
                if let Some(l) = p.child_by_field_name("left").filter(|l| l.kind() == "identifier") {
                    return UrlList::Named(ts::text(l, s).into());
                }
            }
            // `api_patterns.append(path(...))`.
            "call" if matches!(ts::call_name(p, s), Some("append" | "extend" | "insert")) => {
                if let Some(o) = p.child_by_field_name("function").and_then(|f| f.child_by_field_name("object")).filter(|o| o.kind() == "identifier") {
                    return UrlList::Named(ts::text(o, s).into());
                }
            }
            _ => {}
        }
        up = p.parent();
    }
    UrlList::main()
}

fn registry_edge(call: tree_sitter::Node, s: &str) -> Option<(String, String)> {
    let to = ts::text(call.child_by_field_name("function")?, s).strip_suffix(".registry.extend")?;
    let other = ts::text(*ts::args(call).0.first()?, s).strip_suffix(".registry")?;
    Some((to.into(), other.into()))
}

/// `path("polls/", include("polls.urls"))`, `path("<int:pk>/", views.detail, name="detail")`.
fn url_entry(call: tree_sitter::Node, s: &str) -> Option<UrlEntry> {
    let name = ts::call_name(call, s)?;
    if !matches!(name, "path" | "re_path" | "url") {
        return None;
    }
    let (args, kw) = ts::args(call);
    let route = ts::string_value(*args.first()?, s)?;
    let route = if name == "path" { route } else { route.trim_start_matches('^').trim_end_matches('$').to_string() };
    let view = match args.get(1) {
        Some(v) => *v,
        None => ts::kwarg(&kw, "view", s)?,
    };
    let target = if view.kind() == "call" && ts::call_name(view, s) == Some("include") {
        let (iargs, ikw) = ts::args(view);
        let (what, app) = included(view, s)?;
        let namespace = ts::kwarg(&ikw, "namespace", s).or(iargs.get(1).copied()).and_then(|v| ts::string_value(v, s)).or(app);
        match (ts::string_value(what, s), ts::text(what, s)) {
            (Some(module), _) => UrlTarget::Include { module, namespace },
            _ if is_list(what) => UrlTarget::List { list: UrlList::Inside(view.start_byte()), namespace },
            (None, t) => match t.strip_suffix(".urls").filter(|_| what.kind() == "attribute") {
                Some(expr) => UrlTarget::Router { expr: expr.into(), namespace },
                None => UrlTarget::List { list: UrlList::Named(t.to_string()), namespace },
            },
        }
    } else {
        UrlTarget::View {
            handler: ts::text(view, s).split_whitespace().collect::<Vec<_>>().join(""),
            name: ts::kwarg(&kw, "name", s).and_then(|v| ts::string_value(v, s)),
        }
    };
    Some(UrlEntry { list: list_of(call, s), route, target, at: pos(s, call) })
}

/// `app.include_router(items.router, prefix="/items")`, `app.register_blueprint(bp, url_prefix="/auth")`.
fn include_edge(call: tree_sitter::Node, s: &str, out: &mut Vec<Include>) {
    let Some(name @ ("include_router" | "register_blueprint")) = ts::call_name(call, s) else { return };
    let Some(f) = call.child_by_field_name("function") else { return };
    let Some(obj) = f.child_by_field_name("object").filter(|o| o.kind() == "identifier") else { return };
    let (args, kw) = ts::args(call);
    let Some(first) = args.first() else { return };
    let key = if name == "include_router" { "prefix" } else { "url_prefix" };
    let prefix = ts::kwarg(&kw, key, s).and_then(|v| ts::string_value(v, s)).unwrap_or_default();
    out.push(Include { includer: ts::text(obj, s).to_string(), expr: ts::text(*first, s).to_string(), prefix });
}

/// `@app.get("/items/{id}")`, `@router.post(...)`, `@bp.route("/", methods=["GET", "POST"])`.
fn deco_routes(n: tree_sitter::Node, s: &str, out: &mut Vec<DecoRoute>) {
    let Some(def) = n.child_by_field_name("definition").filter(|d| d.kind() == "function_definition") else { return };
    let Some(fname) = def.child_by_field_name("name") else { return };
    let mut c = n.walk();
    for d in n.named_children(&mut c).filter(|d| d.kind() == "decorator") {
        let Some(call) = d.named_child(0).filter(|e| e.kind() == "call") else { continue };
        let Some(f) = call.child_by_field_name("function").filter(|f| f.kind() == "attribute") else { continue };
        let (Some(obj), Some(attr)) = (f.child_by_field_name("object"), f.child_by_field_name("attribute")) else { continue };
        if obj.kind() != "identifier" {
            continue;
        }
        let Some(mut methods) = deco_methods(ts::text(attr, s)) else { continue };
        let (args, kw) = ts::args(call);
        let Some(path) = args
            .first()
            .and_then(|a| ts::string_value(*a, s))
            .or_else(|| ["path", "rule"].iter().find_map(|k| ts::kwarg(&kw, k, s).and_then(|v| ts::string_value(v, s))))
        else {
            continue;
        };
        if methods.is_empty() {
            methods = ts::kwarg(&kw, "methods", s).map(|v| ts::string_list(v, s).into_iter().map(|m| m.to_ascii_uppercase()).collect()).unwrap_or_default();
            if methods.is_empty() {
                methods.push("GET".into());
            }
        }
        let name = ["name", "endpoint"].iter().find_map(|k| ts::kwarg(&kw, k, s).and_then(|v| ts::string_value(v, s)));
        out.push(DecoRoute {
            obj: ts::text(obj, s).to_string(),
            methods,
            path,
            name,
            func: ts::text(fname, s).to_string(),
            at: pos(s, d),
            def_at: pos(s, fname),
        });
    }
}

/// The file of a module: absolute (`polls.urls`, matched as a path suffix inside the
/// project, so a project under `src/` works) or relative to `from` (`.views`, `..core`).
pub fn resolve_module(idx: &Index, from: &Path, module: &str) -> Option<PathBuf> {
    let dots = module.chars().take_while(|c| *c == '.').count();
    let rel = module[dots..].replace('.', "/");
    let candidates = |base: &Path| -> Option<PathBuf> {
        let file = if rel.is_empty() { base.join("__init__.py") } else { base.join(format!("{rel}.py")) };
        let pkg = base.join(&rel).join("__init__.py");
        [file, pkg].into_iter().find(|p| p.is_file())
    };
    if dots > 0 {
        let mut base = from.parent()?;
        for _ in 1..dots {
            base = base.parent()?;
        }
        return candidates(base);
    }
    if rel.is_empty() {
        return None;
    }
    let (as_file, as_pkg) = (format!("/{rel}.py"), format!("/{rel}/__init__.py"));
    idx.py_files
        .iter()
        .filter(|p| {
            let r = p.strip_prefix(&idx.root).map(|r| format!("/{}", r.to_string_lossy().replace('\\', "/"))).unwrap_or_default();
            r.ends_with(&as_file) || r.ends_with(&as_pkg)
        })
        .min_by_key(|p| p.as_os_str().len())
        .cloned()
}

/// `def name` / `class name` in a file, top-level first.
fn find_def(path: &Path, name: &str) -> Option<Loc> {
    let src = std::fs::read_to_string(path).ok()?;
    let mut best: Option<(usize, Loc)> = None;
    for (i, line) in src.lines().enumerate() {
        let t = line.trim_start();
        let indent = line.len() - t.len();
        let t = t.strip_prefix("async ").unwrap_or(t);
        let Some(rest) = t.strip_prefix("def ").or_else(|| t.strip_prefix("class ")) else { continue };
        if rest.strip_prefix(name).is_some_and(|r| r.starts_with(['(', ':', ' '])) {
            let col = line[..line.len() - rest.len()].chars().count();
            if best.as_ref().is_none_or(|b| indent < b.0) {
                best = Some((indent, Loc { path: path.to_path_buf(), line: i, col }));
            }
        }
    }
    best.map(|b| b.1)
}

pub(crate) fn url_path(parts: &str) -> String {
    let mut p = format!("/{}", parts.trim_start_matches('/'));
    while p.contains("//") {
        p = p.replace("//", "/");
    }
    p
}

fn django_routes(idx: &Index, infos: &[FileInfo]) -> Vec<Route> {
    let by_path: HashMap<&Path, usize> = infos.iter().enumerate().map(|(i, f)| (f.path.as_path(), i)).collect();
    let url_files: Vec<usize> = (0..infos.len()).filter(|&i| infos[i].has_urlpatterns && !infos[i].urls.is_empty()).collect();
    let mut roots: Vec<usize> = infos
        .iter()
        .filter_map(|f| f.root_urlconf.as_deref())
        .filter_map(|m| resolve_module(idx, &idx.root, m))
        .filter_map(|p| by_path.get(p.as_path()).copied())
        .collect();
    let mut out = Vec::new();
    let used = infos.iter().flat_map(|f| f.urls.iter().map(move |e| (f, e))).filter_map(|(f, e)| match &e.target {
        UrlTarget::List { list: UrlList::Named(name), .. } => named_list(idx, infos, &by_path, f, name),
        _ => None,
    });
    let mut walk = Walk { seen: vec![false; infos.len()], stack: Vec::new(), used: used.collect(), sources: Sources::new(idx), methods: HashMap::new() };
    // Then every urls file nobody includes (a project without settings, a second site).
    roots.extend(url_files.iter().copied());
    for r in roots {
        if !walk.seen[r] {
            walk_urls(idx, infos, &by_path, (r, UrlList::main()), "", "", &mut walk, &mut out);
        }
    }
    out
}

/// The list `name` names in a urls file: its own, an imported one, or that of an imported
/// urls module.
fn named_list(idx: &Index, infos: &[FileInfo], by_path: &HashMap<&Path, usize>, info: &FileInfo, name: &str) -> Option<(usize, UrlList)> {
    if let Some((path, var)) = resolve_target(idx, &info.path, &info.imports, name) {
        if let Some(&i) = by_path.get(path.as_path()) {
            let list = UrlList::Named(var);
            if infos[i].urls.iter().any(|e| e.list == list) {
                return Some((i, list));
            }
        }
    }
    let module = match info.imports.iter().rev().find(|(b, ..)| b == name) {
        Some((_, module, Some(name))) => join_module(module, name),
        Some((_, module, None)) => module.clone(),
        None => return None,
    };
    let i = *by_path.get(resolve_module(idx, &info.path, &module)?.as_path())?;
    Some((i, UrlList::main()))
}

/// The urls files reached so far (not walked again as roots), and the lists on the current
/// include chain (an include cycle stops there). The same urlconf included under two
/// prefixes is walked once per prefix.
struct Walk<'a> {
    seen: Vec<bool>,
    stack: Vec<(usize, UrlList)>,
    /// The lists that others include, with their files.
    used: HashSet<(usize, UrlList)>,
    sources: Sources<'a>,
    /// The methods of the views met so far.
    methods: HashMap<(PathBuf, String), Vec<String>>,
}

#[allow(clippy::too_many_arguments)]
fn walk_urls(
    idx: &Index,
    infos: &[FileInfo],
    by_path: &HashMap<&Path, usize>,
    from: (usize, UrlList),
    prefix: &str,
    ns: &str,
    walk: &mut Walk<'_>,
    out: &mut Vec<Route>,
) {
    if walk.stack.len() > 8 || walk.stack.contains(&from) {
        return;
    }
    let (i, list) = &from;
    let info = &infos[*i];
    let main = *list == UrlList::main();
    walk.seen[*i] |= main;
    walk.stack.push(from.clone());
    for e in &info.urls {
        // How a list that nothing here includes gets into `urlpatterns` is not known: its
        // addresses are shown without what a call may add to them.
        let own = e.list == *list || main && matches!(e.list, UrlList::Named(_)) && !walk.used.contains(&(*i, e.list.clone()));
        if !own {
            continue;
        }
        let at = Loc { path: info.path.clone(), line: e.at.0, col: e.at.1 };
        match &e.target {
            UrlTarget::View { handler, name } => {
                let name = name.as_ref().map(|n| if ns.is_empty() { n.clone() } else { format!("{ns}:{n}") });
                let target = resolve_target(idx, &info.path, &info.imports, handler);
                let handler_at = target.as_ref().and_then(|(f, n)| find_def(f, n));
                let methods = target.filter(|_| handler_at.is_some()).map(|t| {
                    let Walk { methods, sources, .. } = &mut *walk;
                    match drf::mapped_methods(handler) {
                        Some(mapped) => drf::view_methods(&t.0, &t.1, Some(mapped), sources),
                        None => methods.entry(t).or_insert_with_key(|(f, n)| drf::view_methods(f, n, None, sources)).clone(),
                    }
                });
                out.push(Route {
                    framework: Framework::Django,
                    methods: methods.unwrap_or_default(),
                    path: url_path(&format!("{prefix}{}", e.route)),
                    name,
                    handler: handler.clone(),
                    at,
                    handler_at,
                });
            }
            UrlTarget::Router { expr, namespace } => {
                let ns = joined(ns, namespace.clone());
                out.extend(router_routes(infos, info, expr, &format!("{prefix}{}", e.route), &ns, &mut walk.sources));
            }
            UrlTarget::Include { module, namespace } => {
                let Some(child) = resolve_module(idx, &info.path, module).and_then(|p| by_path.get(p.as_path()).copied()) else { continue };
                let ns = joined(ns, namespace.clone().or_else(|| infos[child].app_name.clone()));
                walk_urls(idx, infos, by_path, (child, UrlList::main()), &format!("{prefix}{}", e.route), &ns, walk, out);
            }
            UrlTarget::List { list, namespace } => {
                let to = match list {
                    UrlList::Named(name) => named_list(idx, infos, by_path, info, name),
                    UrlList::Inside(_) => Some((*i, list.clone())),
                };
                let Some(to) = to else { continue };
                // A list has no name of its own, a urls module may.
                let app = infos[to.0].app_name.clone().filter(|_| to.0 != *i && to.1 == UrlList::main());
                let ns = joined(ns, namespace.clone().or(app));
                walk_urls(idx, infos, by_path, to, &format!("{prefix}{}", e.route), &ns, walk, out);
            }
        }
    }
    walk.stack.pop();
}

/// The namespace `inner` inside `ns`.
fn joined(ns: &str, inner: Option<String>) -> String {
    match (ns.is_empty(), inner) {
        (_, None) => ns.to_string(),
        (true, Some(c)) => c,
        (false, Some(c)) => format!("{ns}:{c}"),
    }
}

/// The routes of the router `expr` names in a urls file, wherever it is made and filled.
fn router_routes(infos: &[FileInfo], info: &FileInfo, expr: &str, prefix: &str, ns: &str, sources: &mut Sources) -> Vec<Route> {
    let idx = sources.idx;
    let of = |f: &FileInfo, expr: &str| resolve_target(idx, &f.path, &f.imports, expr);
    let Some((file, var)) = of(info, expr) else { return Vec::new() };
    let Some((router, at)) = infos.iter().find(|f| f.path == file).and_then(|f| f.routers.get(&var)) else { return Vec::new() };
    // The router and those whose registrations it takes over.
    let mut routers = vec![(file.clone(), var)];
    let mut i = 0;
    while i < routers.len() {
        for f in infos {
            for (to, other) in &f.extends {
                if of(f, to).as_ref() == Some(&routers[i]) {
                    routers.extend(of(f, other).filter(|o| !routers.contains(o)));
                }
            }
        }
        i += 1;
    }
    let mut registers = Vec::new();
    for f in infos {
        for r in &f.registers {
            if of(f, &r.router).is_some_and(|r| routers.contains(&r)) {
                registers.extend(sources.file(&f.path).map(|read| (read, r)));
            }
        }
    }
    let made_at = Loc { path: file, line: at.0, col: at.1 };
    drf::router_routes(*router, &registers, prefix, ns, made_at, sources)
}

fn decorator_routes(idx: &Index, infos: &[FileInfo]) -> Vec<Route> {
    let by_path: HashMap<&Path, usize> = infos.iter().enumerate().map(|(i, f)| (f.path.as_path(), i)).collect();
    // The object a decorator is called on: defined in its file, or imported from another.
    let obj_of = |i: usize, var: &str| -> Option<(usize, String)> {
        if infos[i].objs.contains_key(var) {
            return Some((i, var.to_string()));
        }
        let (f, v) = resolve_target(idx, &infos[i].path, &infos[i].imports, var)?;
        let j = *by_path.get(f.as_path())?;
        infos[j].objs.contains_key(&v).then_some((j, v))
    };
    fn prefix_of(idx: &Index, infos: &[FileInfo], by_path: &HashMap<&Path, usize>, i: usize, var: &str, depth: usize) -> String {
        let own = infos[i].objs.get(var).map(|o| o.prefix.clone()).unwrap_or_default();
        if depth > 4 {
            return own;
        }
        for (k, inc_file) in infos.iter().enumerate() {
            for inc in &inc_file.includes {
                let Some((f, v)) = resolve_target(idx, &inc_file.path, &inc_file.imports, &inc.expr) else { continue };
                if by_path.get(f.as_path()) == Some(&i) && v == var {
                    let outer = match inc_file.objs.contains_key(&inc.includer) {
                        true => prefix_of(idx, infos, by_path, k, &inc.includer, depth + 1),
                        false => String::new(),
                    };
                    return format!("{outer}{}{own}", inc.prefix);
                }
            }
        }
        own
    }
    let mut out = Vec::new();
    for (i, info) in infos.iter().enumerate() {
        let lower = info.src.to_ascii_lowercase();
        for d in &info.deco {
            let (fw, prefix, bp) = match obj_of(i, &d.obj) {
                Some((j, v)) => {
                    let o = &infos[j].objs[&v];
                    (o.fw, prefix_of(idx, infos, &by_path, j, &v, 0), o.blueprint.clone())
                }
                // An object Litebrisk IDE cannot trace: the file's imports decide.
                None if lower.contains("fastapi") => (Some(Framework::FastApi), String::new(), None),
                None if lower.contains("flask") => (Some(Framework::Flask), String::new(), None),
                None => (None, String::new(), None),
            };
            let Some(fw) = fw else { continue };
            let base = d.name.clone().unwrap_or_else(|| d.func.clone());
            let name = match (&bp, fw) {
                (Some(b), Framework::Flask) => format!("{b}.{base}"),
                _ => base,
            };
            out.push(Route {
                framework: fw,
                methods: d.methods.clone(),
                path: url_path(&format!("{prefix}{}", d.path)),
                name: Some(name),
                handler: d.func.clone(),
                at: Loc { path: info.path.clone(), line: d.at.0, col: d.at.1 },
                handler_at: Some(Loc { path: info.path.clone(), line: d.def_at.0, col: d.def_at.1 }),
            });
        }
    }
    out
}
