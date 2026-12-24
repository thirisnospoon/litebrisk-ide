//! A SQLAlchemy or SQLModel table in a FastAPI application: Pydantic schemas, a router with
//! five routes, its registration, a test and an Alembic migration.

use super::{edit, is_secret, open_to_all, python, Entity, Part, Plan, Project};
use crate::classes::PyFile;
use crate::models::{Field, Kind, Type};
use i18n::{tr, trf};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// How a route gets its database session.
struct Session {
    /// `Session`, `AsyncSession`.
    class: String,
    /// The function that gives it, and its file.
    maker: String,
    at: PathBuf,
    /// `SessionDep = Annotated[Session, Depends(get_session)]`, and its file.
    alias: Option<(String, PathBuf)>,
    /// `db`, `session`.
    param: String,
    is_async: bool,
}

/// The first line that starts with `def` or `async def`, a name that speaks of a session, and
/// gives one with `yield`.
fn session_maker(f: &PyFile) -> Option<(String, bool)> {
    if !f.src.contains("yield") {
        return None;
    }
    let lines: Vec<&str> = f.src.lines().collect();
    lines.iter().enumerate().find_map(|(i, l)| {
        let is_async = l.starts_with("async def ");
        let name = l.strip_prefix("async def ").or_else(|| l.strip_prefix("def "))?.split('(').next()?.trim();
        let speaks = name.contains("session") || name.ends_with("_db") || name == "db";
        let body = lines[i + 1..].iter().take_while(|l| l.is_empty() || l.starts_with([' ', '\t', ')']));
        (speaks && body.clone().any(|l| l.contains("yield"))).then(|| (name.to_string(), is_async))
    })
}

fn session(p: &Project, e: &Entity) -> Option<Session> {
    let app = |f: &PyFile| !p.is_test(&f.path);
    let of = p.nearest(&e.file.path, |f| app(f) && session_maker(f).is_some())?;
    let (maker, is_async) = session_maker(&of)?;
    let mut alias = None;
    let mut params: BTreeMap<String, usize> = BTreeMap::new();
    let mut classes: Vec<String> = Vec::new();
    let lines = || p.files.iter().filter(|f| app(f)).flat_map(|f| f.src.lines().map(move |l| (f, l)));
    for (f, l) in lines() {
        let depends = l.contains(&format!("Depends({maker})"));
        if let Some((name, value)) = l.split_once('=').filter(|(n, v)| depends && !n.starts_with([' ', '\t', '#']) && v.trim_start().starts_with("Annotated[")) {
            let name = name.split(':').next().unwrap_or(name).trim();
            if alias.is_none() {
                alias = Some((name.to_string(), f.path.clone()));
            }
            classes.extend(value.trim_start().trim_start_matches("Annotated[").split(',').next().map(|c| c.trim().to_string()));
        } else if depends {
            let before = l.split("Depends(").next().unwrap_or(l);
            let before = before.rsplit_once("Annotated[").map_or_else(|| (before.to_string(), String::new()), |(a, b)| (a.to_string(), b.to_string()));
            let head = before.0.trim_end().trim_end_matches('=').trim_end();
            if let Some((name, ty)) = head.rsplit(['(', ',']).next().and_then(|h| h.split_once(':')) {
                *params.entry(name.trim().to_string()).or_default() += 1;
                let ty = if before.1.is_empty() { ty } else { before.1.split(',').next().unwrap_or("") };
                classes.push(ty.trim().to_string());
            }
        }
    }
    if let Some((a, _)) = &alias {
        let used = format!(": {a}");
        for (l, i) in lines().filter_map(|(_, l)| Some((l, l.find(&used)?))) {
            let name: String = l[..i].chars().rev().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            *params.entry(name.chars().rev().collect()).or_default() += 1;
        }
    }
    let class = classes.into_iter().find(|c| c.ends_with("Session")).unwrap_or_else(|| if is_async { "AsyncSession" } else { "Session" }.into());
    let is_async = is_async && (class.contains("Async") || of.src.contains("AsyncSession") || of.src.contains("async_sessionmaker"));
    let param = params.into_iter().filter(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_alphanumeric() || c == '_')).max_by_key(|(_, n)| *n).map_or_else(|| "db".into(), |(n, _)| n);
    let class = class.rsplit('.').next().unwrap_or("Session").to_string();
    Some(Session { class, maker, at: of.path.clone(), alias, param, is_async })
}

