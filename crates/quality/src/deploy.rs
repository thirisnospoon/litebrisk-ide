//! What should not go to a server as it is: debug modes, secret keys in the source, CORS open
//! to everybody, no allowed hosts, migrations that are missing, and development servers in
//! Docker files. Everything here is read from the source; [`SCRIPT`] adds what Django's own
//! checks say. The values of secrets are never repeated.

use crate::project::{each_python, is_test_path};
use configs::dockerfile;
use configs::tree::{self, Format, Node as Yaml};
use i18n::{mark, tr, trf};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use syntax::Lang;
use tree_sitter::Node;

/// Run by the project's Python with [`job`] as its input; [`read_django`] reads its answer.
pub const SCRIPT: &str = include_str!("deploy_check.py");

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    Debug,
    Secrets,
    Access,
    Containers,
    Migrations,
    Django,
}

impl Group {
    pub const ALL: [Group; 6] = [Group::Debug, Group::Secrets, Group::Access, Group::Containers, Group::Migrations, Group::Django];

    pub fn title(self) -> &'static str {
        match self {
            Group::Debug => mark("Debug Mode"),
            Group::Secrets => mark("Secret Keys"),
            Group::Access => mark("Hosts and Origins"),
            Group::Containers => mark("Docker Files"),
            Group::Migrations => mark("Migrations"),
            Group::Django => mark("Django's Own Checks"),
        }
    }
}

/// A change that is safe to make at once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fix {
    pub range: Range<usize>,
    /// What `range` holds now: the file may have changed.
    pub was: String,
    pub with: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub group: Group,
    /// It must not go out like this; else it is worth a look.
    pub serious: bool,
    pub rel: String,
    /// From 0; columns in characters.
    pub line: usize,
    pub col: usize,
    pub text: String,
    pub hint: String,
    pub fix: Option<Fix>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Checked {
    pub findings: Vec<Finding>,
    /// `manage.py`, when this is a Django project.
    pub manage: Option<String>,
    /// The settings module that would be deployed, when it is not what `manage.py` uses.
    pub settings: Option<String>,
    /// The file of those settings.
    pub settings_file: Option<String>,
}

/// What an expression gives, as far as the source says.
#[derive(Clone, Debug, PartialEq)]
enum Val {
    Text(String),
    Bool(bool),
    List(Vec<Val>),
    /// From the environment; its default.
    Env(Option<Box<Val>>),
    Unknown,
}

impl Val {
    fn on(&self) -> bool {
        match self {
            Val::Bool(b) => *b,
            Val::Text(t) => matches!(t.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on" | "y" | "t"),
            _ => false,
        }
    }

    fn has_star(&self) -> bool {
        match self {
            Val::List(l) => l.iter().any(Val::has_star),
            Val::Text(t) => t == "*",
            _ => false,
        }
    }
}

struct Set {
    name: String,
    val: Val,
    at: usize,
    /// Of a class or an application, not of the module: `Settings.secret_key`.
    in_class: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Module,
    Class,
    Function,
}

/// What one Python file has to say.
#[derive(Default)]
struct PyFile {
    rel: String,
    sets: Vec<Set>,
    /// Modules of `from x import *`, each with the number of assignments before it.
    stars: Vec<(usize, String)>,
    /// Calls that matter, found while walking.
    findings: Vec<Finding>,
    /// `DJANGO_SETTINGS_MODULE` that it sets.
    module: Option<String>,
    has_models: bool,
}

/// Words that make a Python file worth parsing (in small letters).
const WORDS: &[&str] = &["debug", "secret", "signing_key", "cors", "allowed_hosts", "django_settings_module", "models.model", "import *"];

const SECRET_NAMES: &[&str] = &[
    "secret_key", "jwt_secret", "jwt_secret_key", "jwt_key", "session_secret", "session_secret_key", "auth_secret", "auth_secret_key", "app_secret", "app_secret_key", "csrf_secret", "csrf_secret_key", "signing_key",
    "token_secret", "cookie_secret", "secret",
];

fn text<'a>(n: Node, s: &'a str) -> &'a str {
    s.get(n.byte_range()).unwrap_or("")
}

fn children<'t>(n: Node<'t>) -> Vec<Node<'t>> {
    let mut c = n.walk();
    n.named_children(&mut c).filter(|k| k.kind() != "comment").collect()
}

fn call_name<'a>(n: Node, s: &'a str) -> &'a str {
    let Some(f) = (n.kind() == "call").then(|| n.child_by_field_name("function")).flatten() else { return "" };
    text(f, s)
}

