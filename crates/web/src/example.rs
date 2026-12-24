//! What a request to a route needs, with example values: read from its handler's parameters
//! and the models they name.

use crate::classes::{PyFile, Sources};
use crate::models::{arg, call, model, parts, type_of, Args, Kind, Model, Type};
use crate::{ts, Framework, Index, Route};
use serde_json::{Map, Value};
use std::rc::Rc;
use tree_sitter::Node;

/// Models inside one another that are written out.
const MAX_DEPTH: usize = 6;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Example {
    /// Name and value.
    pub path: Vec<(String, String)>,
    /// Parameters that have to be given.
    pub query: Vec<(String, String)>,
    /// The names of those that need not.
    pub optional: Vec<String>,
    pub headers: Vec<(String, String)>,
    /// Fields of a form, with whether each is a file.
    pub form: Vec<(String, String, bool)>,
    pub json: Option<Value>,
}

/// Parameters the framework fills in.
const GIVEN: &[&str] = &["Request", "Response", "WebSocket", "BackgroundTasks", "HTTPConnection", "SecurityScopes", "Session", "AsyncSession"];

impl Index {
    /// An example of a request with `method` to a route. It reads the files of the handler and
    /// its models.
    pub fn example(&self, route: &Route, method: &str) -> Example {
        let mut sources = Sources::new(self);
        let at = route.handler_at.as_ref();
        let Some(file) = at.and_then(|l| sources.file(&l.path)) else { return Example::default() };
        let line = at.map_or(0, |l| l.line);
        match route.framework {
            Framework::FastApi => fastapi(&file, line, &route.path, &mut sources),
            Framework::Django => django(&file, line, route, method, &mut sources),
            Framework::Flask => flask(route),
        }
        .unwrap_or_default()
    }
}

/// The text a value has in a URL, a header or a form.
fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

/// A plain Python literal as a value.
fn literal(t: &str) -> Option<Value> {
    ts::expression(t, |n, s| match n.kind() {
        "true" => Some(Value::Bool(true)),
        "false" => Some(Value::Bool(false)),
        "none" => Some(Value::Null),
        "string" => ts::string_value(n, s).map(Value::from),
        _ => serde_json::from_str(&ts::text(n, s).replace('_', "")).ok().filter(Value::is_number),
    })
    .flatten()
}

fn sample(ty: &Type, file: &Rc<PyFile>, sources: &mut Sources, depth: usize) -> Value {
    match ty {
        Type::Int => 1.into(),
        Type::Float => 1.5.into(),
        Type::Decimal => "1.50".into(),
        Type::Bool => true.into(),
        Type::Str => "string".into(),
        Type::Date => "2026-01-31".into(),
        Type::DateTime => "2026-01-31T12:00:00Z".into(),
        Type::Time => "12:00:00".into(),
        Type::Duration => "PT1H".into(),
        Type::Uuid => "123e4567-e89b-42d3-a456-426614174000".into(),
        Type::Email => "user@example.com".into(),
        Type::Url => "https://example.com".into(),
        Type::Bytes => "string".into(),
        Type::Json => Value::Object(Map::new()),
        Type::Choice(v) => v.first().and_then(|v| literal(v)).unwrap_or(Value::Null),
        Type::List(t) => Value::Array(vec![sample(t, file, sources, depth + 1)]),
        Type::Dict(t) => Value::Object(Map::from_iter([("key".to_string(), sample(t, file, sources, depth + 1))])),
        Type::Class(c) => {
            let found = sources.class(file, c).filter(|_| depth < MAX_DEPTH);
            match found.and_then(|f| Some((f.file.clone(), model(&f, sources)?))) {
                Some((file, m)) => object(&m, &file, sources, depth + 1),
                None => Value::Object(Map::new()),
            }
        }
        Type::Other(_) => "string".into(),
    }
}

