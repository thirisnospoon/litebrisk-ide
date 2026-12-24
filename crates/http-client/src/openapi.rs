//! Requests made from an OpenAPI schema: Swagger 2.0, OpenAPI 3.0 and 3.1, JSON or YAML, from
//! a file or from a running server. Each operation becomes a request of a `.http` file with its
//! parameters as variables, an example body made from the schema, and its authorization as
//! variables the user fills in.
//!
//! A schema is untrusted: `$ref`s to other files are followed inside the project only, those of
//! a schema read from a server only to the same server, and a schema in a file never makes a
//! network request. Recursive schemas end where they repeat.
//!
//! The same schema as a page to read and try is in [`describe`], as a TypeScript client in [`ts`].

pub mod describe;
pub mod ts;

use crate::client::{Cancel, Prepared, Url, DEFAULT_CONNECT_TIMEOUT, DEFAULT_TIMEOUT};
use crate::encode::percent;
use serde_json::{Map, Value};
use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

const METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "head", "options", "trace"];
/// Where frameworks serve their schema, tried when an address without a path was given.
const WELL_KNOWN: &[&str] = &["/openapi.json", "/api/openapi.json", "/swagger.json", "/openapi.yaml", "/api/schema/", "/v3/api-docs", "/swagger/v1/swagger.json"];
/// The most files one schema may be spread over, and the largest of them.
const MAX_DOCS: usize = 300;
const MAX_FILE: u64 = 32 << 20;
/// Values in one example body: a schema that refers to everything stays readable.
const MAX_SAMPLE: usize = 3000;
const MAX_HOPS: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A file; other files are read inside `root` only.
    File { path: PathBuf, root: PathBuf },
    Url(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Operation {
    /// In capitals.
    pub method: String,
    pub path: String,
    /// The summary, or the operation id; may be empty.
    pub summary: String,
    /// The first tag; may be empty.
    pub tag: String,
    pub deprecated: bool,
}

/// One of the files a schema is made of.
struct Doc {
    at: Place,
    value: Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    File(PathBuf),
    Url(String),
}

pub struct Schema {
    docs: Vec<Doc>,
    operations: Vec<Operation>,
    /// `Petstore 1.0`.
    pub title: String,
    /// What could not be read; the rest works.
    pub notes: Vec<String>,
}

/// A value and the file it is in, which its `$ref`s are relative to.
#[derive(Clone, Copy)]
struct Node<'a> {
    doc: usize,
    v: &'a Value,
}

impl<'a> Node<'a> {
    fn get(self, key: &str) -> Option<Node<'a>> {
        self.v.get(key).map(|v| Node { doc: self.doc, v })
    }

    fn text(self, key: &str) -> &'a str {
        self.v.get(key).and_then(Value::as_str).unwrap_or("")
    }

    fn flag(self, key: &str) -> bool {
        self.v.get(key).and_then(Value::as_bool).unwrap_or(false)
    }

    fn items(self) -> impl Iterator<Item = Node<'a>> {
        self.v.as_array().into_iter().flatten().map(move |v| Node { doc: self.doc, v })
    }

    fn entries(self) -> impl Iterator<Item = (&'a str, Node<'a>)> {
        self.v.as_object().into_iter().flatten().map(move |(k, v)| (k.as_str(), Node { doc: self.doc, v }))
    }
}

/// The line (from 0) that says a JSON or YAML text is an OpenAPI schema: where its version is.
pub fn schema_line(text: &str) -> Option<usize> {
    text.lines().position(|l| {
        ["openapi", "swagger"].iter().any(|key| {
            let version = |rest: &str| rest.trim_start().strip_prefix(':').is_some_and(|v| v.trim_start().trim_start_matches(['"', '\'']).starts_with(['2', '3']));
            l.strip_prefix(key).is_some_and(version)
                || l.match_indices(key).any(|(i, _)| l[..i].ends_with(['"', '\'']) && l[i + key.len()..].strip_prefix(['"', '\'']).is_some_and(version))
        })
    })
}

fn parse(text: &str, name: &str, notes: &mut Vec<String>) -> Result<Value, String> {
    let text = text.trim_start_matches('\u{feff}');
    if text.trim_start().starts_with(['{', '[']) {
        if let Ok(v) = serde_json::from_str(text) {
            return Ok(v);
        }
        // Not JSON: it may still be YAML in its flow style.
        let json = serde_json::from_str::<Value>(text).map_err(|e| format!("{name}: {e}"));
        return match crate::yaml::parse(text) {
            Ok(p) if p.broken.is_none() => Ok(p.value),
            _ => json,
        };
    }
    let p = crate::yaml::parse(text).map_err(|e| format!("{name}: {e}"))?;
    if let Some(l) = p.broken {
        if p.value.is_null() {
            return Err(format!("{name}: line {} is not valid YAML", l + 1));
        }
        notes.push(format!("{name}: line {} is not valid YAML; what is around it may be missing", l + 1));
    }
    Ok(p.value)
}

fn get(url: &str, cancel: &Cancel) -> Result<(String, String), String> {
    let r = crate::send(
        &Prepared {
            method: "GET".into(),
            url: url.into(),
            headers: vec![("Accept".into(), "application/json, application/yaml;q=0.9, */*;q=0.5".into())],
            body: Vec::new(),
            follow_redirects: true,
            timeout: DEFAULT_TIMEOUT,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
        },
        cancel,
    )?;
    if !(200..300).contains(&r.status) {
        return Err(format!("{url} answered {} {}", r.status, r.reason).trim_end().to_string());
    }
    let at = r.redirects.last().cloned().unwrap_or_else(|| url.to_string());
    Ok((at, String::from_utf8_lossy(&r.body).into_owned()))
}

fn read_text(path: &Path, root: &Path) -> Result<(PathBuf, String), String> {
    let (real, bytes) = crate::read_inside(path, root, MAX_FILE)?;
    let text = String::from_utf8(bytes).map_err(|_| format!("{} is not UTF-8 text", path.display()))?;
    Ok((real, text))
}

/// `%7B` and `~1` of a JSON pointer.
fn unescape(s: &str) -> String {
    let mut bytes = Vec::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        bytes.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Every `$ref` of a value to another file, without its fragment.
fn outer_refs(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::Object(m) => {
            if let Some(r) = m.get("$ref").and_then(Value::as_str) {
                let file = r.split('#').next().unwrap_or("");
                if !file.is_empty() {
                    out.insert(file.to_string());
                }
            }
            m.values().for_each(|v| outer_refs(v, out));
        }
        Value::Array(a) => a.iter().for_each(|v| outer_refs(v, out)),
        _ => {}
    }
}

impl Place {
    /// Where `file` of a `$ref` in the document at this place is; an error when it may not be read.
    fn join(&self, file: &str) -> Result<Place, String> {
        match self {
            Place::File(_) if file.contains("://") || file.starts_with("//") => Err(format!("{file} is not on this computer and is not read")),
            Place::File(p) => Ok(Place::File(p.parent().unwrap_or(p).join(unescape(file)))),
            Place::Url(u) => {
                let from = Url::parse(u)?;
                let to = from.join(file);
                if Url::parse(&to)?.origin() != from.origin() {
                    return Err(format!("{file} is on another server and is not read"));
                }
                Ok(Place::Url(to))
            }
        }
    }
}