fn last(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

fn args(call: Node) -> (Vec<Node>, Vec<(Node, Node)>) {
    let (mut pos, mut kw) = (Vec::new(), Vec::new());
    for a in call.child_by_field_name("arguments").map(children).unwrap_or_default() {
        match (a.kind(), a.child_by_field_name("name"), a.child_by_field_name("value")) {
            ("keyword_argument", Some(k), Some(v)) => kw.push((k, v)),
            _ => pos.push(a),
        }
    }
    (pos, kw)
}

fn kwarg<'t>(kw: &[(Node<'t>, Node<'t>)], name: &str, s: &str) -> Option<Node<'t>> {
    kw.iter().find(|(k, _)| text(*k, s) == name).map(|(_, v)| *v)
}

/// `os.environ.get(...)`, `os.getenv(...)`, `env.bool(...)` of django-environ, `config(...)` of
/// python-decouple.
fn reads_environment(name: &str) -> bool {
    let of_env = name.split_once('.').is_some_and(|(o, m)| matches!(o, "env" | "environ") && matches!(m, "bool" | "str" | "list" | "get" | "int"));
    of_env || matches!(name, "env" | "config" | "getenv") || name.ends_with("environ.get") || name.ends_with(".getenv")
}

fn value(n: Node, s: &str) -> Val {
    match n.kind() {
        "true" => Val::Bool(true),
        "false" => Val::Bool(false),
        "integer" => Val::Text(text(n, s).into()),
        "string" => {
            let parts = children(n);
            if parts.iter().any(|p| p.kind() == "interpolation") {
                return Val::Unknown;
            }
            Val::Text(parts.iter().filter(|p| p.kind() != "string_start" && p.kind() != "string_end").map(|p| text(*p, s)).collect())
        }
        "list" | "tuple" | "set" => Val::List(children(n).into_iter().map(|c| value(c, s)).collect()),
        "parenthesized_expression" => children(n).first().map_or(Val::Unknown, |c| value(*c, s)),
        "subscript" if text(n, s).contains("environ[") => Val::Env(None),
        "comparison_operator" => {
            // `os.environ.get("DEBUG", "1") == "1"`
            let sides = children(n);
            match sides.iter().map(|c| value(*c, s)).collect::<Vec<_>>().as_slice() {
                [Val::Env(Some(d)), other] if text(n, s).contains("==") => Val::Env(Some(Box::new(Val::Bool(**d == *other)))),
                [Val::Env(None), _] => Val::Env(None),
                _ => Val::Unknown,
            }
        }
        "call" => {
            let (pos, kw) = args(n);
            if reads_environment(call_name(n, s)) {
                let d = kwarg(&kw, "default", s).or(pos.get(1).copied());
                return Val::Env(d.map(|d| Box::new(value(d, s))));
            }
            // `Field("changeme")` of a settings class.
            if last(call_name(n, s)) == "Field" {
                return kwarg(&kw, "default", s).or(pos.first().copied()).map_or(Val::Unknown, |d| if text(d, s) == "..." { Val::Unknown } else { value(d, s) });
            }
            // `bool(int(os.getenv("DEBUG", 1)))`, `os.getenv("DEBUG", "1").lower() == "1"`.
            let object = n.child_by_field_name("function").and_then(|f| f.child_by_field_name("object"));
            match object.or(pos.first().copied()).map(|c| value(c, s)) {
                Some(v @ Val::Env(_)) => v,
                _ => Val::Unknown,
            }
        }
        _ => Val::Unknown,
    }
}

/// 0-based line and character column of a byte.
fn place(s: &str, at: usize) -> (usize, usize) {
    let before = &s[..at.min(s.len())];
    (before.matches('\n').count(), before[before.rfind('\n').map_or(0, |i| i + 1)..].chars().count())
}

struct Say<'a> {
    rel: &'a str,
    text: &'a str,
    out: &'a mut Vec<Finding>,
}

impl Say<'_> {
    fn add(&mut self, group: Group, serious: bool, at: usize, text: String, hint: &str) {
        let (line, col) = place(self.text, at);
        self.out.push(Finding { group, serious, rel: self.rel.into(), line, col, text, hint: hint.into(), fix: None });
    }
}

fn read(rel: &str, s: &str) -> Option<PyFile> {
    let low = s.to_ascii_lowercase();
    if !WORDS.iter().any(|w| low.contains(w)) {
        return None;
    }
    let tree = syntax::parse_full(Lang::Python, s, None)?;
    let mut f = PyFile { rel: rel.into(), ..Default::default() };
    let mut findings = Vec::new();
    let mut say = Say { rel, text: s, out: &mut findings };
    let mut stack = vec![(tree.root_node(), Scope::Module)];
    while let Some((n, scope)) = stack.pop() {
        match n.kind() {
            "assignment" => {
                if let (Some(l), Some(r)) = (n.child_by_field_name("left"), n.child_by_field_name("right")) {
                    let name = text(l, s);
                    // `app.secret_key = …`, `app.config["SECRET_KEY"] = …`
                    let of_app = match l.kind() {
                        "attribute" if matches!(last(name), "secret_key" | "debug") => Some(last(name)),
                        "subscript" if name.split('[').next().is_some_and(|o| o.ends_with("config")) => name.split(['"', '\'']).nth(1),
                        _ => None,
                    };
                    // What a function gives a name of its own is not a setting.
                    let own = (l.kind() == "identifier" && scope != Scope::Function).then_some(name);
                    if let Some(name) = of_app.or(own) {
                        f.sets.push(Set { name: name.into(), val: value(r, s), at: n.start_byte(), in_class: of_app.is_some() || scope == Scope::Class });
                    }
                }
            }
            "import_from_statement" if children(n).iter().any(|c| c.kind() == "wildcard_import") => {
                f.stars.extend(n.child_by_field_name("module_name").map(|m| (f.sets.len(), text(m, s).to_string())));
            }
            "class_definition" => {
                let bases = n.child_by_field_name("superclasses").map(|b| text(b, s)).unwrap_or("");
                f.has_models |= bases.contains("models.Model");
            }
            "call" => call(n, s, &mut say, &mut f.module),
            _ => {}
        }
        let inner = match n.kind() {
            "class_definition" => Scope::Class,
            "function_definition" => Scope::Function,
            _ => scope,
        };
        stack.extend(children(n).into_iter().rev().map(|c| (c, inner)));
    }
    f.findings = findings;
    Some(f)
}