/// A type as an annotation, and what it needs imported.
fn annotation(ty: &Type, class: Option<&str>, imports: &mut Vec<(&'static str, &'static str)>) -> String {
    let mut need = |module, name| {
        imports.push((module, name));
        name.to_string()
    };
    match ty {
        Type::Int => "int".into(),
        Type::Float => "float".into(),
        Type::Bool => "bool".into(),
        Type::Str => "str".into(),
        Type::Bytes => "bytes".into(),
        Type::Decimal => need("decimal", "Decimal"),
        Type::Date => need("datetime", "date"),
        Type::DateTime => need("datetime", "datetime"),
        Type::Time => need("datetime", "time"),
        Type::Duration => need("datetime", "timedelta"),
        Type::Uuid => need("uuid", "UUID"),
        Type::Email => need("pydantic", "EmailStr"),
        Type::Url => need("pydantic", "HttpUrl"),
        Type::Json => format!("dict[str, {}]", need("typing", "Any")),
        Type::Choice(v) => match class {
            Some(c) => c.rsplit('.').next().unwrap_or(c).to_string(),
            None => format!("{}[{}]", need("typing", "Literal"), v.join(", ")),
        },
        Type::List(t) => format!("list[{}]", annotation(t, None, imports)),
        Type::Dict(t) => format!("dict[str, {}]", annotation(t, None, imports)),
        Type::Class(_) | Type::Other(_) => need("typing", "Any"),
    }
}

/// Where the schemas are, or would be: the file and whether it is this entity's own.
fn schemas_file(p: &Project, e: &Entity) -> PathBuf {
    let is_schemas = |f: &PyFile| {
        let name = f.path.file_stem().and_then(|n| n.to_str()).unwrap_or("");
        let dir = f.path.parent().and_then(Path::file_name).and_then(|n| n.to_str()).unwrap_or("");
        !p.is_test(&f.path) && (matches!(name, "schemas" | "schema") || matches!(dir, "schemas" | "schema"))
    };
    let near = e.file.path.parent().unwrap_or(&e.file.path);
    if let Some(f) = p.nearest(&e.file.path, is_schemas) {
        let dir = f.path.parent().unwrap_or(near);
        return if matches!(dir.file_name().and_then(|n| n.to_str()), Some("schemas" | "schema")) { dir.join(format!("{}.py", file_name(p, dir, e))) } else { f.path.clone() };
    }
    if matches!(e.model.kind, Kind::SqlModel { .. }) {
        return e.file.path.clone();
    }
    let package = matches!(near.file_name().and_then(|n| n.to_str()), Some("models" | "model"));
    match near.parent().filter(|_| package) {
        Some(up) => up.join("schemas").join(format!("{}.py", e.one)),
        None => near.join("schemas.py"),
    }
}

/// `item` or `items`: as the other files of the folder are called.
fn file_name(p: &Project, dir: &Path, e: &Entity) -> String {
    let names: Vec<&str> = p.files.iter().filter(|f| f.path.parent() == Some(dir)).filter_map(|f| f.path.file_stem()?.to_str()).filter(|n| !n.starts_with('_') && !matches!(*n, "base" | "deps" | "common")).collect();
    let many = names.iter().filter(|n| n.ends_with('s')).count();
    if many * 2 > names.len() { e.many.clone() } else { e.one.clone() }
}

struct Schemas {
    create: String,
    update: String,
    read: String,
    at: PathBuf,
}