/// Read a schema and the files it refers to. For an address without a path the usual places
/// of a schema are tried too.
pub fn load(source: &Source, cancel: &Cancel) -> Result<Schema, String> {
    let mut notes = Vec::new();
    let (at, value) = match source {
        Source::File { path, root } => {
            let (real, text) = read_text(path, root)?;
            (Place::File(real), parse(&text, &file_name(path), &mut notes)?)
        }
        Source::Url(url) => {
            let (at, v) = from_server(url, cancel, &mut notes)?;
            (Place::Url(at), v)
        }
    };
    version(&value)?;
    let mut s = Schema { docs: Vec::new(), operations: Vec::new(), title: String::new(), notes };
    let mut queue = VecDeque::from([(at, value)]);
    let mut known: Vec<Place> = queue.iter().map(|(p, _)| p.clone()).collect();
    while let Some((at, value)) = queue.pop_front() {
        let mut refs = BTreeSet::new();
        outer_refs(&value, &mut refs);
        for r in refs {
            if cancel.is_cancelled() {
                return Err("Cancelled".into());
            }
            let read = at.join(&r).and_then(|to| {
                if known.contains(&to) {
                    return Ok(None);
                }
                if known.len() >= MAX_DOCS {
                    return Err(format!("{r}: the schema is spread over more than {MAX_DOCS} files"));
                }
                let (to, text) = match (&to, source) {
                    (Place::File(p), Source::File { root, .. }) => {
                        let (real, text) = read_text(p, root)?;
                        (Place::File(real), text)
                    }
                    (Place::Url(u), _) => {
                        let (landed, text) = get(u, cancel)?;
                        // A redirect must not lead to another server either.
                        at.join(&landed)?;
                        (Place::Url(u.clone()), text)
                    }
                    (Place::File(_), Source::Url(_)) => return Ok(None),
                };
                if known.contains(&to) {
                    return Ok(None);
                }
                Ok(Some((to, parse(&text, &r, &mut s.notes)?)))
            });
            match read {
                Ok(Some(doc)) => {
                    known.push(doc.0.clone());
                    queue.push_back(doc);
                }
                Ok(None) => {}
                Err(e) if cancel.is_cancelled() => return Err(e),
                Err(e) => s.notes.push(e),
            }
        }
        s.docs.push(Doc { at, value });
    }
    s.find_operations();
    if s.operations.is_empty() {
        return Err("The schema has no operations: its `paths` are empty".into());
    }
    Ok(s)
}

fn from_server(url: &str, cancel: &Cancel, notes: &mut Vec<String>) -> Result<(String, Value), String> {
    let base = Url::parse(url)?;
    let first = get(url, cancel).and_then(|(at, text)| {
        let v = parse(&text, &at, notes)?;
        version(&v)?;
        Ok((at, v))
    });
    if first.is_ok() || base.target != "/" || cancel.is_cancelled() {
        return first;
    }
    notes.clear();
    for p in WELL_KNOWN {
        let Ok((at, text)) = get(&format!("{}{p}", base.origin()), cancel) else {
            if cancel.is_cancelled() {
                return Err("Cancelled".into());
            }
            continue;
        };
        if let Some(v) = parse(&text, &at, notes).ok().filter(|v| version(v).is_ok()) {
            return Ok((at, v));
        }
        notes.clear();
    }
    // A server that does not answer at all says more than "no schema".
    let e = first.err().filter(|e| !e.contains(" answered ")).filter(|_| get(&base.origin(), cancel).is_err());
    Err(e.unwrap_or_else(|| format!("No OpenAPI schema at {url} or its usual places ({}): give its full address", WELL_KNOWN.join(", "))))
}