fn call(n: Node, s: &str, say: &mut Say, module: &mut Option<String>) {
    let name = call_name(n, s);
    let (pos, kw) = args(n);
    let is_on = |k: &str| kwarg(&kw, k, s).is_some_and(|v| value(v, s) == Val::Bool(true));
    match last(name) {
        "setdefault" if name.ends_with("environ.setdefault") => {
            let v: Vec<Val> = pos.iter().map(|p| value(*p, s)).collect();
            if let [Val::Text(k), Val::Text(m)] = v.as_slice() {
                if k == "DJANGO_SETTINGS_MODULE" {
                    *module = Some(m.clone());
                }
            }
        }
        "FastAPI" | "Starlette" if is_on("debug") => {
            say.add(Group::Debug, true, n.start_byte(), trf("{name} is made with debug=True: errors show the source to who asks", &[("name", last(name))]), "");
        }
        "run" if is_on("debug") && name != "asyncio.run" => {
            let hint = tr("Fine for a start by hand; a server should run it with gunicorn or uvicorn instead.");
            say.add(Group::Debug, false, n.start_byte(), tr("The application starts with debug=True, which lets who reaches it run code").into(), hint);
        }
        "run" if is_on("reload") && name.starts_with("uvicorn") => {
            say.add(Group::Debug, false, n.start_byte(), tr("The application starts with reload=True, which is for development").into(), "");
        }
        "add_middleware" if pos.first().is_some_and(|p| last(text(*p, s)) == "CORSMiddleware") => cors(n, "allow_origins", is_on("allow_credentials"), &kw, s, say),
        "CORSMiddleware" => cors(n, "allow_origins", is_on("allow_credentials"), &kw, s, say),
        "CORS" if !pos.is_empty() => {
            let origins = kwarg(&kw, "origins", s);
            // Its rules by path are the user's own.
            let open = match origins {
                Some(o) => value(o, s).has_star(),
                None => kwarg(&kw, "resources", s).is_none_or(|r| text(r, s).contains("\"*\"") || text(r, s).contains("'*'")),
            };
            if open {
                open_to_all(n, is_on("supports_credentials"), say);
            }
        }
        _ => {}
    }
}

fn cors(n: Node, key: &str, credentials: bool, kw: &[(Node, Node)], s: &str, say: &mut Say) {
    let regex = kwarg(kw, "allow_origin_regex", s).is_some_and(|v| matches!(value(v, s), Val::Text(t) if matches!(t.as_str(), ".*" | "^.*$" | "https?://.*")));
    if regex || kwarg(kw, key, s).is_some_and(|v| value(v, s).has_star()) {
        open_to_all(n, credentials, say);
    }
}

fn open_to_all(n: Node, credentials: bool, say: &mut Say) {
    if credentials {
        say.add(Group::Access, true, n.start_byte(), tr("CORS lets every site in, with the user's cookies").into(), tr("Name the sites that may ask."));
    } else {
        say.add(Group::Access, false, n.start_byte(), tr("CORS lets every site in").into(), tr("Fine for a public API without a login; else name the sites that may ask."));
    }
}

/// A key somebody put there to be replaced.
fn placeholder(v: &str) -> bool {
    let v = v.to_ascii_lowercase();
    let words = ["changeme", "change-me", "change_me", "change this", "changethis", "insecure", "your-secret", "your_secret", "yoursecret", "supersecret", "super-secret", "super secret", "example", "replace", "todo", "placeholder", "default"];
    v.len() < 8 || words.iter().any(|w| v.contains(w))
}

fn secret(set: &Set, rel: &str, s: &str, out: &mut Vec<Finding>) {
    let mut say = Say { rel, text: s, out };
    let name = [("name", set.name.as_str())];
    let from_environment = tr("Read it from the environment, without a default.");
    match &set.val {
        Val::Text(v) if v.is_empty() => say.add(Group::Secrets, true, set.at, trf("{name} is empty", &name), from_environment),
        Val::Text(v) if v.starts_with("django-insecure-") => {
            say.add(Group::Secrets, true, set.at, trf("{name} is the one startproject made, marked as insecure", &name), from_environment);
        }
        Val::Text(v) if placeholder(v) => say.add(Group::Secrets, true, set.at, trf("{name} is a stand-in that anybody can guess", &name), from_environment),
        Val::Text(_) => say.add(Group::Secrets, false, set.at, trf("{name} is written in the source: who can read the code has it", &name), from_environment),
        Val::Env(Some(d)) if matches!(&**d, Val::Text(t) if !t.is_empty()) => {
            say.add(Group::Secrets, false, set.at, trf("{name} has a default in the source: without the variable the application starts with a known key", &name), tr("Without a default it does not start, and the mistake is seen."));
        }
        _ => {}
    }
}

/// A settings or Docker file for the developer's own computer, by its name.
fn is_for_development(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel).to_ascii_lowercase();
    name.split(['.', '-', '_']).any(|w| matches!(w, "dev" | "devel" | "development" | "local" | "test" | "tests" | "testing" | "ci" | "override" | "debug" | "example"))
}

fn is_for_production(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel).to_ascii_lowercase();
    name.split(['.', '-', '_']).any(|w| matches!(w, "prod" | "production" | "live" | "deploy" | "deployment"))
}

/// The file of a dotted module, seen from `from` when it is relative.
fn module_file<'a>(files: &'a BTreeMap<String, PyFile>, from: &str, module: &str) -> Option<&'a str> {
    let dots = module.chars().take_while(|c| *c == '.').count();
    let path = module[dots..].replace('.', "/");
    if dots > 0 {
        let mut base: Vec<&str> = from.split('/').collect();
        base.truncate(base.len().checked_sub(dots)?);
        let mut full = base.join("/");
        if !path.is_empty() {
            full = if full.is_empty() { path } else { format!("{full}/{path}") };
        }
        return [format!("{full}.py"), format!("{full}/__init__.py")].iter().find_map(|p| files.get_key_value(p)).map(|(k, _)| k.as_str());
    }
    let ends = [format!("{path}.py"), format!("{path}/__init__.py")];
    files.keys().filter(|k| ends.iter().any(|e| *k == e || k.strip_suffix(e.as_str()).is_some_and(|r| r.ends_with('/')))).min_by_key(|k| k.len()).map(String::as_str)
}

/// `settings.production` for a file, seen from the folder of `manage.py`.
fn module_name(rel: &str, manage: &str) -> Option<String> {
    let base = manage.rsplit_once('/').map_or(String::new(), |(d, _)| format!("{d}/"));
    let m = rel.strip_prefix(&base)?.strip_suffix(".py")?;
    Some(m.strip_suffix("/__init__").unwrap_or(m).replace('/', "."))
}