fn schemas(p: &mut Project, e: &Entity, base: &Path, plan: &mut Plan) -> Schemas {
    let at = schemas_file(p, e);
    // The name of what is answered, as the other schemas have it.
    let mut ends: BTreeMap<&str, usize> = BTreeMap::new();
    for c in p.files.iter().filter(|f| !p.is_test(&f.path)).flat_map(|f| &f.classes).filter(|c| !c.bases.is_empty()) {
        for end in ["Read", "Out", "Response", "Public"] {
            if c.name.len() > end.len() && c.name.ends_with(end) {
                *ends.entry(end).or_default() += 1;
            }
        }
    }
    let end = ends.into_iter().max_by_key(|(_, n)| *n).map_or("Read", |(e, _)| e);
    let names = Schemas { create: format!("{}Create", e.name()), update: format!("{}Update", e.name()), read: format!("{}{end}", e.name()), at };
    let old = p.files.iter().any(|f| f.src.contains("orm_mode") && !p.is_test(&f.path));
    let sqlmodel = matches!(e.model.kind, Kind::SqlModel { .. });
    let parent = if sqlmodel { "SQLModel" } else { "BaseModel" };
    let have: Vec<String> = p.sources.file(&names.at).map(|f| f.classes.iter().map(|c| c.name.clone()).collect()).unwrap_or_default();

    let mut imports: Vec<(&'static str, &'static str)> = vec![(if sqlmodel { "sqlmodel" } else { "pydantic" }, parent)];
    let mut enums: Vec<String> = Vec::new();
    let mut body: Vec<String> = Vec::new();
    let mut line = |f: &Field, imports: &mut Vec<_>, all_optional: bool, limits: bool| {
        let class = e.choice_class(&f.name).filter(|_| matches!(f.ty, Type::Choice(_)));
        enums.extend(class.clone());
        let mut ty = annotation(&f.ty, class.as_deref(), imports);
        let free = f.optional || all_optional;
        if free {
            ty.push_str(" | None");
        }
        let default = match &f.default {
            _ if all_optional => Some("None".to_string()),
            // An enumeration's default is a member, which the plain text is not.
            Some(d) if limits && class.is_none() => Some(d.clone()),
            _ if limits && (f.optional || f.has_default) => Some("None".into()),
            _ => None,
        };
        let odd = limits && !free && default.as_deref() == Some("None");
        if odd {
            ty.push_str(" | None");
        }
        match (f.max_length.filter(|_| limits && matches!(f.ty, Type::Str)), default) {
            (Some(n), d) => {
                imports.push((if sqlmodel { "sqlmodel" } else { "pydantic" }, "Field"));
                let d = d.map(|d| format!("default={d}, ")).unwrap_or_default();
                format!("    {}: {ty} = Field({d}max_length={n})\n", f.name)
            }
            (None, Some(d)) => format!("    {}: {ty} = {d}\n", f.name),
            (None, None) => format!("    {}: {ty}\n", f.name),
        }
    };
    // A key that is made by hand is given once, and the address says it later.
    let class = |name: &str, rows: String, body: &mut Vec<String>| {
        if !have.contains(&name.to_string()) {
            body.push(format!("class {name}({parent}):\n{}", if rows.is_empty() { "    pass\n".into() } else { rows }));
        }
    };
    let create: String = e.given().map(|f| line(f, &mut imports, false, true)).collect();
    let update: String = e.given().filter(|f| !f.primary).map(|f| line(f, &mut imports, true, true)).collect();
    let mut read: String = e.model.fields.iter().filter(|f| !is_secret(&f.name)).map(|f| line(&Field { optional: f.optional && !f.primary, ..f.clone() }, &mut imports, false, false)).collect();
    if !sqlmodel {
        if old {
            read.push_str("\n    class Config:\n        orm_mode = True\n");
        } else {
            imports.push(("pydantic", "ConfigDict"));
            read.insert_str(0, "    model_config = ConfigDict(from_attributes=True)\n\n");
        }
    }
    class(&names.create, create, &mut body);
    class(&names.update, update, &mut body);
    class(&names.read, read, &mut body);
    if body.is_empty() {
        return names;
    }
    let own = names.at == e.file.path;
    let from = e.file.clone();
    let mut classes: Vec<(String, String)> = Vec::new();
    for c in enums.iter().filter(|_| !own) {
        let short = c.rsplit('.').next().unwrap_or(c).to_string();
        let at = p.sources.class(&from, c).map(|f| f.file.path.clone()).unwrap_or_else(|| from.path.clone());
        classes.push((p.import_path(base, &names.at, &at), short));
    }
    if imports.contains(&("pydantic", "EmailStr")) {
        plan.notes.push(tr("EmailStr needs the package email-validator").into());
    }
    let at = names.at.clone();
    p.change(plan, Part::Schemas, &at, |src| {
        let text = edit::append(src, &body.join("\n\n"));
        let text = imports.iter().fold(text, |t, (m, n)| edit::import(&t, m, n));
        classes.iter().fold(text, |t, (m, n)| edit::import(&t, m, n))
    });
    package(p, &at, base, plan, &[&names.create, &names.update, &names.read]);
    names
}