/// The body that makes an object of the model.
pub(crate) fn object(m: &Model, file: &Rc<PyFile>, sources: &mut Sources, depth: usize) -> Value {
    let mut out = Map::new();
    for f in m.fields.iter().filter(|f| !f.made) {
        let own = matches!(&f.ty, Type::Class(c) if *c == m.name) || matches!(&f.ty, Type::List(t) if **t == Type::Class(m.name.clone()));
        let v = match f.example.as_deref().or(f.default.as_deref()).and_then(literal) {
            Some(v) if !v.is_null() => v,
            _ if own && f.optional => Value::Null,
            _ if own => Value::Array(Vec::new()),
            _ => match (sample(&f.ty, file, sources, depth), f.max_length) {
                (Value::String(s), Some(n)) => s.chars().take(n as usize).collect::<String>().into(),
                (v, _) => v,
            },
        };
        out.insert(f.name.clone(), v);
    }
    Value::Object(out)
}

struct Param {
    name: String,
    annotation: String,
    default: Option<String>,
}

/// The function whose name is on a line, and its parameters.
fn params(file: &PyFile, line: usize) -> Option<Vec<Param>> {
    let tree = ts::parse(&file.src)?;
    let s = file.src.as_str();
    let mut out = None;
    ts::walk(tree.root_node(), &mut |n: Node| {
        if n.kind() != "function_definition" || n.child_by_field_name("name").is_none_or(|x| x.start_position().row != line) {
            return;
        }
        let Some(list) = n.child_by_field_name("parameters") else { return };
        let mut c = list.walk();
        let read = list.named_children(&mut c).filter_map(|p| {
            let name = p.child_by_field_name("name").or_else(|| p.named_child(0)).filter(|n| n.kind() == "identifier").unwrap_or(p);
            (name.kind() == "identifier").then(|| Param {
                name: ts::text(name, s).into(),
                annotation: p.child_by_field_name("type").map(|t| ts::text(t, s).to_string()).unwrap_or_default(),
                default: p.child_by_field_name("value").map(|v| ts::text(v, s).to_string()),
            })
        });
        out = Some(read.collect());
    });
    out
}

const MARKERS: &[&str] = &["Depends", "Security", "Path", "Query", "Header", "Cookie", "Body", "Form", "File"];

/// Where a parameter comes from: the call in its default or in `Annotated`.
fn marker(p: &Param) -> Option<(String, Args)> {
    let noted = if p.annotation.contains("Annotated") { parts(&p.annotation) } else { Vec::new() };
    let all = p.default.iter().cloned().chain(noted.into_iter().skip(1));
    all.filter_map(|t| call(&t)).find(|(n, _)| MARKERS.contains(&n.as_str()))
}

/// It has to be given: no default, or a marker without one (`Query()`, `Query(...)`).
fn is_needed(p: &Param) -> bool {
    let Some(d) = &p.default else { return true };
    match call(d).filter(|(n, _)| MARKERS.contains(&n.as_str())) {
        Some((_, args)) => match args.0.first().map(String::as_str).or_else(|| arg(&args, "default")) {
            Some(v) => v == "...",
            None => arg(&args, "default_factory").is_none(),
        },
        None => false,
    }
}

fn path_names(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = path;
    while let Some(i) = rest.find(['{', '<']) {
        let close = if rest[i..].starts_with('{') { '}' } else { '>' };
        let Some(j) = rest[i..].find(close) else { break };
        let inner = &rest[i + 1..i + j];
        out.push(if close == '}' { inner.split(':').next() } else { inner.rsplit(':').next() }.unwrap_or(inner).trim().to_string());
        rest = &rest[i + j + 1..];
    }
    out
}