/// The assignments that hold after a settings file is run: its own and those of the files it
/// takes with `import *`, by name.
fn effective<'a>(files: &'a BTreeMap<String, PyFile>, rel: &'a str, depth: usize, out: &mut HashMap<&'a str, (&'a str, &'a Set)>) {
    let Some(f) = files.get(rel).filter(|_| depth < 8) else { return };
    let mut stars = f.stars.iter().peekable();
    for i in 0..=f.sets.len() {
        while let Some((_, m)) = stars.next_if(|(at, _)| *at == i) {
            if let Some(from) = module_file(files, rel, m) {
                effective(files, from, depth + 1, out);
            }
        }
        if let Some(s) = f.sets.get(i).filter(|s| !s.in_class) {
            out.insert(&s.name, (rel, s));
        }
    }
}

/// Checks the project's files. `texts` has the unsaved ones; None when it was cancelled.
pub fn check(root: &Path, files: &[String], texts: &HashMap<String, String>, cancel: &AtomicBool) -> Option<Checked> {
    let own: Vec<String> = files.iter().filter(|f| !is_test_path(f)).cloned().collect();
    let read_text = |rel: &str| {
        let on_disk = || Some(String::from_utf8_lossy(&std::fs::read(root.join(rel)).ok()?).into_owned());
        texts.get(rel).cloned().or_else(on_disk).unwrap_or_default()
    };
    let py: BTreeMap<String, PyFile> = each_python(root, &own, texts, cancel, read)?.into_iter().map(|f| (f.rel.clone(), f)).collect();
    let mut out = Checked::default();

    let manage = py.iter().filter(|(r, f)| r.rsplit('/').next() == Some("manage.py") && f.module.is_some()).min_by_key(|(r, _)| r.matches('/').count());
    let mut settings_files: Vec<&str> = Vec::new();
    if let Some((manage, m)) = manage {
        out.manage = Some(manage.clone());
        let by_manage = m.module.as_deref().and_then(|m| module_file(&py, manage, m));
        let server = py.iter().filter(|(r, _)| matches!(r.rsplit('/').next(), Some("wsgi.py" | "asgi.py"))).find_map(|(r, f)| module_file(&py, r, f.module.as_deref()?));
        // Every file next to the settings that are used belongs to them.
        let folder = by_manage.map(|s| crate::project::folder(s).to_string());
        let is_settings = |r: &str| {
            let name = r.rsplit('/').next().unwrap_or(r);
            name.starts_with("settings") || r.split('/').rev().nth(1) == Some("settings") || is_for_production(r)
        };
        settings_files = py.keys().map(String::as_str).filter(|r| folder.as_deref() == Some(crate::project::folder(r)) && is_settings(r) || Some(*r) == by_manage || Some(*r) == server).collect();
        let production = settings_files.iter().copied().find(|r| is_for_production(r));
        if let Some(used) = production.or(server).or(by_manage) {
            django(&py, used, &read_text, &mut out.findings);
            out.settings_file = Some(used.to_string());
            if Some(used) != by_manage {
                out.settings = module_name(used, manage);
            }
        }
    }
    for (rel, f) in &py {
        // What the deployed settings say is checked above, the others are not deployed.
        if settings_files.contains(&rel.as_str()) || is_for_development(rel) {
            continue;
        }
        out.findings.extend(f.findings.iter().cloned());
        let keys: Vec<&Set> = f.sets.iter().filter(|s| SECRET_NAMES.contains(&s.name.to_ascii_lowercase().as_str())).collect();
        let debug = f.sets.iter().filter(|s| s.in_class && s.name.eq_ignore_ascii_case("debug") && s.val == Val::Bool(true));
        if keys.is_empty() && debug.clone().next().is_none() {
            continue;
        }
        let s = read_text(rel);
        for k in keys {
            secret(k, rel, &s, &mut out.findings);
        }
        for d in debug {
            Say { rel, text: &s, out: &mut out.findings }.add(Group::Debug, false, d.at, trf("{name} is on unless something turns it off", &[("name", &d.name)]), "");
        }
    }
    migrations(root, &py, files, out.manage.is_some(), &mut out.findings);
    for rel in own.iter().filter(|r| !is_for_development(r)) {
        let name = rel.rsplit('/').next().unwrap_or(rel).to_ascii_lowercase();
        if name == "dockerfile" || name == "containerfile" || name.starts_with("dockerfile.") || name.ends_with(".dockerfile") {
            // As an editor has it, which a fix is made in.
            docker(rel, &read_text(rel).replace("\r\n", "\n"), &mut out.findings);
        } else if (name.starts_with("docker-compose") || name.starts_with("compose")) && (name.ends_with(".yml") || name.ends_with(".yaml")) {
            compose(rel, &read_text(rel).replace("\r\n", "\n"), &mut out.findings);
        }
    }
    out.findings.sort_by(|a, b| (a.group, !a.serious, &a.rel, a.line, a.col).cmp(&(b.group, !b.serious, &b.rel, b.line, b.col)));
    out.findings.dedup();
    Some(out)
}