/// `__init__.py` of a new file's folder: made when its neighbours have one, and given the new
/// names when it passes on those of the other files.
fn package(p: &Project, file: &Path, base: &Path, plan: &mut Plan, names: &[&str]) {
    let Some(dir) = file.parent() else { return };
    let init = dir.join("__init__.py");
    if file == init {
        return;
    }
    let stem = file.file_stem().and_then(|n| n.to_str()).unwrap_or_default().to_string();
    match p.text(&init) {
        Some(src) if !names.is_empty() => {
            let dotted = src.lines().any(|l| l.starts_with("from .") && !l.starts_with("from . "));
            let whole = p.module(base, dir);
            let absolute = src.lines().any(|l| l.starts_with(&format!("from {whole}.")));
            if dotted || absolute {
                let module = if dotted { format!(".{stem}") } else { format!("{whole}.{stem}") };
                p.change(plan, Part::Application, &init, |s| names.iter().fold(s.to_string(), |t, n| edit::import(&t, &module, n)));
            }
        }
        Some(_) => {}
        None => {
            let folder_is_new = !dir.is_dir();
            if folder_is_new && dir.parent().is_some_and(|up| up.join("__init__.py").is_file()) {
                p.change(plan, Part::Application, &init, |_| String::new());
                // An empty new file is a change, too.
                if !plan.files.iter().any(|f| f.path == init) {
                    plan.files.push(super::FilePlan { part: Part::Application, path: init, before: None, after: String::new() });
                }
            }
        }
    }
}

/// The file with the application, its name there; `create_app` when a function makes it.
fn application(p: &Project, e: &Entity) -> Option<(PathBuf, String, bool)> {
    let whole = |f: &PyFile| edit::made_by(&f.src, "FastAPI").is_some();
    let made = |f: &PyFile| edit::calls(&f.src, "FastAPI").first().is_some();
    let app = |f: &PyFile| !p.is_test(&f.path) && f.src.contains("FastAPI(");
    if let Some(f) = p.nearest(&e.file.path, |f| app(f) && whole(f)) {
        return Some((f.path.clone(), edit::made_by(&f.src, "FastAPI")?.0, false));
    }
    let f = p.nearest(&e.file.path, |f| app(f) && made(f))?;
    let factory = f.src.lines().filter_map(|l| l.strip_prefix("def ")?.split('(').next()).find(|n| n.contains("app"))?.to_string();
    // `app = create_app()`, here or in another file.
    let used = p.nearest(&f.path, |f| !p.is_test(&f.path) && edit::made_by(&f.src, &factory).is_some());
    match used {
        Some(u) => Some((u.path.clone(), edit::made_by(&u.src, &factory)?.0, false)),
        None => Some((f.path.clone(), factory, true)),
    }
}