/// Is it a schema this can read? 2 or 3.
fn version(v: &Value) -> Result<(), String> {
    let of = |k: &str| match v.get(k) {
        Some(Value::String(s)) => Some(s.clone()),
        Some(v @ Value::Number(_)) => Some(v.to_string()),
        _ => None,
    };
    match of("openapi").or_else(|| of("swagger")) {
        Some(ver) if ver.starts_with("3.") || ver == "3" || ver.starts_with("2.") || ver == "2" => Ok(()),
        Some(ver) => Err(format!("OpenAPI {ver} is not supported (2.0, 3.0 and 3.1 are)")),
        None => Err("Not an OpenAPI schema: it has no `openapi` or `swagger` version".into()),
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// One line without control characters: text of a schema must not add lines to the file.
pub(crate) fn one_line(s: &str) -> String {
    s.split(|c: char| c.is_control() || c.is_whitespace()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// A name the `.http` format accepts.
fn var_name(s: &str) -> String {
    let n: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    let n = n.trim_matches('_');
    if n.is_empty() {
        "value".into()
    } else {
        n.to_string()
    }
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        // An array parameter with one value is that value in every style.
        Value::Array(a) => a.iter().map(scalar).collect::<Vec<_>>().join(","),
        v => v.to_string(),
    }
}

/// A value inside a URL: only what would end or split it is encoded, so it stays readable.
pub(crate) fn url_value(s: &str) -> String {
    let mut out = String::new();
    for c in one_line(s).chars() {
        match c {
            ' ' | '"' | '#' | '%' | '&' | '+' | '<' | '>' | '?' | '=' | '/' | '\\' => out.push_str(&percent(&c.to_string())),
            c => out.push(c),
        }
    }
    out
}

/// Body text whose lines cannot be taken for the format's own.
fn plain_body(s: &str) -> String {
    let own = |l: &str| ["###", "< ", "<@", "<>", "> ", ">>"].iter().any(|p| l.starts_with(p));
    s.lines().map(|l| if own(l) { format!(" {l}") } else { l.to_string() }).collect::<Vec<_>>().join("\n")
}

impl Schema {
    pub fn operations(&self) -> &[Operation] {
        &self.operations
    }

    fn root(&self) -> Node<'_> {
        Node { doc: 0, v: &self.docs[0].value }
    }

    /// The target of a `$ref` in document `doc`.
    fn target(&self, doc: usize, r: &str) -> Option<Node<'_>> {
        let (file, pointer) = r.split_once('#').unwrap_or((r, ""));
        let doc = if file.is_empty() {
            doc
        } else {
            let to = self.docs[doc].at.join(file).ok()?;
            let to = match to {
                Place::File(p) => Place::File(p.canonicalize().ok()?),
                url => url,
            };
            self.docs.iter().position(|d| d.at == to)?
        };
        let v = &self.docs[doc].value;
        Some(Node { doc, v: if pointer.is_empty() { v } else { v.pointer(&unescape(pointer))? } })
    }

    /// `n` itself, or what its `$ref` chain ends at; None when that is missing or goes round.
    fn deref<'a>(&'a self, mut n: Node<'a>) -> Option<Node<'a>> {
        for _ in 0..MAX_HOPS {
            match n.v.get("$ref").and_then(Value::as_str) {
                Some(r) => n = self.target(n.doc, r)?,
                None => return Some(n),
            }
        }
        None
    }

    fn child<'a>(&'a self, n: Node<'a>, key: &str) -> Option<Node<'a>> {
        self.deref(n.get(key)?)
    }

    fn find_operations(&mut self) {
        let mut found = Vec::new();
        let mut missing = BTreeSet::new();
        let info = self.root().get("info");
        let title = info.map_or(String::new(), |i| one_line(&format!("{} {}", i.text("title"), i.text("version"))));
        for (path, item) in self.paths() {
            for m in METHODS {
                let Some(op) = item.get(m).and_then(|o| self.deref(o)).filter(|o| o.v.is_object()) else { continue };
                let summary = [op.text("summary"), op.text("operationId")].into_iter().find(|s| !s.trim().is_empty()).unwrap_or("");
                found.push(Operation {
                    method: m.to_ascii_uppercase(),
                    path: one_line(path),
                    summary: one_line(summary),
                    tag: op.get("tags").and_then(|t| t.items().next()).and_then(|t| t.v.as_str()).map(one_line).unwrap_or_default(),
                    deprecated: op.flag("deprecated"),
                });
            }
        }
        for (i, d) in self.docs.iter().enumerate() {
            self.missing_refs(Node { doc: i, v: &d.value }, &mut missing);
        }
        if !missing.is_empty() {
            let more = missing.len().saturating_sub(5);
            let list = missing.into_iter().take(5).collect::<Vec<_>>().join(", ");
            let more = if more > 0 { format!(" and {more} more") } else { String::new() };
            self.notes.push(format!("The schema refers to what it does not have: {list}{more}"));
        }
        self.operations = found;
        self.title = title;
    }

    fn missing_refs(&self, n: Node, out: &mut BTreeSet<String>) {
        if let Some(r) = n.v.get("$ref").and_then(Value::as_str) {
            if self.target(n.doc, r).is_none() {
                out.insert(one_line(r));
            }
        }
        n.items().for_each(|c| self.missing_refs(c, out));
        n.entries().for_each(|(_, c)| self.missing_refs(c, out));
    }

    fn paths(&self) -> impl Iterator<Item = (&str, Node<'_>)> {
        self.child(self.root(), "paths")
            .into_iter()
            .flat_map(|p| p.entries())
            .filter(|(path, _)| path.starts_with('/'))
            .filter_map(|(path, item)| Some((path, self.deref(item)?)))
    }

    /// The path item and the operation of `operations[ix]`.
    fn operation(&self, op: &Operation) -> Option<(&str, Node<'_>, Node<'_>)> {
        let (path, item) = self.paths().find(|(p, _)| one_line(p) == op.path)?;
        Some((path, item, self.child(item, &op.method.to_ascii_lowercase())?))
    }

    /// The first server of a list, its variables at their defaults.
    fn server(&self, n: Node) -> Option<String> {
        let s = n.get("servers")?.items().next()?;
        let mut url = s.text("url").to_string();
        for (name, v) in s.get("variables").into_iter().flat_map(|v| v.entries()) {
            url = url.replace(&format!("{{{name}}}"), v.text("default"));
        }
        Some(self.absolute(&one_line(&url)))
    }

    /// An address of the schema against where it was read from.
    fn absolute(&self, url: &str) -> String {
        let url = if url.contains("://") {
            url.to_string()
        } else {
            match &self.docs[0].at {
                Place::Url(at) => Url::parse(at).map_or_else(|_| url.to_string(), |u| u.join(if url.is_empty() { "/" } else { url })),
                Place::File(_) => format!("http://127.0.0.1:8000{}{url}", if url.is_empty() || url.starts_with('/') { "" } else { "/" }),
            }
        };
        url.trim_end_matches('/').to_string()
    }

    /// Where the requests go: the first server of the schema, else where it was read from.
    pub fn base_url(&self) -> String {
        let root = self.root();
        if let Some(s) = self.server(root) {
            return s;
        }
        let host = root.text("host");
        let base = root.text("basePath");
        if host.is_empty() {
            return self.absolute(&one_line(base));
        }
        let schemes: Vec<&str> = root.get("schemes").into_iter().flat_map(|s| s.items()).filter_map(|s| s.v.as_str()).collect();
        let scheme = if schemes.is_empty() || schemes.contains(&"http") && !schemes.contains(&"https") { "http" } else { "https" };
        self.absolute(&one_line(&format!("{scheme}://{host}{base}")))
    }

    /// The text of a `.http` file with the operations numbered `chosen`, sending to `base`.
    pub fn requests(&self, chosen: &[usize], base: &str) -> String {
        let mut secrets = BTreeSet::new();
        let texts: Vec<String> = chosen.iter().filter_map(|&i| self.request(self.operations.get(i)?, None, &mut secrets)).collect();
        self.file(&texts, &secrets, base)
    }

    /// The text of a `.http` file with the one operation `ix` and the values of `fill`, and the
    /// names of its secrets, which an environment has to have.
    pub fn request_with(&self, ix: usize, base: &str, fill: &Fill) -> Option<(String, Vec<String>)> {
        let mut secrets = BTreeSet::new();
        let text = self.request(self.operations.get(ix)?, Some(fill), &mut secrets)?;
        Some((self.file(&[text], &secrets, base), secrets.into_iter().collect()))
    }

    fn file(&self, texts: &[String], secrets: &BTreeSet<String>, base: &str) -> String {
        let mut out = String::new();
        if !self.title.is_empty() {
            out.push_str(&format!("# {}\n", self.title));
        }
        if !secrets.is_empty() {
            let list = secrets.iter().map(|s| format!("{{{{{s}}}}}")).collect::<Vec<_>>().join(", ");
            out.push_str(&format!("# {list}: set in an environment of {} (do not commit it)\n", crate::vars::PRIVATE_ENV_FILE));
        }
        out.push_str(&format!("@baseUrl = {}\n\n", one_line(base)));
        out.push_str(&texts.join("\n"));
        out
    }

    /// The parameters of an operation. Its own replace those of its path with the same name and
    /// place.
    fn params<'a>(&'a self, item: Node<'a>, op: Node<'a>) -> Vec<Node<'a>> {
        let mut params: Vec<Node> = Vec::new();
        for list in [item.get("parameters"), op.get("parameters")].into_iter().flatten() {
            for p in list.items().filter_map(|p| self.deref(p)) {
                params.retain(|q| (q.text("name"), q.text("in")) != (p.text("name"), p.text("in")));
                params.push(p);
            }
        }
        params
    }

    /// The bodies an operation takes, the one a request is made with first.
    fn bodies<'a>(&'a self, op: Node<'a>, params: &[Node<'a>]) -> Vec<Body<'a>> {
        if let Some(content) = self.child(op, "requestBody").and_then(|b| b.get("content")) {
            let rank = |t: &str| match t {
                t if t.contains("json") => 0,
                "application/x-www-form-urlencoded" => 1,
                "multipart/form-data" => 2,
                _ => 3,
            };
            let mut all: Vec<Body> = content.entries().map(|(t, c)| Body { media: one_line(t), schema: c.get("schema"), content: Some(c), form: Vec::new() }).collect();
            all.sort_by_key(|b| rank(&b.media));
            return all;
        }
        let schema = params.iter().find(|p| p.text("in") == "body").and_then(|p| p.get("schema"));
        let form: Vec<Node> = params.iter().filter(|p| p.text("in") == "formData").copied().collect();
        if schema.is_none() && form.is_empty() {
            return Vec::new();
        }
        let consumes = op.get("consumes").or_else(|| self.root().get("consumes"));
        let types: Vec<&str> = consumes.into_iter().flat_map(|c| c.items()).filter_map(|t| t.v.as_str()).collect();
        let media = if schema.is_some() {
            types.iter().find(|t| t.contains("json")).or(types.first()).copied().unwrap_or("application/json")
        } else if form.iter().any(|p| p.text("type") == "file") || types.first() == Some(&"multipart/form-data") {
            "multipart/form-data"
        } else {
            "application/x-www-form-urlencoded"
        };
        vec![Body { media: one_line(media), schema, content: None, form }]
    }

    /// Fills the body of a request with an example.
    fn put_body(&self, r: &mut Request, b: &Body) {
        if b.form.is_empty() {
            return self.body(r, &b.media, b.schema, b.content.and_then(|c| self.example(c)));
        }
        let fields = b.form.iter().map(|p| (one_line(p.text("name")), self.param_sample(*p).0, p.text("type") == "file"));
        if b.media == "multipart/form-data" {
            r.multipart(fields);
        } else {
            r.urlencoded(fields.map(|(k, v, _)| (k, v)));
        }
    }

    /// Several values of a query parameter are sent as `a=1&a=2`, not as `a=1,2`.
    fn repeats(&self, p: Node) -> bool {
        match p.v.get("explode").and_then(Value::as_bool) {
            Some(e) => e,
            None if p.v.get("schema").is_none() && p.v.get("content").is_none() => p.text("collectionFormat") == "multi",
            None => matches!(p.text("style"), "" | "form"),
        }
    }

    /// The type of a parameter, without `null`.
    fn param_type(&self, p: Node) -> String {
        let s = self.deref(p.get("schema").unwrap_or(p)).map(|s| self.present(s));
        s.map(|s| self.type_of(s)).unwrap_or_default().to_string()
    }

    /// The text of a form field as a value of the parameter.
    fn typed_text(&self, p: Node, text: &str) -> Value {
        let given = serde_json::from_str::<Value>(text).ok();
        match self.param_type(p).as_str() {
            "array" => given.filter(Value::is_array).unwrap_or_else(|| text.split(',').map(|t| Value::from(t.trim())).collect()),
            "object" => given.filter(Value::is_object).unwrap_or_else(|| Value::from(text)),
            _ => Value::from(text),
        }
    }

    fn request(&self, o: &Operation, fill: Option<&Fill>, secrets: &mut BTreeSet<String>) -> Option<String> {
        let (path, item, op) = self.operation(o)?;
        let mut r = Request::default();
        let params = self.params(item, op);
        r.vars.extend(["baseUrl", "token", "username", "password"].map(|n| (n.to_string(), None)));
        if fill.is_none_or(|f| f.authorize) {
            self.authorize(op, &mut r, secrets);
        }
        let mut url_path = one_line(path);
        let filled = |p: Node, name: &str| {
            let given = |f: &Fill| f.params.iter().find(|(place, n, _)| place == p.text("in") && n == name).map(|(.., v)| v.trim().to_string());
            fill.map(|f| given(f).filter(|v| !v.is_empty()))
        };
        for &p in &params {
            let name = one_line(p.text("name"));
            match p.text("in") {
                "path" => {
                    let value = filled(p, &name).flatten().unwrap_or_else(|| scalar(&self.param_sample(p).0));
                    let var = r.var("path", &name, &url_value(&value));
                    url_path = url_path.replace(&format!("{{{name}}}"), &format!("{{{{{var}}}}}"));
                }
                place @ ("query" | "header" | "cookie") => {
                    if place == "header" && ["accept", "content-type", "authorization"].iter().any(|h| name.eq_ignore_ascii_case(h)) {
                        continue;
                    }
                    let (value, chosen) = match filled(p, &name) {
                        Some(Some(text)) => (self.typed_text(p, &text), true),
                        Some(None) => (Value::Null, false),
                        None => self.param_sample(p),
                    };
                    if !chosen && (fill.is_some() || !p.flag("required")) {
                        r.optional.push(name);
                        continue;
                    }
                    let pairs = match value {
                        Value::Array(a) if a.len() > 1 && place == "query" && self.repeats(p) => a.into_iter().map(|v| (name.clone(), v)).collect(),
                        Value::Object(m) if p.text("style") == "deepObject" => m.into_iter().map(|(k, v)| (format!("{name}[{k}]"), v)).collect(),
                        Value::Object(m) => m.into_iter().collect(),
                        v => vec![(name, v)],
                    };
                    for (name, v) in pairs {
                        let text = scalar(&v);
                        let var = r.var(place, &name, &if place == "query" { url_value(&text) } else { one_line(&text) });
                        let value = format!("{{{{{var}}}}}");
                        match place {
                            "query" => r.query.push((name, value)),
                            "header" => r.headers.push((name, value)),
                            _ => r.cookies.push((name, value)),
                        }
                    }
                }
                _ => {}
            }
        }
        // A parameter the path names and the schema forgot.
        while let Some((before, rest)) = split_param(&url_path) {
            let (name, after) = rest;
            let var = r.var("path", &name, "1");
            url_path = format!("{before}{{{{{var}}}}}{after}");
        }
        if let Some(t) = self.accept(op) {
            r.headers.push(("Accept".into(), t));
        }
        let bodies = self.bodies(op, &params);
        match fill.map(|f| f.body.as_ref()) {
            None => {
                if let Some(b) = bodies.first() {
                    self.put_body(&mut r, b);
                }
            }
            Some(Some((media, text))) => {
                let raw = media == "multipart/form-data" || bodies.iter().any(|b| b.media == *media && self.is_file_body(b));
                match bodies.iter().find(|b| b.media == *media) {
                    // It knows the boundary and the type a `*/*` is sent as.
                    Some(b) => self.put_body(&mut r, b),
                    None => r.body = Some((one_line(media), String::new())),
                }
                if let Some((_, t)) = &mut r.body {
                    *t = if raw { text.replace("\r\n", "\n") } else { plain_body(text) };
                }
            }
            Some(None) => {}
        }
        let server = [op, item].into_iter().find_map(|n| self.server(n));
        let what = if o.summary.is_empty() { format!("{} {}", o.method, o.path) } else { o.summary.clone() };
        let title = format!("{what}{}", if o.deprecated { " (deprecated)" } else { "" });
        Some(r.write(&title, &o.method, &format!("{}{url_path}", server.as_deref().unwrap_or("{{baseUrl}}"))))
    }

    /// What the operation needs to be let in: the first of its alternatives.
    fn authorize(&self, op: Node, r: &mut Request, secrets: &mut BTreeSet<String>) {
        let Some(first) = op.get("security").or_else(|| self.root().get("security")).and_then(|s| s.items().next()) else { return };
        let schemes = self.child(self.root(), "securityDefinitions").or_else(|| self.child(self.child(self.root(), "components")?, "securitySchemes"));
        for (name, _) in first.entries() {
            let Some(s) = schemes.and_then(|s| self.child(s, name)) else { continue };
            let mut secret = |n: &str| {
                secrets.insert(n.to_string());
                format!("{{{{{n}}}}}")
            };
            let scheme = s.text("scheme");
            match s.text("type") {
                "basic" => r.headers.push(("Authorization".into(), format!("Basic {} {}", secret("username"), secret("password")))),
                "http" if scheme.eq_ignore_ascii_case("basic") => {
                    r.headers.push(("Authorization".into(), format!("Basic {} {}", secret("username"), secret("password"))));
                }
                "http" if !scheme.is_empty() && !scheme.eq_ignore_ascii_case("bearer") => {
                    r.headers.push(("Authorization".into(), format!("{} {}", one_line(scheme), secret("token"))));
                }
                "http" | "oauth2" | "openIdConnect" => r.headers.push(("Authorization".into(), format!("Bearer {}", secret("token")))),
                "apiKey" => {
                    let var = var_name(name);
                    r.vars.push((var.clone(), None));
                    let pair = (one_line(s.text("name")), secret(&var));
                    match s.text("in") {
                        "query" => r.query.push(pair),
                        "cookie" => r.cookies.push(pair),
                        _ => r.headers.push(pair),
                    }
                }
                _ => {}
            }
        }
    }

    /// The type of a successful answer, JSON when there is a choice.
    fn accept(&self, op: Node) -> Option<String> {
        let responses = op.get("responses")?;
        let ok = responses.entries().find(|(k, _)| k.starts_with('2')).and_then(|(_, r)| self.deref(r));
        let mut types: Vec<&str> = ok.and_then(|r| r.get("content")).into_iter().flat_map(|c| c.entries()).map(|(k, _)| k).collect();
        if types.is_empty() {
            let produces = op.get("produces").or_else(|| self.root().get("produces"));
            types = produces.into_iter().flat_map(|p| p.items()).filter_map(|t| t.v.as_str()).collect();
        }
        types.iter().find(|t| t.contains("json")).or(types.first()).map(|t| one_line(t))
    }

    /// A parameter's example value, and whether the schema gives one (not made up here).
    fn param_sample(&self, p: Node) -> (Value, bool) {
        if let Some(v) = self.example(p) {
            return (v, true);
        }
        let content = p.get("content").and_then(|c| c.entries().next()).map(|(_, c)| c);
        // Swagger 2.0 has the type in the parameter itself.
        let schema = p.get("schema").or_else(|| content.and_then(|c| c.get("schema"))).unwrap_or(p);
        let given = self.deref(schema).is_some_and(|s| ["example", "examples", "default", "const"].iter().any(|k| s.v.get(k).is_some_and(|v| !v.is_null())));
        (self.sample(schema).unwrap_or(Value::Null), given)
    }

    /// `example`, or the first of `examples`, of a parameter or a media type.
    fn example(&self, n: Node) -> Option<Value> {
        if let Some(v) = n.v.get("example") {
            return Some(v.clone());
        }
        let first = n.get("examples")?.entries().next()?.1;
        self.deref(first)?.v.get("value").cloned()
    }

    fn body(&self, r: &mut Request, media: &str, schema: Option<Node>, example: Option<Value>) {
        let value = example.or_else(|| self.sample(schema?));
        match media {
            "application/x-www-form-urlencoded" => match value {
                Some(Value::Object(m)) => r.urlencoded(m),
                v => r.urlencoded(v.map(|v| ("value".to_string(), v))),
            },
            "multipart/form-data" => {
                let props = schema.and_then(|s| self.deref(s)).and_then(|s| s.get("properties"));
                let is_file = |k: &str| {
                    let p = props.and_then(|p| self.child(p, k));
                    let p = p.and_then(|p| if p.text("type") == "array" { self.child(p, "items") } else { Some(p) });
                    p.is_some_and(|p| p.text("format") == "binary" || !p.text("contentMediaType").is_empty())
                };
                let m = if let Some(Value::Object(m)) = value { m } else { Map::new() };
                r.multipart(m.into_iter().map(|(k, v)| {
                    let file = is_file(&k);
                    (k, v, file)
                }));
            }
            m if m.contains("json") || m == "*/*" => {
                let v = value.unwrap_or_else(|| Value::Object(Map::new()));
                let media = if m == "*/*" { "application/json" } else { m };
                r.body = Some((media.into(), serde_json::to_string_pretty(&v).unwrap_or_default()));
            }
            m if m.ends_with("/xml") || m.ends_with("+xml") => {
                let text = match value {
                    Some(Value::String(s)) => s,
                    v => {
                        let named = schema.and_then(|s| {
                            let own = self.deref(s)?.get("xml").map_or("", |x| x.text("name"));
                            Some(if own.is_empty() { s.text("$ref").rsplit('/').next().unwrap_or("").to_string() } else { own.to_string() })
                        });
                        let mut out = String::from("<?xml version=\"1.0\"?>");
                        xml(&mut out, &named.filter(|n| !n.is_empty()).unwrap_or_else(|| "root".into()), &v.unwrap_or(Value::Null), 0);
                        out
                    }
                };
                r.body = Some((m.into(), plain_body(&text)));
            }
            m if m.starts_with("text/") => r.body = Some((m.into(), plain_body(&value.as_ref().map(scalar).unwrap_or_default()))),
            m => {
                let m = if m.contains('*') { "application/octet-stream" } else { m };
                r.body = Some((m.into(), "< ./file.bin".into()));
            }
        }
    }

    /// A value the schema `n` allows; None when only its own repetition would do.
    fn sample(&self, n: Node) -> Option<Value> {
        self.make(n, &mut Making::default())
    }

    fn make(&self, n: Node, making: &mut Making) -> Option<Value> {
        making.made += 1;
        if making.made > MAX_SAMPLE {
            return None;
        }
        // In 3.1 words may stand next to `$ref`.
        if let Some(v) = n.v.get("$ref").and_then(|_| n.v.get("example").or_else(|| n.v.get("default"))) {
            return Some(v.clone());
        }
        let n = self.deref(n)?;
        let id: *const Value = n.v;
        if making.inside.contains(&id) || making.inside.len() > MAX_HOPS {
            return None;
        }
        making.inside.push(id);
        let v = self.make_plain(n, making);
        making.inside.pop();
        v
    }

    fn make_plain(&self, n: Node, making: &mut Making) -> Option<Value> {
        let first = |k: &str| n.v.get(k).and_then(Value::as_array).and_then(|a| a.first());
        let given = n.v.get("example").or_else(|| first("examples")).or_else(|| n.v.get("default").filter(|v| !v.is_null()));
        if let Some(v) = given.or_else(|| n.v.get("const")).or_else(|| first("enum")) {
            return Some(v.clone());
        }
        if let Some(all) = n.get("allOf") {
            let mut merged = Map::new();
            let mut other = None;
            for part in all.items() {
                match self.make(part, making) {
                    Some(Value::Object(m)) => merged.extend(m),
                    Some(v) => other = other.or(Some(v)),
                    None => {}
                }
            }
            if let Some(Value::Object(m)) = n.get("properties").and_then(|_| self.typed(n, "object", making)) {
                merged.extend(m);
            }
            return if merged.is_empty() { other.or(Some(Value::Object(merged))) } else { Some(Value::Object(merged)) };
        }
        if let Some(any) = n.get("oneOf").or_else(|| n.get("anyOf")) {
            let mut v = any.items().filter(|o| o.text("type") != "null").find_map(|o| self.make(o, making));
            if let (Some(Value::Object(m)), Some(Value::Object(own))) = (&mut v, n.get("properties").and_then(|_| self.typed(n, "object", making))) {
                m.extend(own);
            }
            return v;
        }
        self.typed(n, self.type_of(n), making)
    }

    /// The one schema of `anyOf` or `oneOf` next to `null`, which is how 3.1 says "may be null".
    fn present<'a>(&'a self, n: Node<'a>) -> Node<'a> {
        let mut some = n.get("anyOf").or_else(|| n.get("oneOf")).into_iter().flat_map(|a| a.items()).filter(|o| o.text("type") != "null");
        match (some.next(), some.next()) {
            (Some(one), None) => self.deref(one).unwrap_or(n),
            _ => n,
        }
    }

    /// The type of a schema, without `null`; empty when it does not say.
    fn type_of<'a>(&self, n: Node<'a>) -> &'a str {
        match n.v.get("type") {
            Some(Value::String(t)) => t.as_str(),
            Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).find(|t| *t != "null").unwrap_or("null"),
            _ if n.v.get("properties").is_some() || n.v.get("additionalProperties").is_some() => "object",
            _ if n.v.get("items").is_some() => "array",
            _ => "",
        }
    }

    /// The body is sent from a file: neither text nor a form.
    fn is_file_body(&self, b: &Body) -> bool {
        let mut r = Request::default();
        self.put_body(&mut r, b);
        r.body.is_some_and(|(_, t)| t.starts_with("< "))
    }

    fn typed(&self, n: Node, ty: &str, making: &mut Making) -> Option<Value> {
        let count = |k: &str| n.v.get(k).and_then(Value::as_u64).map(|c| c as usize);
        Some(match ty {
            "object" => {
                let hidden = if making.answer { "writeOnly" } else { "readOnly" };
                let mut m = Map::new();
                for (k, p) in n.get("properties").into_iter().flat_map(|p| p.entries()) {
                    if p.flag(hidden) || self.deref(p).is_some_and(|p| p.flag(hidden)) {
                        continue;
                    }
                    if let Some(v) = self.make(p, making) {
                        m.insert(k.to_string(), v);
                    }
                }
                if let Some(more) = n.get("additionalProperties").filter(|a| a.v.is_object() && m.is_empty()) {
                    if let Some(v) = self.make(more, making) {
                        m.insert("key".into(), v);
                    }
                }
                Value::Object(m)
            }
            "array" => {
                let items = n.get("items").or_else(|| n.get("prefixItems"));
                let mut v = Vec::new();
                match items {
                    Some(i) if i.v.is_array() => v.extend(i.items().filter_map(|i| self.make(i, making))),
                    Some(i) => v.extend(self.make(i, making)),
                    None => {}
                }
                if let Some(one) = v.first().cloned().filter(|_| v.len() == 1) {
                    v.resize(count("minItems").unwrap_or(1).clamp(1, 10), one);
                }
                Value::Array(v)
            }
            "integer" | "number" => number(n, ty == "integer"),
            "boolean" => Value::Bool(true),
            "null" => Value::Null,
            "string" | "file" => {
                let s = match n.text("format") {
                    "date" => "2026-01-31",
                    "date-time" => "2026-01-31T12:00:00Z",
                    "time" => "12:00:00Z",
                    "duration" => "PT1H",
                    "uuid" => "123e4567-e89b-42d3-a456-426614174000",
                    "email" | "idn-email" => "user@example.com",
                    "uri" | "url" | "uri-reference" | "iri" => "https://example.com",
                    "hostname" => "example.com",
                    "ipv4" => "127.0.0.1",
                    "ipv6" => "::1",
                    "byte" => "c3RyaW5n",
                    "binary" => "",
                    _ => {
                        let min = count("minLength").unwrap_or(0).min(1000);
                        let max = count("maxLength").unwrap_or(usize::MAX);
                        let s: String = "string".chars().cycle().take(min.max("string".len()).min(max.max(min))).collect();
                        return Some(Value::String(s));
                    }
                };
                Value::String(s.into())
            }
            _ => Value::Object(Map::new()),
        })
    }
}