fn django(py: &BTreeMap<String, PyFile>, used: &str, read_text: &dyn Fn(&str) -> String, out: &mut Vec<Finding>) {
    let mut set = HashMap::new();
    effective(py, used, 0, &mut set);
    let mut add = |rel: &str, group, serious, at, text: String, hint: &str| Say { rel, text: &read_text(rel), out }.add(group, serious, at, text, hint);
    let debug = set.get("DEBUG").copied();
    match debug {
        Some((rel, s)) if s.val == Val::Bool(true) => {
            add(rel, Group::Debug, true, s.at, tr("DEBUG is on: errors show the source and the settings to who asks").into(), tr("Read it from the environment, off by default."));
        }
        Some((rel, s)) if matches!(&s.val, Val::Env(Some(d)) if d.on()) => {
            add(rel, Group::Debug, true, s.at, tr("DEBUG is on unless the environment turns it off").into(), tr("Make it off by default: a variable that was forgotten then does no harm."));
        }
        _ => {}
    }
    match set.get("ALLOWED_HOSTS").copied() {
        Some((rel, s)) if s.val.has_star() || matches!(&s.val, Val::Env(Some(d)) if d.has_star()) => {
            add(rel, Group::Access, false, s.at, tr("ALLOWED_HOSTS lets every name in").into(), tr("Name the hosts of the site."));
        }
        Some((rel, s)) if s.val == Val::List(Vec::new()) => {
            add(rel, Group::Access, true, s.at, tr("ALLOWED_HOSTS is empty: with DEBUG off every request is refused").into(), tr("Name the hosts of the site."));
        }
        None => add(used, Group::Access, true, 0, tr("ALLOWED_HOSTS is not set: with DEBUG off every request is refused").into(), tr("Name the hosts of the site.")),
        _ => {}
    }
    let credentials = set.get("CORS_ALLOW_CREDENTIALS").is_some_and(|(_, s)| s.val == Val::Bool(true));
    for name in ["CORS_ALLOW_ALL_ORIGINS", "CORS_ORIGIN_ALLOW_ALL"] {
        if let Some((rel, s)) = set.get(name).filter(|(_, s)| s.val == Val::Bool(true)) {
            let text = if credentials { tr("CORS lets every site in, with the user's cookies") } else { tr("CORS lets every site in") };
            add(rel, Group::Access, credentials, s.at, text.into(), tr("Name the sites that may ask."));
        }
    }
    match set.get("SECRET_KEY") {
        Some((rel, s)) => secret(s, rel, &read_text(rel), out),
        None => add(used, Group::Secrets, true, 0, tr("SECRET_KEY is not set").into(), ""),
    }
}

/// Applications with models and no migrations at all. What a newer model lacks only Django
/// itself can say.
fn migrations(root: &Path, py: &BTreeMap<String, PyFile>, files: &[String], django: bool, out: &mut Vec<Finding>) {
    if !django {
        return;
    }
    for (rel, _) in py.iter().filter(|(_, f)| f.has_models) {
        let dir = crate::project::folder(rel);
        // `shop/models.py` and `shop/models/item.py`.
        let app = if dir.rsplit('/').next() == Some("models") { crate::project::folder(dir) } else { dir };
        let at = if app.is_empty() { "migrations/".to_string() } else { format!("{app}/migrations/") };
        let has = files.iter().any(|f| f.starts_with(&at) && f.ends_with(".py") && !f.ends_with("/__init__.py")) || root.join(&at).read_dir().is_ok_and(|mut d| d.any(|e| e.is_ok_and(|e| e.file_name().to_string_lossy().starts_with('0'))));
        if !has && !out.iter().any(|f| f.group == Group::Migrations && f.rel == *rel) {
            let text = trf("{app} has models and no migrations: its tables will not be made", &[("app", app.rsplit('/').next().filter(|a| !a.is_empty()).unwrap_or(rel))]);
            out.push(Finding { group: Group::Migrations, serious: true, rel: rel.clone(), line: 0, col: 0, text, hint: tr("Run makemigrations.").into(), fix: None });
        }
    }
}

/// What a start command says about development, with where that is said.
fn development(command: &str) -> Option<(usize, String, bool)> {
    let words: Vec<(usize, &str)> = {
        let mut out = Vec::new();
        let mut at = 0;
        for w in command.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | '[' | ']')) {
            if !w.is_empty() {
                out.push((at, w));
            }
            at += w.len() + command[at + w.len()..].chars().next().map_or(0, char::len_utf8);
        }
        out
    };
    words.iter().enumerate().find_map(|(i, (at, w))| {
        let before = i.checked_sub(1).map(|b| words[b].1.rsplit('/').next().unwrap_or(""));
        match *w {
            "runserver" | "runserver_plus" => Some((*at, tr("runserver is Django's development server").to_string(), false)),
            "--reload" => Some((*at, tr("--reload watches the files, for development").to_string(), true)),
            "run" if before == Some("flask") => Some((*at, tr("flask run is a development server").to_string(), false)),
            "dev" if before == Some("fastapi") => Some((*at, tr("fastapi dev is a development server").to_string(), false)),
            "debugpy" => Some((*at, tr("It starts with a debugger that others can attach to").to_string(), false)),
            _ => None,
        }
    })
}

/// Takes one word out of a command, in a list (`["a", "--reload"]`) or in a line.
fn without_word(text: &str, word: Range<usize>) -> Fix {
    let quoted = text[..word.start].ends_with(['"', '\'']) && text[word.end..].starts_with(['"', '\'']);
    let mut r = if quoted { word.start - 1..word.end + 1 } else { word };
    let before = text[..r.start].trim_end();
    let after = &text[r.end..];
    if quoted && before.ends_with(',') {
        r.start = before.len() - 1;
    } else if quoted && after.trim_start().starts_with(',') {
        r.end += after.len() - after.trim_start().len() + 1;
        r.end += text[r.end..].len() - text[r.end..].trim_start_matches(' ').len();
    } else {
        r.start -= text[..r.start].len() - text[..r.start].trim_end_matches([' ', '\t']).len();
    }
    Fix { was: text[r.clone()].to_string(), range: r, with: String::new() }
}

/// A variable that turns a debug mode on.
fn debug_variable(name: &str, value: &str) -> bool {
    let name = name.to_ascii_uppercase();
    let on = Val::Text(value.trim_matches(['"', '\'']).into()).on();
    on && (name == "DEBUG" || name.ends_with("_DEBUG")) || name == "FLASK_ENV" && value.trim_matches(['"', '\'']) == "development"
}

fn start_command(rel: &str, text: &str, range: Range<usize>, out: &mut Vec<Finding>) {
    let command = &text[range.clone()];
    let Some((at, what, reload)) = development(command) else { return };
    let at = range.start + at;
    Say { rel, text, out }.add(Group::Containers, true, at, what, tr("Start it with gunicorn or uvicorn without --reload."));
    // `--reload-dir` would be left without its meaning.
    if let Some(f) = out.last_mut().filter(|_| reload && !command.contains("--reload-")) {
        f.fix = Some(without_word(text, at..at + "--reload".len()));
    }
}