/// Adds the router to the application the way the others are added. Gives what
/// `APIRouter(...)` takes.
fn register(p: &Project, e: &Entity, base: &Path, router: &Path, plan: &mut Plan) -> String {
    let path = format!("/{}", e.many.replace('_', "-"));
    let own = format!("prefix=\"{path}\", tags=[\"{}\"]", e.many);
    // The file that includes routers of the same folder, else any that includes some.
    let siblings: Vec<String> = p.files.iter().filter(|f| f.path.parent() == router.parent()).filter_map(|f| f.path.file_stem()?.to_str().map(str::to_string)).collect();
    let score = |f: &PyFile| {
        let calls = edit::calls(&f.src, "include_router");
        calls.iter().filter(|(_, t)| siblings.iter().any(|s| t.contains(&format!("({s}.")) || t.contains(&format!("({s}_")))).count() * 100 + calls.len()
    };
    let best = p.files.iter().filter(|f| !p.is_test(&f.path) && f.src.contains("include_router(")).max_by_key(|f| score(f)).filter(|f| score(f) > 0).cloned();
    let (file, call) = match best {
        Some(f) => {
            let call = edit::calls(&f.src, "include_router").pop();
            (f.path.clone(), call)
        }
        None => match application(p, e) {
            Some((f, ..)) => (f, None),
            None => {
                plan.notes.push(tr("The application (FastAPI(...)) was not found: include the new router yourself").into());
                return own;
            }
        },
    };
    let src = p.text(&file).unwrap_or_default();
    let module = p.import_path(base, &file, router);
    let (up, last) = module.rsplit_once('.').map_or(("", module.as_str()), |(u, l)| (u, l));
    let up = if module.starts_with('.') && up.chars().all(|c| c == '.') { ".".repeat(up.len() + 1) } else { up.to_string() };
    let mut takes = own.clone();
    let (at, line, imported) = match call {
        Some((at, text)) => {
            let object = text.split('.').next().unwrap_or("app").to_string();
            let inner = text.split_once('(').map_or("", |(_, i)| i.strip_suffix(')').unwrap_or(i));
            let (first, rest) = inner.split_once(',').map_or((inner.trim(), ""), |(a, b)| (a.trim(), b.trim().trim_end_matches(',')));
            let mut rest = rest.split_whitespace().collect::<Vec<_>>().join(" ");
            // `prefix="/users"` of one router, not `prefix="/api"` of all.
            let was = first.split('.').next().unwrap_or(first).trim_end_matches("_router");
            let its = rest.split("prefix=").nth(1).and_then(|t| t.get(1..)).and_then(|t| t.split(['"', '\'']).next()).unwrap_or("").to_string();
            let ends = its.rsplit('/').next().unwrap_or("").replace('-', "_");
            if !ends.is_empty() && (ends.trim_end_matches('s') == was.trim_end_matches('s') || ends == super::plural(was)) {
                rest = format!("prefix=\"{}{path}\", tags=[\"{}\"]", &its[..its.len() - ends.len() - 1], e.many);
                takes.clear();
            } else if rest.contains("tags=") {
                rest = if its.is_empty() { String::new() } else { format!("prefix=\"{its}\"") };
            }
            let rest = if rest.is_empty() { rest } else { format!(", {rest}") };
            if first.ends_with("_router") || first == "router" {
                (at, format!("{object}.include_router({}_router{rest})", e.many), Err(format!("router as {}_router", e.many)))
            } else {
                (at, format!("{object}.include_router({last}.router{rest})"), Ok(last.to_string()))
            }
        }
        None => {
            let (app, at) = edit::made_by(&src, "FastAPI").unwrap_or_else(|| ("app".into(), edit::calls(&src, "FastAPI").first().map_or(0, |(a, _)| *a)));
            (at, format!("{app}.include_router({last}.router)"), Ok(last.to_string()))
        }
    };
    if up.is_empty() && imported.is_ok() {
        // A module beside the application: `import items`.
        p.change(plan, Part::Application, &file, |s| edit::import(&edit::after_statement(s, at, &line), last, ""));
    } else {
        let (from, name) = match imported {
            Ok(n) => (up, n),
            Err(n) => (module.clone(), n),
        };
        p.change(plan, Part::Application, &file, |s| edit::import(&edit::after_statement(s, at, &line), &from, &name));
    }
    package(p, router, base, plan, &[]);
    takes
}

/// The folder of routers and the new file there.
fn router_file(p: &Project, e: &Entity) -> PathBuf {
    let is_router = |f: &PyFile| !p.is_test(&f.path) && edit::made_by(&f.src, "APIRouter").is_some();
    let folder = |f: &PyFile| {
        let own = p.files.iter().filter(|o| o.path.parent() == f.path.parent() && is_router(o)).count();
        let named = f.path.parent().and_then(Path::file_name).and_then(|n| n.to_str()).is_some_and(|n| matches!(n, "routers" | "routes" | "endpoints" | "api" | "views"));
        named || own > 1
    };
    if let Some(dir) = p.nearest(&e.file.path, |f| is_router(f) && folder(f)).and_then(|f| f.path.parent().map(Path::to_path_buf)) {
        return dir.join(format!("{}.py", file_name(p, &dir, e)));
    }
    // One module per subject (`users/router.py`): beside the model.
    if let Some(f) = p.nearest(&e.file.path, |f| is_router(f) && f.path.file_stem().is_some_and(|n| n == "router")) {
        let near = e.file.path.parent().unwrap_or(&p.idx.root).join("router.py");
        if f.path.parent() != e.file.path.parent() && !near.exists() {
            return near;
        }
    }
    let app = application(p, e).map(|(f, ..)| f);
    let dir = app.as_deref().and_then(Path::parent).or(e.file.path.parent()).unwrap_or(&p.idx.root);
    dir.join("routers").join(format!("{}.py", e.many))
}