/// The number nearest to 1 within the schema's limits (exclusive ones are a flag of `minimum`
/// before 3.1 and a number since).
fn number(n: Node, whole: bool) -> Value {
    let f = |k: &str| n.v.get(k).and_then(Value::as_f64);
    let step = f("multipleOf").filter(|s| *s > 0.0);
    let nudge = step.unwrap_or(1.0);
    let min = match (f("minimum"), f("exclusiveMinimum")) {
        (_, Some(x)) => Some(x + nudge),
        (Some(m), None) if n.flag("exclusiveMinimum") => Some(m + nudge),
        (m, None) => m,
    };
    let max = match (f("maximum"), f("exclusiveMaximum")) {
        (_, Some(x)) => Some(x - nudge),
        (Some(m), None) if n.flag("exclusiveMaximum") => Some(m - nudge),
        (m, None) => m,
    };
    let mut v = step.unwrap_or(1.0);
    if let Some(m) = max {
        v = v.min(m);
    }
    if let Some(m) = min {
        v = v.max(m);
    }
    if let Some(s) = step {
        v = (v / s).ceil() * s;
    }
    if whole || v.fract() == 0.0 {
        Value::from(v as i64)
    } else {
        Value::from(v)
    }
}

/// The first `{name}` of a path that is not a `{{variable}}` yet: before, (name, after).
fn split_param(path: &str) -> Option<(String, (String, String))> {
    let mut from = 0;
    while let Some(i) = path[from..].find('{').map(|i| i + from) {
        if path[i..].starts_with("{{") {
            from = i + path[i..].find("}}")? + 2;
            continue;
        }
        let end = i + path[i..].find('}')?;
        return Some((path[..i].to_string(), (path[i + 1..end].to_string(), path[end + 1..].to_string())));
    }
    None
}