fn docker(rel: &str, text: &str, out: &mut Vec<Finding>) {
    let all = dockerfile::parse(text);
    // What is built is the last stage.
    let last = all.iter().rposition(|i| i.name == "FROM").unwrap_or(0);
    for i in &all[last.min(all.len())..] {
        match i.name.as_str() {
            "CMD" | "ENTRYPOINT" => start_command(rel, text, i.range.clone(), out),
            "ENV" => {
                let words: Vec<(usize, &str)> = i.words.iter().map(|w| (w.start, &text[w.clone()])).collect();
                let pairs: Vec<(usize, &str, &str)> = match words.as_slice() {
                    // `ENV DEBUG 1`
                    [(at, k), (_, v)] if !k.contains('=') => vec![(*at, *k, *v)],
                    _ => words.iter().filter_map(|(at, w)| w.split_once('=').map(|(k, v)| (*at, k, v))).collect(),
                };
                for (at, k, _) in pairs.into_iter().filter(|(_, k, v)| debug_variable(k, v)) {
                    Say { rel, text, out }.add(Group::Containers, true, at, trf("{name} turns debug mode on in the image", &[("name", k)]), "");
                }
            }
            _ => {}
        }
    }
}

fn compose(rel: &str, text: &str, out: &mut Vec<Finding>) {
    let Some(file) = tree::parse(Format::Yaml, text) else { return };
    for service in file.get("services").map(Yaml::pairs).unwrap_or_default() {
        for key in ["command", "entrypoint"] {
            if let Some(c) = service.value.get(key) {
                start_command(rel, text, c.range.clone(), out);
            }
        }
        let Some(env) = service.value.get("environment") else { continue };
        let source = |n: &Yaml| text[n.range.clone()].to_string();
        let listed = env.items().iter().filter_map(|i| Some((i.range.start, i.text()?.split_once('=').map(|(k, v)| (k.to_string(), v.to_string()))?)));
        let mapped = env.pairs().iter().map(|p| (p.key_range.start, (p.key.clone(), source(&p.value))));
        for (at, (k, _)) in listed.chain(mapped).filter(|(_, (k, v))| debug_variable(k, v)) {
            Say { rel, text, out }.add(Group::Containers, true, at, trf("{name} turns debug mode on in {service}", &[("name", &k), ("service", &service.key)]), "");
        }
    }
}

// --- Django's own checks -------------------------------------------------------------------

/// The input of [`SCRIPT`]; `manage` is the full path.
pub fn job(manage: &Path, checked: &Checked) -> serde_json::Value {
    serde_json::json!({"manage": manage, "settings": checked.settings})
}

#[derive(Deserialize)]
struct Said {
    code: i32,
    out: String,
    err: String,
}

#[derive(Deserialize)]
struct Answer {
    check: Said,
    migrations: Said,
}

/// What the checks above say too, by the check's id.
const SAME: &[(&str, Group, &str)] = &[("security.W018", Group::Debug, "DEBUG"), ("security.W009", Group::Secrets, "SECRET_KEY"), ("security.W020", Group::Access, "ALLOWED_HOSTS")];

/// Adds what the answer of [`SCRIPT`] says to the findings.
pub fn read_django(answer: &[u8], checked: &mut Checked) -> Result<(), String> {
    let a: Answer = serde_json::from_slice(answer).map_err(|e| e.to_string())?;
    let rel = checked.settings_file.clone().or_else(|| checked.manage.clone()).unwrap_or_default();
    let finding = |group, serious, text: String, hint: String| Finding { group, serious, rel: rel.clone(), line: 0, col: 0, text, hint, fix: None };
    let last_line = |s: &str| s.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
    let issues = issues(&format!("{}\n{}", a.check.err, a.check.out));
    if issues.is_empty() && a.check.code != 0 {
        checked.findings.push(finding(Group::Django, true, trf("manage.py check --deploy did not run: {error}", &[("error", &last_line(&a.check.err))]), String::new()));
    }
    for i in issues {
        let known = |g: Group, name: &str| checked.findings.iter().any(|f| f.group == g && f.text.starts_with(name));
        if !SAME.iter().any(|(id, g, name)| *id == i.id && known(*g, name)) {
            checked.findings.push(finding(Group::Django, i.serious, i.text, i.hint));
        }
    }
    // Only the exit code says it: its words are translated.
    if a.migrations.code == 1 && !a.migrations.out.trim().is_empty() {
        let mut files = a.migrations.out.lines().map(str::trim).filter(|l| l.ends_with(".py")).peekable();
        if files.peek().is_none() {
            checked.findings.push(finding(Group::Migrations, true, last_line(&a.migrations.out), tr("Run makemigrations.").into()));
        }
        for f in files {
            checked.findings.push(finding(Group::Migrations, true, trf("The models changed after the last migration: {file} would be made", &[("file", f)]), tr("Run makemigrations.").into()));
        }
    } else if a.migrations.code != 0 {
        checked.findings.push(finding(Group::Migrations, false, trf("makemigrations --check did not run: {error}", &[("error", &last_line(&a.migrations.err))]), String::new()));
    }
    checked.findings.sort_by_key(|f| (f.group, !f.serious));
    Ok(())
}

struct Issue {
    serious: bool,
    id: String,
    text: String,
    hint: String,
}