fn routes(p: &mut Project, e: &Entity, s: &Session, sc: &Schemas, base: &Path, plan: &mut Plan) -> Result<PathBuf, String> {
    let at = router_file(p, e);
    if at.exists() {
        let rel = at.strip_prefix(&p.idx.root).unwrap_or(&at).display().to_string();
        return Err(trf("{file} is there already", &[("file", &rel)]));
    }
    let takes = register(p, e, base, &at, plan);
    let (name, one, many, db) = (e.name(), &e.one, &e.many, &s.param);
    let mut imports: Vec<(String, String)> = Vec::new();
    let mut need = |m: &str, n: &str| imports.push((m.into(), n.into()));
    need("fastapi", "APIRouter");
    need("fastapi", "HTTPException");
    need("fastapi", "Query");
    need("typing", "Annotated");
    need("sqlalchemy", "select");
    let dep = match &s.alias {
        Some((a, file)) => {
            need(&p.import_path(base, &at, file), a);
            a.clone()
        }
        None => {
            need("fastapi", "Depends");
            let from = match (e.model.kind, s.is_async) {
                (Kind::SqlModel { .. }, false) => "sqlmodel",
                (Kind::SqlModel { .. }, true) if s.class == "AsyncSession" => "sqlmodel.ext.asyncio.session",
                (_, true) => "sqlalchemy.ext.asyncio",
                (_, false) => "sqlalchemy.orm",
            };
            need(from, &s.class);
            need(&p.import_path(base, &at, &s.at), &s.maker);
            format!("Annotated[{}, Depends({})]", s.class, s.maker)
        }
    };
    need(&p.import_path(base, &at, &e.file.path), name);
    let from = p.import_path(base, &at, &sc.at);
    for n in [&sc.create, &sc.update, &sc.read] {
        need(&from, n);
    }
    let mut std_imports = Vec::new();
    let key = annotation(&e.primary.ty, None, &mut std_imports);
    for (m, n) in std_imports {
        need(m, n);
    }
    let unique = e.model.fields.iter().any(|f| !f.made && (f.unique || f.primary));
    if unique {
        need("sqlalchemy.exc", "IntegrityError");
    }
    let (def, aw) = if s.is_async { ("async def", "await ") } else { ("def", "") };
    let dump = if p.files.iter().any(|f| f.src.contains("orm_mode")) { "dict" } else { "model_dump" };
    let id = format!("{one}_id");
    let pk = &e.primary.name;
    let save = |status: &str| {
        if unique {
            format!("    try:\n        {aw}{db}.commit()\n    except IntegrityError:\n        {aw}{db}.rollback()\n        raise HTTPException(409, \"{}\") from None\n{status}", conflict(name))
        } else {
            format!("    {aw}{db}.commit()\n{status}")
        }
    };
    let find = format!("    {one} = {aw}{db}.get({name}, {id})\n    if {one} is None:\n        raise HTTPException(404, \"{name} not found\")\n");
    let mut body = format!("router = APIRouter({takes})\n\n\n");
    body.push_str(&format!(
        "@router.get(\"/\", response_model=list[{read}])\n{def} list_{many}({db}: {dep}, offset: Annotated[int, Query(ge=0)] = 0, limit: Annotated[int, Query(ge=1, le=100)] = 100):\n    return ({aw}{db}.scalars(select({name}).order_by({name}.{pk}).offset(offset).limit(limit))).all()\n\n\n",
        read = sc.read
    ));
    body.push_str(&format!("@router.get(\"/{{{id}}}\", response_model={read})\n{def} get_{one}({id}: {key}, {db}: {dep}):\n{find}    return {one}\n\n\n", read = sc.read));
    body.push_str(&format!(
        "@router.post(\"/\", response_model={read}, status_code=201)\n{def} create_{one}(data: {create}, {db}: {dep}):\n    {one} = {name}(**data.{dump}(exclude_unset=True))\n    {db}.add({one})\n{}    return {one}\n\n\n",
        save(&format!("    {aw}{db}.refresh({one})\n")),
        read = sc.read,
        create = sc.create,
    ));
    body.push_str(&format!(
        "@router.patch(\"/{{{id}}}\", response_model={read})\n{def} update_{one}({id}: {key}, data: {update}, {db}: {dep}):\n{find}    for field, value in data.{dump}(exclude_unset=True).items():\n        setattr({one}, field, value)\n{}    return {one}\n\n\n",
        save(&format!("    {aw}{db}.refresh({one})\n")),
        read = sc.read,
        update = sc.update,
    ));
    body.push_str(&format!("@router.delete(\"/{{{id}}}\", status_code=204)\n{def} delete_{one}({id}: {key}, {db}: {dep}):\n{find}    {aw}{db}.delete({one})\n    {aw}{db}.commit()\n"));
    // One pair of brackets less for the plain form.
    if !s.is_async {
        body = body.replacen(&format!("return ({db}.scalars("), &format!("return {db}.scalars("), 1).replacen(".limit(limit))).all()", ".limit(limit)).all()", 1);
    }
    let text = with_imports(&body, &imports);
    p.change(plan, Part::Routes, &at, |_| text);
    Ok(at)
}