/// `value` as elements named `name`, each on its own line.
fn xml(out: &mut String, name: &str, value: &Value, depth: usize) {
    let name = var_name(name);
    let pad = "  ".repeat(depth);
    match value {
        Value::Object(m) if !m.is_empty() => {
            out.push_str(&format!("\n{pad}<{name}>"));
            m.iter().for_each(|(k, v)| xml(out, k, v, depth + 1));
            out.push_str(&format!("\n{pad}</{name}>"));
        }
        Value::Array(a) => a.iter().for_each(|v| xml(out, &name, v, depth)),
        v => {
            let text = if v.is_object() { String::new() } else { scalar(v) };
            let text = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
            out.push_str(&format!("\n{pad}<{name}>{text}</{name}>"));
        }
    }
}

/// The state of an example being made.
#[derive(Default)]
struct Making {
    /// The schemas around the value, to end where one repeats.
    inside: Vec<*const Value>,
    /// Values made so far.
    made: usize,
    /// For an answer; else for a request.
    answer: bool,
}

/// What was filled in for one request.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fill {
    /// Place, name and value. A parameter without a value is left out; in a path it gets an
    /// example.
    pub params: Vec<(String, String, String)>,
    /// The media type and the text, as a `.http` file has it.
    pub body: Option<(String, String)>,
    /// Send what the operation needs to be let in.
    pub authorize: bool,
}