/// `?: (security.W004) You have not set a value for …` and the hints under them.
fn issues(said: &str) -> Vec<Issue> {
    let mut out: Vec<Issue> = Vec::new();
    let mut serious = false;
    let mut inside = false;
    for l in said.lines() {
        let t = l.trim();
        if t.is_empty() {
            inside = false;
        } else if !l.starts_with(char::is_whitespace) && t.ends_with(':') && t.chars().all(|c| c.is_ascii_uppercase() || c == ':') {
            serious = matches!(t, "ERRORS:" | "CRITICALS:");
        } else if let Some((object, rest)) = l.split_once(": (").filter(|(o, _)| !o.starts_with(char::is_whitespace)) {
            let Some((id, text)) = rest.split_once(") ") else { continue };
            let text = if object == "?" { format!("{text} ({id})") } else { format!("{object}: {text} ({id})") };
            out.push(Issue { serious, id: id.into(), text, hint: String::new() });
            inside = true;
        } else if let Some(i) = out.last_mut().filter(|_| inside) {
            match t.strip_prefix("HINT: ") {
                Some(h) => i.hint = h.into(),
                None if !i.hint.is_empty() => i.hint = format!("{} {t}", i.hint),
                None => i.text = format!("{} {t}", i.text),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checked(name: &str, files: &[(&str, &str)]) -> Checked {
        let root = std::env::temp_dir().join(format!("litebrisk-deploy-{name}-{}", std::process::id())).join("Мій сайт");
        for (rel, text) in files {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let list: Vec<String> = files.iter().map(|(r, _)| r.to_string()).collect();
        let c = check(&root, &list, &HashMap::new(), &AtomicBool::new(false)).unwrap();
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
        c
    }

    fn shown(c: &Checked) -> Vec<String> {
        c.findings.iter().map(|f| format!("{}{}:{} {}", if f.serious { "!" } else { "" }, f.rel, f.line + 1, f.text)).collect()
    }

    const MANAGE: &str = "import os\nos.environ.setdefault(\"DJANGO_SETTINGS_MODULE\", \"site.settings\")\n";

    #[test]
    fn a_new_django_project() {
        let c = checked(
            "new",
            &[
                ("manage.py", MANAGE),
                ("site/settings.py", "SECRET_KEY = \"django-insecure-abc\"\nDEBUG = True\nALLOWED_HOSTS = []\nCORS_ALLOW_ALL_ORIGINS = True\n"),
                ("shop/models.py", "from django.db import models\nclass Item(models.Model): ...\n"),
                ("done/models.py", "from django.db import models\nclass Item(models.Model): ...\n"),
                ("done/migrations/0001_initial.py", ""),
            ],
        );
        assert_eq!(
            shown(&c),
            [
                "!site/settings.py:2 DEBUG is on: errors show the source and the settings to who asks",
                "!site/settings.py:1 SECRET_KEY is the one startproject made, marked as insecure",
                "!site/settings.py:3 ALLOWED_HOSTS is empty: with DEBUG off every request is refused",
                "site/settings.py:4 CORS lets every site in",
                "!shop/models.py:1 shop has models and no migrations: its tables will not be made",
            ]
        );
        assert_eq!((c.manage.as_deref(), c.settings.as_deref(), c.settings_file.as_deref()), (Some("manage.py"), None, Some("site/settings.py")));
        assert!(!format!("{c:?}").contains("abc"));
    }

    #[test]
    fn the_settings_that_are_deployed_count() {
        let base = "import os\nSECRET_KEY = os.environ[\"KEY\"]\nDEBUG = True\nALLOWED_HOSTS = [\"a.example\"]\n";
        let split = |production: &str| {
            checked(
                "split",
                &[
                    ("manage.py", "import os\nos.environ.setdefault('DJANGO_SETTINGS_MODULE', 'site.settings.local')\n"),
                    ("site/settings/base.py", base),
                    ("site/settings/local.py", "from .base import *\nSECRET_KEY = 'x'\n"),
                    ("site/settings/production.py", production),
                ],
            )
        };
        let good = split("from .base import *\nDEBUG = False\n");
        assert_eq!(shown(&good), Vec::<String>::new());
        assert_eq!(good.settings.as_deref(), Some("site.settings.production"));
        assert_eq!(shown(&split("from .base import *\n")), ["!site/settings/base.py:3 DEBUG is on: errors show the source and the settings to who asks"]);
        // What comes before the import is overwritten by it.
        assert_eq!(shown(&split("DEBUG = False\nfrom .base import *\n")).len(), 1);
    }

    #[test]
    fn values_from_the_environment() {
        let of = |line: &str| shown(&checked("env", &[("manage.py", MANAGE), ("site/settings.py", &format!("{line}\n{}", if line.starts_with("DEBUG") { "SECRET_KEY = env('K')\nALLOWED_HOSTS = ['a']" } else { "DEBUG = False\nALLOWED_HOSTS = ['a']" }))]));
        for on in [
            "DEBUG = os.environ.get('DEBUG', 'True') == 'True'",
            "DEBUG = env.bool('DEBUG', default=True)",
            "DEBUG = config('DEBUG', default=True, cast=bool)",
            "DEBUG = bool(int(os.getenv('DEBUG', 1)))",
            "DEBUG = os.getenv('DEBUG', '1').lower() == '1'",
        ] {
            assert_eq!(of(on), ["!site/settings.py:1 DEBUG is on unless the environment turns it off"], "{on}");
        }
        for off in ["DEBUG = os.environ.get('DEBUG') == '1'", "DEBUG = os.environ.get('DEBUG', '') != ''", "DEBUG = env.bool('DEBUG', default=False)", "DEBUG = os.environ.get('DEBUG', 'False') == 'True'", "DEBUG = not PRODUCTION"] {
            assert_eq!(of(off), Vec::<String>::new(), "{off}");
        }
        assert!(of("SECRET_KEY = os.environ.get('K', 'a long enough one')")[0].contains("has a default in the source"));
        assert!(of("SECRET_KEY = ''")[0].contains("is empty"));
        assert!(of("X = 1")[0].contains("SECRET_KEY is not set"));
        assert_eq!(of("SECRET_KEY = os.environ.get('K', '')"), Vec::<String>::new());
    }

    #[test]
    fn applications_without_django() {
        let c = checked(
            "apps",
            &[
                (
                    "app/main.py",
                    "app = FastAPI(debug=True)\napp.add_middleware(\n    CORSMiddleware,\n    allow_origins=[\"*\"],\n    allow_credentials=True,\n)\nother.add_middleware(CORSMiddleware, allow_origins=[\"https://a.example\"])\n",
                ),
                ("app/config.py", "class Settings(BaseSettings):\n    secret_key: str = \"changeme\"\n    jwt_secret: str\n    debug: bool = False\n"),
                ("web.py", "def create_app():\n    app = Flask(__name__)\n    app.config[\"SECRET_KEY\"] = \"kf83jfnv83jfmvi3\"\n    CORS(app)\n    return app\n\nif __name__ == \"__main__\":\n    create_app().run(debug=True)\n"),
                ("tests/test_a.py", "SECRET_KEY = \"x\"\napp = FastAPI(debug=True)\n"),
                ("broken.py", "SECRET_KEY = (\ndef ("),
            ],
        );
        assert_eq!(
            shown(&c),
            [
                "!app/main.py:1 FastAPI is made with debug=True: errors show the source to who asks",
                "web.py:8 The application starts with debug=True, which lets who reaches it run code",
                "!app/config.py:2 secret_key is a stand-in that anybody can guess",
                "web.py:3 SECRET_KEY is written in the source: who can read the code has it",
                "!app/main.py:2 CORS lets every site in, with the user's cookies",
                "web.py:4 CORS lets every site in",
            ]
        );
        assert!(c.manage.is_none() && !format!("{c:?}").contains("kf83"));
    }

    #[test]
    fn docker_files() {
        let docker = "FROM python:3.12 AS dev\nCMD [\"python\", \"manage.py\", \"runserver\"]\nFROM python:3.12\nENV FLASK_DEBUG=1 PORT=80\nCMD [\"uvicorn\", \"app:app\", \"--reload\", \"--host\", \"0.0.0.0\"]\n";
        let compose = "services:\n  web:\n    command: uvicorn app:app --reload --port 80\n    environment:\n      - DEBUG=true\n  api:\n    command: [flask, run]\n    environment:\n      DEBUG: \"0\"\n  site:\n    command: uvicorn app:app --reload --reload-dir src\n";
        let c = checked("docker", &[("Dockerfile", docker), ("Dockerfile.dev", "CMD flask run\n"), ("docker-compose.yml", compose), ("docker-compose.override.yml", compose)]);
        assert_eq!(
            shown(&c),
            [
                "!Dockerfile:4 FLASK_DEBUG turns debug mode on in the image",
                "!Dockerfile:5 --reload watches the files, for development",
                "!docker-compose.yml:3 --reload watches the files, for development",
                "!docker-compose.yml:5 DEBUG turns debug mode on in web",
                "!docker-compose.yml:7 flask run is a development server",
                "!docker-compose.yml:11 --reload watches the files, for development",
            ]
        );
        let fixed = |text: &str, i: usize| {
            let f = c.findings[i].fix.clone().unwrap();
            assert_eq!(&text[f.range.clone()], f.was);
            format!("{}{}{}", &text[..f.range.start], f.with, &text[f.range.end..])
        };
        assert!(fixed(docker, 1).contains("CMD [\"uvicorn\", \"app:app\", \"--host\", \"0.0.0.0\"]"));
        assert!(fixed(compose, 2).contains("command: uvicorn app:app --port 80\n"));
        assert!(c.findings[4].fix.is_none() && c.findings[5].fix.is_none());
        let first = without_word("CMD [\"--reload\", \"x\"]", 6..14);
        assert_eq!((first.range, first.was.as_str()), (5..17, "\"--reload\", "));
    }

    #[test]
    fn what_django_says() {
        let mut c = checked("said", &[("manage.py", MANAGE), ("site/settings.py", "SECRET_KEY = env('K')\nDEBUG = True\nALLOWED_HOSTS = ['a']\n")]);
        let said = serde_json::json!({
            "check": {"code": 0, "out": "", "err": "System check identified some issues:\n\nERRORS:\nshop.Item.name: (fields.E120) CharFields must define a 'max_length' attribute.\n\nWARNINGS:\n?: (security.W004) You have not set a value for the SECURE_HSTS_SECONDS setting. If your entire site\n?: (security.W018) You should not have DEBUG set to True in deployment.\n?: (urls.W002) Your URL pattern has a route\n\tHINT: Remove this slash as it is\n\tunnecessary.\n\nSystem check identified 4 issues (0 silenced).\n"},
            "migrations": {"code": 1, "out": "Migrations for 'shop':\n  shop/migrations/0002_item_name.py\n    + Add field name to item\n", "err": ""},
        });
        read_django(said.to_string().as_bytes(), &mut c).unwrap();
        assert_eq!(
            shown(&c),
            [
                "!site/settings.py:2 DEBUG is on: errors show the source and the settings to who asks",
                "!site/settings.py:1 The models changed after the last migration: shop/migrations/0002_item_name.py would be made",
                "!site/settings.py:1 shop.Item.name: CharFields must define a 'max_length' attribute. (fields.E120)",
                "site/settings.py:1 You have not set a value for the SECURE_HSTS_SECONDS setting. If your entire site (security.W004)",
                "site/settings.py:1 Your URL pattern has a route (urls.W002)",
            ]
        );
        assert_eq!(c.findings[4].hint, "Remove this slash as it is unnecessary.");
        let failed = serde_json::json!({"check": {"code": 1, "out": "", "err": "Traceback\nModuleNotFoundError: No module named 'django'\n"}, "migrations": {"code": 1, "out": "", "err": "x\nModuleNotFoundError: No module named 'django'\n"}});
        read_django(failed.to_string().as_bytes(), &mut c).unwrap();
        assert!(shown(&c).iter().any(|s| s.contains("check --deploy did not run: ModuleNotFoundError")) && shown(&c).iter().any(|s| s.contains("makemigrations --check did not run")));
        assert!(read_django(b"nonsense", &mut c).is_err());
    }
}