fn conflict(name: &str) -> String {
    format!("{name} conflicts with one that is there")
}

const STANDARD: &[&str] = &["__future__", "asyncio", "datetime", "decimal", "json", "typing", "uuid"];

/// A new file: the imports in three groups, then the body.
fn with_imports(body: &str, imports: &[(String, String)]) -> String {
    let mut by: BTreeMap<(u8, &str), Vec<&str>> = BTreeMap::new();
    let known = ["fastapi", "pydantic", "pytest", "sqlalchemy", "sqlmodel", "django", "rest_framework"];
    for (m, n) in imports {
        let first = m.split('.').next().unwrap_or("");
        let group = if STANDARD.contains(&first) { 0 } else if known.contains(&first) { 1 } else { 2 };
        let names = by.entry((group, m)).or_default();
        if !names.contains(&n.as_str()) {
            names.push(n);
        }
    }
    let mut out = String::new();
    let mut last = None;
    for ((group, m), mut names) in by {
        if last.is_some_and(|l| l != group) {
            out.push('\n');
        }
        last = Some(group);
        names.sort_unstable();
        out.push_str(&if names == [""] { format!("import {m}\n") } else { format!("from {m} import {}\n", names.join(", ")) });
    }
    format!("{out}\n{}{body}", if body.starts_with("router") { "" } else { "\n" })
}