/// A body an operation takes.
struct Body<'a> {
    media: String,
    schema: Option<Node<'a>>,
    /// The media type object, which has the examples.
    content: Option<Node<'a>>,
    /// The `formData` parameters of Swagger 2.0.
    form: Vec<Node<'a>>,
}

/// The parts of a request being made.
#[derive(Default)]
pub(crate) struct Request {
    /// Names used, with the value of those the request sets itself.
    vars: Vec<(String, Option<String>)>,
    pub query: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    cookies: Vec<(String, String)>,
    /// Parameters left out.
    pub optional: Vec<String>,
    /// Content type and text.
    pub body: Option<(String, String)>,
}

impl Request {
    /// A variable for a parameter; its name says the place when it is taken.
    pub fn var(&mut self, place: &str, name: &str, value: &str) -> String {
        let mut n = var_name(name);
        while self.vars.iter().any(|(v, _)| *v == n) {
            n = format!("{place}_{n}");
        }
        self.vars.push((n.clone(), Some(value.to_string())));
        n
    }

    pub fn urlencoded(&mut self, fields: impl IntoIterator<Item = (String, Value)>) {
        let text = fields.into_iter().map(|(k, v)| format!("{}={}", percent(&k), percent(&scalar(&v)))).collect::<Vec<_>>().join("&");
        self.body = Some(("application/x-www-form-urlencoded".into(), text));
    }