fn fastapi(file: &Rc<PyFile>, line: usize, path: &str, sources: &mut Sources) -> Option<Example> {
    let mut e = Example::default();
    let in_path = path_names(path);
    let mut bodies: Vec<(String, Value)> = Vec::new();
    let mut embed = false;
    for p in params(file, line)? {
        let marker = marker(&p);
        let place = marker.as_ref().map(|(m, _)| m.as_str());
        if matches!(place, Some("Depends" | "Security")) {
            continue;
        }
        let (ty, optional) = type_of(&p.annotation, file, sources);
        let base = match &ty {
            Type::List(t) => (**t).clone(),
            t => t.clone(),
        };
        if in_path.contains(&p.name) {
            let v = p.default.as_deref().and_then(literal).filter(|v| !v.is_null()).unwrap_or_else(|| sample(&ty, file, sources, 0));
            e.path.push((p.name, text(&v)));
            continue;
        }
        if place.is_none() && matches!(&base, Type::Other(t) if GIVEN.contains(&t.rsplit('.').next().unwrap_or(t))) {
            continue;
        }
        let required = !optional && is_needed(&p);
        let is_file = matches!(&base, Type::Other(t) if t.ends_with("UploadFile")) || place == Some("File");
        let is_model = matches!(base, Type::Class(_) | Type::Dict(_)) && place.is_none();
        if is_file {
            e.form.push((p.name, String::new(), true));
        } else if place == Some("Form") {
            match sample(&ty, file, sources, 0) {
                Value::Object(m) => e.form.extend(m.into_iter().map(|(k, v)| (k, text(&v), false))),
                v => e.form.push((p.name, text(&v), false)),
            }
        } else if place == Some("Body") || is_model {
            embed |= marker.as_ref().is_some_and(|(_, t)| arg(t, "embed") == Some("True"));
            bodies.push((p.name.clone(), sample(&ty, file, sources, 0)));
        } else if !required {
            e.optional.push(p.name);
        } else {
            let v = match sample(&ty, file, sources, 0) {
                Value::Array(a) => a.first().map(text).unwrap_or_default(),
                v => text(&v),
            };
            match place {
                Some("Header") => e.headers.push((p.name.replace('_', "-"), v)),
                Some("Cookie") => e.headers.push(("Cookie".into(), format!("{}={v}", p.name))),
                _ => e.query.push((p.name, v)),
            }
        }
    }
    e.json = match bodies.len() {
        0 => None,
        1 if !embed => bodies.pop().map(|(_, v)| v),
        _ => Some(Value::Object(bodies.into_iter().collect())),
    };
    Some(e)
}

/// A path converter's example: `<int:pk>`, `<uuid:key>`.
fn converted(path: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for part in path.split('<').skip(1).filter_map(|p| p.split('>').next()) {
        // `(?P<year>[0-9]{4})` of a regular expression has no converter.
        let (kind, name) = part.split_once(':').unwrap_or(("", part));
        let v = match kind {
            "str" | "string" | "slug" | "path" => "string",
            "uuid" => "123e4567-e89b-42d3-a456-426614174000",
            "float" => "1.5",
            _ => "1",
        };
        out.push((name.trim().to_string(), v.to_string()));
    }
    out
}

fn flask(route: &Route) -> Option<Example> {
    Some(Example { path: converted(&route.path), ..Default::default() })
}

fn django(file: &Rc<PyFile>, line: usize, route: &Route, method: &str, sources: &mut Sources) -> Option<Example> {
    let mut e = Example { path: converted(&route.path), ..Default::default() };
    if !matches!(method, "POST" | "PUT" | "PATCH") {
        return Some(e);
    }
    // The view itself, or the class of an action.
    let name = file.classes.iter().filter(|c| c.at.0 <= line).max_by_key(|c| c.at.0).filter(|c| c.at.0 == line || c.defs.iter().any(|d| d.at.0 == line))?.name.clone();
    let view = sources.class(file, &name)?;
    let (family, _) = sources.family(&view);
    // `@action(serializer_class=...)` goes before that of the class.
    let action = view.class().defs.iter().find(|d| d.at.0 == line).and_then(|d| {
        d.decorators.iter().filter_map(|t| call(t)).find(|(n, _)| n == "action").and_then(|(_, args)| arg(&args, "serializer_class").map(str::to_string))
    });
    let of_class = || family.iter().find_map(|f| Some((f.file.clone(), f.class().value("serializer_class")?.to_string())));
    let (of, serializer) = action.map(|s| (view.file.clone(), s)).or_else(of_class)?;
    let found = sources.class(&of, &serializer)?;
    let m = model(&found, sources).filter(|m| m.kind == Kind::Serializer)?;
    e.json = Some(object(&m, &found.file, sources, 0));
    Some(e)
}