fn tests(p: &mut Project, e: &Entity, s: &Session, base: &Path, plan: &mut Plan) {
    let Some((app_file, app, factory)) = application(p, e) else {
        plan.notes.push(tr("The application (FastAPI(...)) was not found: no test is made").into());
        return;
    };
    let dir = p.nearest(&e.file.path, |f| p.is_test(&f.path)).and_then(|f| f.path.parent().map(Path::to_path_buf)).unwrap_or_else(|| p.idx.root.join("tests"));
    // `tests/api/`, `tests/routers/`: where the other routes are tested.
    let at = dir.join(format!("test_{}.py", e.many));
    if at.exists() {
        plan.notes.push(trf("{file} is there already", &[("file", &at.strip_prefix(&p.idx.root).unwrap_or(&at).display().to_string())]));
        return;
    }
    let has_client = p.files.iter().any(|f| f.path.file_name().is_some_and(|n| n == "conftest.py") && dir.starts_with(f.path.parent().unwrap_or(&dir)) && f.src.contains("TestClient") && f.src.lines().any(|l| l.trim_start().starts_with("def client(")));
    let mut imports: Vec<(String, String)> = Vec::new();
    let mut need = |m: &str, n: &str| imports.push((m.into(), n.into()));
    let example = e.example(&mut p.sources);
    let (name, one, many) = (e.name(), &e.one, &e.many);
    let app_module = p.import_path(base, &at, &app_file);
    need(&app_module, &app);
    let mut body = format!("{} = {}\n\n\n", one.to_uppercase(), python(&example, 0));
    if !has_client {
        need("pytest", "");
        need("fastapi.testclient", "TestClient");
        need("sqlalchemy.pool", "StaticPool");
        need(&p.import_path(base, &at, &s.at), &s.maker);
        need(&p.import_path(base, &at, &e.file.path), name);
        let app_line = if factory { format!("    application = {app}()\n") } else { String::new() };
        let used = if factory { "application" } else { &app };
        let make = if s.is_async {
            need("sqlalchemy.ext.asyncio", "AsyncSession");
            need("sqlalchemy.ext.asyncio", "create_async_engine");
            plan.notes.push(tr("The new test needs the package aiosqlite").into());
            format!(
                "    engine = create_async_engine(\"sqlite+aiosqlite://\", poolclass=StaticPool)\n\n    async def {maker}():\n        async with engine.begin() as connection:\n            await connection.run_sync(lambda c: {name}.__table__.create(c, checkfirst=True))\n        async with AsyncSession(engine, expire_on_commit=False) as session:\n            yield session\n",
                maker = "memory_session"
            )
        } else {
            need("sqlalchemy", "create_engine");
            need(if matches!(e.model.kind, Kind::SqlModel { .. }) { "sqlmodel" } else { "sqlalchemy.orm" }, "Session");
            format!("    engine = create_engine(\"sqlite://\", connect_args={{\"check_same_thread\": False}}, poolclass=StaticPool)\n    {name}.__table__.create(engine)\n\n    def memory_session():\n        with Session(engine) as session:\n            yield session\n")
        };
        body.push_str(&format!(
            "@pytest.fixture\ndef client():\n    \"\"\"The application with an empty database in memory.\"\"\"\n{make}\n{app_line}    {used}.dependency_overrides[{maker}] = memory_session\n    yield TestClient({used})\n    {used}.dependency_overrides.pop({maker}, None)\n\n\n",
            maker = s.maker
        ));
    } else if factory {
        plan.notes.push(tr("The new test uses the fixture client of conftest.py").into());
    }
    let of = |route: &str, id: bool| {
        let who = if has_client { "client.app".to_string() } else if factory { "client.app".into() } else { app.clone() };
        if id { format!("{who}.url_path_for(\"{route}\", {one}_id={one}[\"{}\"])", e.primary.name) } else { format!("{who}.url_path_for(\"{route}\")") }
    };
    // `client.app` needs no import of the application.
    if has_client || factory {
        imports.retain(|(m, n)| !(*m == app_module && *n == app) || (factory && !has_client));
    }
    let const_name = one.to_uppercase();
    body.push_str(&format!("def test_create_and_read(client):\n    answer = client.post({}, json={const_name})\n    assert answer.status_code == 201, answer.text\n    {one} = answer.json()\n", of(&format!("create_{one}"), false)));
    if let Some((f, ..)) = e.probe() {
        body.push_str(&format!("    assert {one}[\"{0}\"] == {const_name}[\"{0}\"]\n", f.name));
    }
    body.push_str(&format!("    assert client.get({}).json() == {one}\n    assert {one} in client.get({}).json()\n\n\n", of(&format!("get_{one}"), true), of(&format!("list_{many}"), false)));
    if let Some((f, _, b)) = e.probe() {
        body.push_str(&format!(
            "def test_update(client):\n    {one} = client.post({}, json={const_name}).json()\n    answer = client.patch({}, json={{\"{}\": {}}})\n    assert answer.status_code == 200, answer.text\n    assert answer.json()[\"{}\"] == {}\n\n\n",
            of(&format!("create_{one}"), false),
            of(&format!("update_{one}"), true),
            f.name,
            python(&b, 0),
            f.name,
            python(&b, 0)
        ));
    }
    body.push_str(&format!(
        "def test_delete(client):\n    {one} = client.post({}, json={const_name}).json()\n    assert client.delete({}).status_code == 204\n    assert client.get({}).status_code == 404\n",
        of(&format!("create_{one}"), false),
        of(&format!("delete_{one}"), true),
        of(&format!("get_{one}"), true)
    ));
    let text = with_imports(&body, &imports);
    p.change(plan, Part::Tests, &at, |_| text);
}

pub fn plan(p: &mut Project, e: &Entity) -> Result<Plan, String> {
    if !p.files.iter().any(|f| f.src.contains("FastAPI(")) {
        return Err(tr("For SQLAlchemy and SQLModel the routes are made for FastAPI, which the project does not use").into());
    }
    let s = session(p, e).ok_or_else(|| tr("The function that gives routes a database session (get_db, get_session) was not found").to_string())?;
    let base = p.base();
    let mut plan = Plan::default();
    let sc = schemas(p, e, &base, &mut plan);
    routes(p, e, &s, &sc, &base, &mut plan)?;
    tests(p, e, &s, &base, &mut plan);
    super::alembic::plan(p, e, &mut plan);
    plan.notes.push(open_to_all());
    Ok(plan)
}