    /// Fields with whether they are files.
    pub fn multipart(&mut self, fields: impl IntoIterator<Item = (String, Value, bool)>) {
        let mut t = String::new();
        for (k, v, file) in fields {
            let k = one_line(&k).replace('"', "%22");
            if file {
                t.push_str(&format!("--boundary\nContent-Disposition: form-data; name=\"{k}\"; filename=\"file.bin\"\nContent-Type: application/octet-stream\n\n< ./file.bin\n"));
            } else {
                let v = if v.is_object() { v.to_string() } else { scalar(&v) };
                t.push_str(&format!("--boundary\nContent-Disposition: form-data; name=\"{k}\"\n\n{}\n", plain_body(&v)));
            }
        }
        t.push_str("--boundary--");
        self.body = Some(("multipart/form-data; boundary=boundary".into(), t));
    }

    /// `url` is the address without the query.
    pub fn write(self, title: &str, method: &str, url: &str) -> String {
        let mut s = format!("### {title}\n");
        if !self.optional.is_empty() {
            s.push_str(&format!("# Optional parameters: {}\n", self.optional.join(", ")));
        }
        for (n, v) in self.vars.iter().filter_map(|(n, v)| Some((n, v.as_ref()?))) {
            s.push_str(&format!("@{n} = {v}\n"));
        }
        let query = self.query.iter().map(|(k, v)| format!("{}={v}", url_value(k))).collect::<Vec<_>>().join("&");
        s.push_str(&format!("{method} {url}{}{query}\n", if query.is_empty() { "" } else { "?" }));
        for (k, v) in &self.headers {
            s.push_str(&format!("{k}: {v}\n"));
        }
        if !self.cookies.is_empty() {
            s.push_str(&format!("Cookie: {}\n", self.cookies.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ")));
        }
        if let Some((media, text)) = &self.body {
            s.push_str(&format!("Content-Type: {media}\n\n{text}\n"));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("litebrisk-openapi-{name}-{}", std::process::id())).join("Проєкт 1");
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn of(name: &str, text: &str) -> Result<Schema, String> {
        let root = dir(name);
        let path = root.join("api.yaml");
        std::fs::write(&path, text).unwrap();
        load(&Source::File { path, root }, &Cancel::default())
    }

    fn all(s: &Schema) -> String {
        s.requests(&(0..s.operations().len()).collect::<Vec<_>>(), &s.base_url())
    }

    const PETS: &str = r##"openapi: 3.0.3
info: {title: Pets, version: "1"}
servers:
  - url: http://{host}/v1/
    variables: {host: {default: localhost:9000}}
security:
  - bearer: []
paths:
  /pets/{petId}:
    parameters:
      - {name: petId, in: path, required: true, schema: {type: integer, minimum: 7}}
    get:
      summary: "One\n### pet"
      parameters:
        - {name: limit, in: query, schema: {type: integer, default: 20}}
        - {name: q, in: query, schema: {type: string}}
        - {name: tag, in: query, required: true, schema: {type: string, example: "a&b c"}}
        - {name: X-Trace, in: header, required: true, schema: {type: string, format: uuid}}
        - {name: petId, in: query, required: true, schema: {type: string}}
        - {name: sid, in: cookie, required: true, schema: {type: string}}
      responses: {200: {description: ok, content: {text/html: {}, application/json: {}}}}
    put:
      security: [{basic: []}]
      requestBody: {$ref: '#/components/requestBodies/Pet'}
  /pets:
    post:
      security: [{key: []}]
      deprecated: true
      requestBody:
        content:
          multipart/form-data:
            schema:
              properties: {name: {type: string}, photo: {type: string, format: binary}}
    options:
      security: []
components:
  requestBodies:
    Pet: {content: {application/json: {schema: {$ref: '#/components/schemas/Pet'}}}}
  securitySchemes:
    bearer: {type: http, scheme: bearer}
    basic: {type: http, scheme: basic}
    key: {type: apiKey, in: header, name: X-API-Key}
  schemas:
    Named: {type: object, properties: {name: {type: string, minLength: 8}}}
    Pet:
      allOf:
        - $ref: '#/components/schemas/Named'
        - type: object
          properties:
            id: {type: integer, readOnly: true}
            parent: {$ref: '#/components/schemas/Pet'}
            children: {type: array, items: {$ref: '#/components/schemas/Pet'}}
            kind: {enum: [cat, dog]}
            born: {type: string, format: date}
            extra: {type: object, additionalProperties: {type: number}}
"##;

    #[test]
    fn parameters_bodies_and_authorization() {
        let s = of("pets", PETS).unwrap();
        assert_eq!(s.notes, Vec::<String>::new());
        assert_eq!(s.title, "Pets 1");
        assert_eq!(s.operations().iter().map(|o| format!("{} {}", o.method, o.path)).collect::<Vec<_>>(), ["GET /pets/{petId}", "PUT /pets/{petId}", "POST /pets", "OPTIONS /pets"]);
        let t = all(&s);
        let expected = r#"# Pets 1
# {{key}}, {{password}}, {{token}}, {{username}}: set in an environment of http-client.private.env.json (do not commit it)
@baseUrl = http://localhost:9000/v1

### One ### pet
# Optional parameters: q
@petId = 7
@limit = 20
@tag = a%26b%20c
@X-Trace = 123e4567-e89b-42d3-a456-426614174000
@query_petId = string
@sid = string
GET {{baseUrl}}/pets/{{petId}}?limit={{limit}}&tag={{tag}}&petId={{query_petId}}
Authorization: Bearer {{token}}
X-Trace: {{X-Trace}}
Accept: application/json
Cookie: sid={{sid}}

### PUT /pets/{petId}
@petId = 7
PUT {{baseUrl}}/pets/{{petId}}
Authorization: Basic {{username}} {{password}}
Content-Type: application/json

{
  "name": "stringst",
  "children": [],
  "kind": "cat",
  "born": "2026-01-31",
  "extra": {
    "key": 1
  }
}

### POST /pets (deprecated)
POST {{baseUrl}}/pets
X-API-Key: {{key}}
Content-Type: multipart/form-data; boundary=boundary

--boundary
Content-Disposition: form-data; name="name"

string
--boundary
Content-Disposition: form-data; name="photo"; filename="file.bin"
Content-Type: application/octet-stream

< ./file.bin
--boundary--

### OPTIONS /pets
OPTIONS {{baseUrl}}/pets
"#;
        assert_eq!(t, expected);
        // The client reads what was written.
        let f = crate::parse(&t);
        assert_eq!(f.requests.len(), 4);
        assert_eq!(f.requests[2].body.len(), 3);
        let envs = crate::Envs::default();
        let p = crate::prepare(&f, 3, &envs, None, Path::new(".")).unwrap();
        assert_eq!(p.url, "http://localhost:9000/v1/pets");
        assert!(crate::prepare(&f, 0, &envs, None, Path::new(".")).unwrap_err().contains("token"));
        // Only what was chosen.
        assert_eq!(crate::parse(&s.requests(&[3], "http://x")).requests.len(), 1);
    }

    #[test]
    fn swagger_2() {
        let s = of(
            "v2",
            r##"{"swagger": "2.0", "host": "api.test", "basePath": "/v2", "schemes": ["https"], "consumes": ["application/json"],
              "securityDefinitions": {"k": {"type": "apiKey", "in": "query", "name": "api_key"}}, "security": [{"k": []}],
              "paths": {"/a/{id}": {"post": {"operationId": "addA", "parameters": [
                 {"name": "id", "in": "path", "type": "string", "required": true},
                 {"name": "body", "in": "body", "schema": {"$ref": "#/definitions/A%20b"}}]},
               "patch": {"parameters": [{"name": "f", "in": "formData", "type": "integer"}, {"name": "g h", "in": "formData", "type": "string"}]}}},
              "definitions": {"A b": {"type": "object", "properties": {"x": {"type": "integer", "exclusiveMinimum": true, "minimum": 5}}}}}"##,
        )
        .unwrap();
        let t = all(&s);
        assert!(t.contains("@baseUrl = https://api.test/v2\n"), "{t}");
        assert!(t.contains("### addA\n@id = string\nPOST {{baseUrl}}/a/{{id}}?api_key={{k}}\nContent-Type: application/json\n\n{\n  \"x\": 6\n}\n"), "{t}");
        assert!(t.contains("@id = 1\nPATCH"), "a parameter the schema forgot: {t}");
        assert!(t.contains("Content-Type: application/x-www-form-urlencoded\n\nf=1&g%20h=string\n"), "{t}");
    }

    #[test]
    fn version_3_1() {
        let s = of(
            "v31",
            "openapi: 3.1.0\npaths:\n  /x:\n    post:\n      requestBody:\n        content:\n          application/json:\n            schema:\n              type: object\n              properties:\n                a: {type: ['null', string], examples: [Привіт]}\n                b: {type: integer, exclusiveMinimum: 5}\n                c: {const: 4}\n                d: {anyOf: [{type: 'null'}, {type: boolean}]}\n                e: {type: array, prefixItems: [{type: integer}, {type: string}]}\n                f: {type: number, multipleOf: 0.5, maximum: 0.7}\n                g: {$ref: '#/components/schemas/no'}\ncomponents: {}\n",
        )
        .unwrap();
        let t = all(&s);
        let body: Value = serde_json::from_str(t.split("\n\n").last().unwrap()).unwrap();
        assert_eq!(body, serde_json::json!({"a": "Привіт", "b": 6, "c": 4, "d": true, "e": [1, "string"], "f": 0.5}));
        assert!(t.contains("@baseUrl = http://127.0.0.1:8000\n"));
        assert_eq!(s.notes, ["The schema refers to what it does not have: #/components/schemas/no"]);
    }

    #[test]
    fn other_files_inside_the_project_only() {
        let root = dir("refs");
        std::fs::create_dir_all(root.join("s")).unwrap();
        std::fs::write(root.parent().unwrap().join("secret.yaml"), "a: 1\n").unwrap();
        std::fs::write(
            root.join("api.yaml"),
            "openapi: 3.0.0\npaths:\n  /a:\n    $ref: 's/paths.yaml#/~1a'\n  /b:\n    get:\n      parameters: [{$ref: '../secret.yaml'}, {$ref: 'http://127.0.0.1:1/x.yaml'}, {$ref: missing.yaml}]\n",
        )
        .unwrap();
        // Back to the first file and round in a circle of `$ref`s.
        std::fs::write(
            root.join("s/paths.yaml"),
            "/a:\n  post:\n    requestBody:\n      content:\n        application/xml:\n          schema: {$ref: 'model.json#/Item'}\nloop: {$ref: '#/loop'}\n",
        )
        .unwrap();
        std::fs::write(root.join("s/model.json"), r##"{"Item": {"type": "object", "properties": {"n<": {"type": "string", "example": "<&"}, "l": {"$ref": "paths.yaml#/loop"}}}, "up": {"$ref": "../api.yaml"}}"##).unwrap();
        let s = load(&Source::File { path: root.join("api.yaml"), root: root.clone() }, &Cancel::default()).unwrap();
        let t = all(&s);
        assert!(t.contains("Content-Type: application/xml\n\n<?xml version=\"1.0\"?>\n<Item>\n  <n>&lt;&amp;</n>\n</Item>\n"), "{t}");
        assert_eq!(s.docs.len(), 3);
        let notes = s.notes.join("\n");
        assert!(notes.contains("outside the project") && notes.contains("not on this computer") && notes.contains("Cannot read"), "{notes}");
    }

    #[test]
    fn broken_schemas() {
        assert!(of("b1", "").is_err());
        assert!(of("b2", "a: 1\n").is_err_and(|e| e.contains("Not an OpenAPI")));
        assert!(of("b3", "{\"openapi\": \"3.0.0\", \"paths\": {").is_err_and(|e| e.contains("line 1")));
        assert!(of("b4", "openapi: 4.0.0\n").is_err_and(|e| e.contains("4.0.0")));
        assert!(of("b5", "openapi: 3.0.0\npaths: 5\n").is_err_and(|e| e.contains("no operations")));
        assert!(of("b6", "openapi: 3.0.0\npaths: {/a: {get: 4, post: {parameters: 4, requestBody: [1], security: {}, responses: 3}}}\n").is_ok_and(|s| all(&s).contains("POST {{baseUrl}}/a\n")));
        let s = of("b7", "openapi: 3.0.0\r\npaths:\r\n  /a:\r\n    get: {}\r\nx: [1, }\r\n").unwrap();
        assert!(s.notes[0].contains("not valid YAML"), "{:?}", s.notes);
    }

    #[test]
    fn a_huge_web_of_schemas_stays_small() {
        let mut t = "openapi: 3.0.0\npaths: {/a: {post: {requestBody: {content: {application/json: {schema: {$ref: '#/s/m0'}}}}}}}\ns:\n".to_string();
        for i in 0..40 {
            let props = (0..40).map(|j| format!("p{j}: {{$ref: '#/s/m{j}'}}")).collect::<Vec<_>>().join(", ");
            t.push_str(&format!("  m{i}: {{type: object, properties: {{{props}}}}}\n"));
        }
        let s = of("web", &t).unwrap();
        assert!(all(&s).len() < 2_000_000);
    }

    #[test]
    fn finds_the_version_line() {
        assert_eq!(schema_line("# x\nopenapi: 3.0.1\n"), Some(1));
        assert_eq!(schema_line("{\n  \"swagger\": \"2.0\"\n}"), Some(1));
        assert_eq!(schema_line("{\"info\":{},\"openapi\":\"3.1.0\"}"), Some(0));
        assert_eq!(schema_line("  openapi: 3.0.1\n"), None);
        assert_eq!(schema_line("openapi: yes\n\"openapi\": true"), None);
        assert_eq!(schema_line(""), None);
    }

    #[test]
    fn from_a_running_server() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut b = [0; 4096];
                let n = s.read(&mut b).unwrap();
                let path = String::from_utf8_lossy(&b[..n]).split(' ').nth(1).unwrap_or("").to_string();
                let (status, body) = match path.as_str() {
                    "/" => ("200 OK", "<html>hi</html>"),
                    "/api/schema/" => ("200 OK", "openapi: 3.0.3\npaths:\n  /a: {$ref: 'a.yaml'}\n  /b: {$ref: 'http://127.0.0.1:1/b.yaml'}\n"),
                    "/api/schema/a.yaml" => ("200 OK", "get: {operationId: a}\n"),
                    _ => ("404 Not Found", ""),
                };
                write!(s, "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        let s = load(&Source::Url(at.clone()), &Cancel::default()).unwrap();
        assert_eq!(s.operations().len(), 1);
        assert_eq!(s.base_url(), at);
        assert!(s.notes.iter().any(|n| n.contains("another server")), "{:?}", s.notes);
        assert!(load(&Source::Url(format!("{at}/nope")), &Cancel::default()).is_err_and(|e| e.contains("404")));
        assert!(load(&Source::Url("http://127.0.0.1:1".into()), &Cancel::default()).is_err_and(|e| e.contains("127.0.0.1")));
    }
}
