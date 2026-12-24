//! A TypeScript client made from a schema: a type for each schema and a function for each
//! operation that calls `fetch`. One file without dependencies that passes `strict`, and the
//! same schema always gives the same text.

use super::describe::ref_name;
use super::{one_line, Body, Node, Schema, MAX_HOPS};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashSet};

const MARK: &str = "// TypeScript client made by Litebrisk IDE from an OpenAPI schema";
const SOURCE: &str = "// Source: ";
/// Types inside one another that are written out; the rest is `unknown`.
const MAX_DEPTH: usize = 40;

/// Where the schema of a client file is, as its head says; None when the text is not one.
pub fn source_of(text: &str) -> Option<&str> {
    let mut lines = text.lines();
    lines.next()?.starts_with(MARK).then(|| lines.find_map(|l| l.strip_prefix(SOURCE)))?.map(str::trim)
}

/// Names of the file itself and of what it uses from the platform.
const TAKEN_TYPES: &[&str] = &[
    "ApiError", "ApiConfig", "Array", "Blob", "BodyInit", "Error", "FormData", "Headers", "HeadersInit", "JSON", "Object", "Omit", "Promise", "Record", "RequestInit", "Response", "String", "URLSearchParams",
    "Date", "Function", "Number", "Boolean", "Symbol",
];

const RESERVED: &[&str] = &[
    "arguments", "await", "break", "case", "catch", "class", "config", "const", "continue", "debugger", "default", "delete", "do", "else", "enum", "eval", "export", "extends", "false", "fetch", "finally", "for",
    "form", "function", "if", "implements", "import", "in", "instanceof", "interface", "let", "new", "null", "package", "private", "protected", "public", "return", "send", "static", "super", "switch", "this",
    "throw", "true", "try", "typeof", "undefined", "var", "void", "while", "with", "yield", "encodeURIComponent",
];

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

fn capital(w: &str) -> String {
    let mut c = w.chars();
    c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
}

fn type_name(s: &str) -> String {
    let n: String = words(s).iter().map(|w| capital(w)).collect();
    match n.chars().next() {
        None => "Schema".into(),
        Some(c) if c.is_ascii_digit() => format!("_{n}"),
        _ if TAKEN_TYPES.contains(&n.as_str()) => format!("{n}Model"),
        _ => n,
    }
}

fn function_name(s: &str) -> String {
    let w = words(s);
    let mut n: String = w.iter().skip(1).map(|w| capital(w)).collect();
    let first = w.first().map(String::as_str).unwrap_or("call");
    let upper = first.chars().take_while(char::is_ascii_uppercase).count();
    // `getItem`, `GetItem`, `HTTPCheck`, `LIST`.
    let lower = if upper == first.len() { upper } else { upper.saturating_sub(1).max(1) };
    n.insert_str(0, &(first[..lower].to_ascii_lowercase() + &first[lower..]));
    if n.starts_with(|c: char| c.is_ascii_digit()) || RESERVED.contains(&n.as_str()) {
        n.insert(0, '_');
    }
    n
}

/// A string literal.
fn quoted(s: &str) -> String {
    // U+2028 and U+2029 are written out for old tools.
    Value::from(s).to_string().replace('\u{2028}', "\\u2028").replace('\u{2029}', "\\u2029")
}

fn key(s: &str) -> String {
    let plain = s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_' || c == '$') && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    if plain {
        s.into()
    } else {
        quoted(s)
    }
}

fn access(of: &str, s: &str) -> String {
    let k = key(s);
    if k.starts_with('"') {
        format!("{of}[{k}]")
    } else {
        format!("{of}.{k}")
    }
}

fn doc(text: &str, pad: &str) -> String {
    let lines: Vec<String> = text.lines().map(|l| l.trim_end().replace("*/", "* /")).collect();
    match lines.as_slice() {
        [] => String::new(),
        [one] => format!("{pad}/** {one} */\n"),
        many => format!("{pad}/**\n{}{pad} */\n", many.iter().map(|l| format!("{}\n", format!("{pad} * {l}").trim_end())).collect::<String>()),
    }
}

fn note(n: Node, deprecated: bool) -> String {
    let t: String = n.text("description").split('\u{c}').next().unwrap_or("").chars().filter(|c| !c.is_control() || *c == '\n').collect();
    let mut t = t.trim().to_string();
    if deprecated {
        t.push_str(if t.is_empty() { "@deprecated" } else { "\n\n@deprecated" });
    }
    t
}

/// Whether `op` joins the parts of the type itself, not of a type inside it.
fn joins(t: &str, op: char) -> bool {
    let (mut depth, mut text, mut escaped) = (0usize, false, false);
    t.chars().any(|c| {
        if text {
            (text, escaped) = (c != '"' || escaped, c == '\\' && !escaped);
            return false;
        }
        match c {
            '"' => text = true,
            '(' | '[' | '{' | '<' => depth += 1,
            ')' | ']' | '}' | '>' => depth = depth.saturating_sub(1),
            c => return c == op && depth == 0,
        }
        false
    })
}

/// A union or an intersection inside another type.
fn wrapped(t: String) -> String {
    if joins(&t, '|') || joins(&t, '&') {
        format!("({t})")
    } else {
        t
    }
}

fn union(mut parts: Vec<String>) -> String {
    let mut seen = HashSet::new();
    parts.retain(|p| p != "never" && seen.insert(p.clone()));
    if parts.iter().any(|p| p == "unknown") {
        return "unknown".into();
    }
    let parts: Vec<String> = parts.into_iter().map(|p| if joins(&p, '&') { format!("({p})") } else { p }).collect();
    if parts.is_empty() {
        "never".into()
    } else {
        parts.join(" | ")
    }
}

#[derive(Default)]
struct Writer {
    /// The name of each schema a `$ref` leads to.
    names: BTreeMap<*const Value, String>,
    used: HashSet<String>,
    /// Definitions by name.
    types: BTreeMap<String, String>,
    /// The type being written, for one that would be only itself.
    current: Option<*const Value>,
    /// What is written is sent in a form or as it is, where bytes are a file and not text.
    files: bool,
    /// The client has a form with files.
    form: bool,
}

/// How an answer is read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Read {
    Json,
    Text,
    Blob,
    Nothing,
}

impl Schema {
    /// The client; `source` says in its head where the schema is.
    pub fn typescript(&self, source: &str) -> String {
        let mut w = Writer::default();
        let functions = self.function_names();
        let mut calls = String::new();
        for (o, name) in self.operations.iter().zip(&functions) {
            if let Some(c) = self.function(o, name, &mut w) {
                calls.push('\n');
                calls.push_str(&c);
            }
        }
        let mut out = format!("{MARK}{}.\n{SOURCE}{}\n// Do not change it by hand: Update TypeScript Client writes it again.\n", if self.title.is_empty() { String::new() } else { format!(", {}", self.title) }, one_line(source));
        out.push_str(&RUNTIME.replace("$BASE", &quoted(&self.base_url())));
        if w.form {
            out.push_str(FORM);
        }
        for t in w.types.values() {
            out.push('\n');
            out.push_str(t);
        }
        out.push_str(&calls);
        out
    }

    /// The operation ids without what frameworks add to them; the whole ones where those repeat.
    fn function_names(&self) -> Vec<String> {
        let ids: Vec<(String, String)> = self
            .operations
            .iter()
            .map(|o| {
                let id = self.operation(o).map(|(_, _, op)| op.text("operationId").to_string()).unwrap_or_default();
                if id.trim().is_empty() {
                    let by: Vec<String> = words(&o.path.replace('{', "by ")).iter().map(|w| capital(w)).collect();
                    let n = function_name(&format!("{} {}", o.method.to_ascii_lowercase(), by.join(" ")));
                    return (n.clone(), n);
                }
                // FastAPI: `read_item_items__item_id__get`.
                let path: String = o.path.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
                let tail = format!("{path}_{}", o.method.to_ascii_lowercase());
                let short = id.strip_suffix(tail.as_str()).filter(|s| !s.is_empty()).unwrap_or(&id);
                (function_name(short), function_name(&id))
            })
            .collect();
        let mut used = HashSet::new();
        ids.iter()
            .map(|(short, whole)| {
                let alone = ids.iter().filter(|(s, _)| s == short).count() == 1;
                let base = if alone { short } else { whole };
                let mut n = base.clone();
                let mut i = 2;
                while !used.insert(n.clone()) {
                    n = format!("{base}{i}");
                    i += 1;
                }
                n
            })
            .collect()
    }

    /// The name of the type a `$ref` leads to; it is written when it is first met.
    fn named(&self, n: Node, w: &mut Writer) -> Option<String> {
        let target = self.deref(n)?;
        let id: *const Value = target.v;
        if let Some(name) = w.names.get(&id) {
            return Some(name.clone());
        }
        // A chain of references ends at the schema whose name matters.
        let mut last = n;
        for _ in 0..MAX_HOPS {
            match self.target(last.doc, last.text("$ref")) {
                Some(next) if next.v.get("$ref").is_some() => last = next,
                _ => break,
            }
        }
        let base = type_name(&ref_name(last));
        let mut name = base.clone();
        let mut i = 2;
        while !w.used.insert(name.clone()) {
            name = format!("{base}{i}");
            i += 1;
        }
        w.names.insert(id, name.clone());
        let before = w.current.replace(id);
        let text = self.definition(target, &name, w);
        w.current = before;
        w.types.insert(name.clone(), text);
        Some(name)
    }

    fn definition(&self, n: Node, name: &str, w: &mut Writer) -> String {
        let head = doc(&note(n, n.flag("deprecated")), "");
        let t = self.plain_type(n, 0, true, w);
        if t.starts_with('{') && t.ends_with('}') && !t.contains("} & ") && !t.contains("} | ") {
            format!("{head}export interface {name} {t}\n")
        } else {
            format!("{head}export type {name} = {t};\n")
        }
    }

    /// `direct`: the type stands for the whole definition, where its own name says nothing.
    fn ts_type(&self, n: Node, depth: usize, direct: bool, w: &mut Writer) -> String {
        if depth > MAX_DEPTH {
            return "unknown".into();
        }
        if n.v.get("$ref").is_some() {
            if direct && self.deref(n).is_some_and(|t| w.current.is_some_and(|c| self.stands_for(t, c, 0))) {
                // Itself as one of its own choices adds nothing.
                return "never".into();
            }
            return self.named(n, w).unwrap_or_else(|| "unknown".into());
        }
        self.plain_type(n, depth, direct, w)
    }

    /// Whether `n` is `id`, or a choice or a sum that has it, with no object or list between.
    fn stands_for(&self, n: Node, id: *const Value, hops: usize) -> bool {
        if std::ptr::eq(n.v, id) {
            return true;
        }
        let parts = ["allOf", "anyOf", "oneOf"].into_iter().filter_map(|k| n.get(k)).flat_map(|l| l.items());
        hops < 8 && parts.filter_map(|p| self.deref(p)).any(|p| self.stands_for(p, id, hops + 1))
    }

    fn plain_type(&self, n: Node, depth: usize, direct: bool, w: &mut Writer) -> String {
        let null = n.flag("nullable");
        let mut t = self.type_without_null(n, depth, direct, w);
        if null && t != "unknown" && !t.split(" | ").any(|p| p == "null") {
            t = union(vec![t, "null".into()]);
        }
        t
    }

    fn type_without_null(&self, n: Node, depth: usize, direct: bool, w: &mut Writer) -> String {
        if let Some(v) = n.v.get("const") {
            return literal(v);
        }
        if let Some(all) = n.v.get("enum").and_then(Value::as_array).filter(|a| !a.is_empty()) {
            return union(all.iter().map(literal).collect());
        }
        let has_fields = n.v.get("properties").is_some();
        let mut parts = Vec::new();
        for p in n.get("allOf").into_iter().flat_map(|a| a.items()) {
            parts.push(self.ts_type(p, depth + 1, direct, w));
        }
        for k in ["oneOf", "anyOf"] {
            if let Some(l) = n.get(k) {
                parts.push(union(l.items().map(|p| self.ts_type(p, depth + 1, direct, w)).collect()));
            }
        }
        parts.retain(|p| p != "unknown" && p != "never");
        if !parts.is_empty() {
            if has_fields {
                parts.push(self.object(n, depth, w));
            }
            let mut seen = HashSet::new();
            parts.retain(|p| seen.insert(p.clone()));
            return if parts.len() == 1 { parts.remove(0) } else { parts.into_iter().map(wrapped).collect::<Vec<_>>().join(" & ") };
        }
        match n.v.get("type") {
            Some(Value::Array(types)) => {
                let all = types.iter().filter_map(Value::as_str).map(|t| self.of_type(n, t, depth, w)).collect();
                union(all)
            }
            _ => self.of_type(n, self.type_of(n), depth, w),
        }
    }

    fn of_type(&self, n: Node, ty: &str, depth: usize, w: &mut Writer) -> String {
        match ty {
            "string" if n.text("format") == "binary" || !n.text("contentMediaType").is_empty() && n.text("contentEncoding").is_empty() => if w.files { "Blob" } else { "string" }.into(),
            "file" => "Blob".into(),
            "string" => "string".into(),
            "integer" | "number" => "number".into(),
            "boolean" => "boolean".into(),
            "null" => "null".into(),
            "array" => {
                if let Some(first) = n.get("prefixItems").filter(|p| p.v.is_array()) {
                    let mut items: Vec<String> = first.items().map(|i| self.ts_type(i, depth + 1, false, w)).collect();
                    match n.get("items") {
                        Some(rest) if rest.v.is_object() => items.push(format!("...{}[]", wrapped(self.ts_type(rest, depth + 1, false, w)))),
                        _ => {}
                    }
                    return format!("[{}]", items.join(", "));
                }
                let item = n.get("items").filter(|i| i.v.is_object()).map_or_else(|| "unknown".into(), |i| self.ts_type(i, depth + 1, false, w));
                format!("{}[]", wrapped(item))
            }
            "object" => self.object(n, depth, w),
            _ => "unknown".into(),
        }
    }

    fn object(&self, n: Node, depth: usize, w: &mut Writer) -> String {
        let required: Vec<&str> = n.get("required").into_iter().flat_map(|r| r.items()).filter_map(|r| r.v.as_str()).collect();
        let pad = "  ";
        let mut out = String::new();
        for (k, p) in n.get("properties").into_iter().flat_map(|p| p.entries()) {
            let t = self.ts_type(p, depth + 1, false, w);
            let flag = |f: &str| p.flag(f) || self.deref(p).is_some_and(|p| p.flag(f));
            out.push_str(&indent(&doc(&note(p, p.flag("deprecated")), ""), pad));
            let read_only = if flag("readOnly") { "readonly " } else { "" };
            out.push_str(&format!("{pad}{read_only}{}{}: {};\n", key(k), if required.contains(&k) { "" } else { "?" }, indent(&t, pad).trim_start()));
        }
        let more = match n.get("additionalProperties") {
            // Next to named fields a stricter type would clash with theirs.
            Some(a) if !out.is_empty() && a.v != &Value::Bool(false) => Some("unknown".to_string()),
            Some(a) if a.v.is_object() => Some(self.ts_type(a, depth + 1, false, w)),
            Some(a) if a.v == &Value::Bool(false) => None,
            _ if out.is_empty() => Some("unknown".into()),
            _ => None,
        };
        match more {
            Some(t) if out.is_empty() => format!("{{ [key: string]: {t} }}"),
            Some(t) => format!("{{\n{out}{pad}[key: string]: {t};\n}}"),
            None if out.is_empty() => "{ [key: string]: never }".into(),
            None => format!("{{\n{out}}}"),
        }
    }

    /// The type of a body. What only an answer has is left out.
    fn asked(&self, b: &Body, w: &mut Writer) -> String {
        if !b.form.is_empty() {
            let mut fields = String::new();
            for p in &b.form {
                fields.push_str(&format!("  {}{}: {};\n", key(p.text("name")), if p.flag("required") { "" } else { "?" }, indent(&self.ts_type(*p, 1, false, w), "  ").trim_start()));
            }
            return format!("{{\n{fields}}}");
        }
        let Some(s) = b.schema else { return if b.media.starts_with("text/") { "string".into() } else { "unknown".into() } };
        let t = self.ts_type(s, 0, false, w);
        let Some(d) = self.deref(s) else { return t };
        let hidden: Vec<String> = self.fields(d, 0).into_iter().filter(|(_, p, _)| p.flag("readOnly") || self.deref(*p).is_some_and(|p| p.flag("readOnly"))).map(|(k, ..)| quoted(&k)).collect();
        if hidden.is_empty() {
            t
        } else {
            format!("Omit<{t}, {}>", hidden.join(" | "))
        }
    }

    /// The type of the successful answers and how they are read.
    fn answered(&self, op: Node, w: &mut Writer) -> (Read, String) {
        let mut types = Vec::new();
        let mut read = Read::Nothing;
        let all: Vec<(&str, Node)> = op.get("responses").into_iter().flat_map(|r| r.entries()).filter_map(|(k, r)| Some((k, self.deref(r)?))).collect();
        let good: Vec<Node> = all.iter().filter(|(k, _)| k.starts_with('2')).map(|(_, r)| *r).collect();
        let good = if good.is_empty() { all.iter().filter(|(k, _)| *k == "default").map(|(_, r)| *r).collect() } else { good };
        for r in &good {
            let content = r.get("content").and_then(|c| c.entries().min_by_key(|(t, _)| (!t.contains("json"), !t.starts_with("text/"))));
            let (media, schema) = match (content, r.get("schema")) {
                (Some((t, c)), _) => (t, c.get("schema")),
                (None, Some(s)) => ("application/json", Some(s)),
                (None, None) => {
                    types.push("undefined".to_string());
                    continue;
                }
            };
            let (how, t) = if media.contains("json") || media == "*/*" {
                (Read::Json, schema.map_or_else(|| "unknown".into(), |s| self.ts_type(s, 0, false, w)))
            } else if media.starts_with("text/") {
                (Read::Text, "string".into())
            } else {
                (Read::Blob, "Blob".into())
            };
            // Answers of different kinds are told apart by the caller.
            if read != Read::Nothing && read != how {
                return (Read::Blob, "Blob".into());
            }
            read = how;
            types.push(t);
        }
        if read == Read::Nothing {
            return (read, "void".into());
        }
        (read, union(types))
    }

    fn function(&self, o: &super::Operation, name: &str, w: &mut Writer) -> Option<String> {
        let (path, item, op) = self.operation(o)?;
        let params = self.params(item, op);
        let bodies = self.bodies(op, &params);
        let body = bodies.first();
        let mut used: BTreeSet<String> = BTreeSet::new();
        let mut args = String::new();
        let mut all_optional = true;
        let mut put = |name: &str, ty: String, required: bool, about: &str| {
            all_optional &= !required;
            args.push_str(&indent(&doc(about, ""), "  "));
            args.push_str(&format!("  {}{}: {};\n", key(name), if required { "" } else { "?" }, indent(&ty, "  ").trim_start()));
        };
        let mut url = String::from("`");
        let mut values: BTreeMap<String, String> = BTreeMap::new();
        let mut query = Vec::new();
        let mut joined = Vec::new();
        let mut headers = Vec::new();
        let mut skipped = Vec::new();
        for p in params {
            let name = p.text("name").to_string();
            let place = p.text("in");
            if place == "cookie" {
                skipped.push(one_line(&name));
                continue;
            }
            if !matches!(place, "path" | "query" | "header") || place == "header" && ["accept", "content-type", "authorization"].iter().any(|h| name.eq_ignore_ascii_case(h)) {
                continue;
            }
            let mut arg = name.clone();
            while !used.insert(arg.clone()) {
                arg = format!("{place}_{arg}");
            }
            let schema = p.get("schema").or_else(|| p.get("content")?.entries().next()?.1.get("schema")).unwrap_or(p);
            let ty = self.ts_type(schema, 1, false, w);
            // Swagger 2.0 says `required` in the parameter, where a schema has its list.
            put(&arg, ty, place == "path" || p.flag("required"), &note(p, p.flag("deprecated")));
            let value = access("args", &arg);
            match place {
                "path" => {
                    values.insert(name, value);
                }
                "query" => {
                    if self.param_type(p) == "array" && !self.repeats(p) {
                        joined.push(quoted(&name));
                    }
                    query.push(format!("{}: {value}", quoted(&name)));
                }
                _ => headers.push(format!("{}: {value}", quoted(&name))),
            }
        }
        let mut sent = String::new();
        if let Some(b) = body {
            let mut arg = "body".to_string();
            while !used.insert(arg.clone()) {
                arg = format!("request_{arg}");
            }
            let required = self.child(op, "requestBody").map_or(b.schema.is_some() && b.form.is_empty() || b.form.iter().any(|p| p.flag("required")), |r| r.flag("required"));
            w.files = !b.media.contains("json") && b.media != "*/*";
            let ty = self.asked(b, w);
            w.files = false;
            put(&arg, ty, required, "");
            let value = access("args", &arg);
            let given = |made: String| if required { made } else { format!("{value} === undefined ? undefined : {made}") };
            sent = match b.media.as_str() {
                m if m.contains("json") || m == "*/*" => {
                    let media = if m == "*/*" { "application/json" } else { m };
                    format!("    contentType: {},\n    body: {},\n", quoted(media), given(format!("JSON.stringify({value})")))
                }
                "multipart/form-data" => {
                    w.form = true;
                    format!("    body: {},\n", given(format!("form(new FormData(), {value})")))
                }
                "application/x-www-form-urlencoded" => {
                    w.form = true;
                    format!("    body: {},\n", given(format!("form(new URLSearchParams(), {value})")))
                }
                m => format!("    contentType: {},\n    body: {value} as BodyInit | undefined,\n", quoted(m)),
            };
        }
        let mut rest = path;
        while let Some((before, after)) = rest.split_once('{') {
            let Some((name, after)) = after.split_once('}') else { break };
            url.push_str(&template(before));
            let value = values.remove(name).unwrap_or_else(|| {
                put(name, "string | number".into(), true, "");
                access("args", name)
            });
            url.push_str(&format!("${{encodeURIComponent(String({value}))}}"));
            rest = after;
        }
        url.push_str(&template(rest));
        url.push('`');
        let (read, ty) = self.answered(op, w);

        let mut about = one_line(op.text("summary"));
        let more = note(op, op.flag("deprecated"));
        if !more.is_empty() {
            about.push_str(if about.is_empty() { "" } else { "\n\n" });
            about.push_str(&more);
        }
        if !skipped.is_empty() {
            about.push_str(&format!("\n\nSent by the browser with its cookies: {}.", skipped.join(", ")));
        }
        let mut out = doc(about.trim(), "");
        let args = if args.is_empty() { String::new() } else { format!("args: {{\n{args}}}{}, ", if all_optional { " = {}" } else { "" }) };
        out.push_str(&format!("export function {name}({args}init?: RequestInit): Promise<{ty}> {{\n"));
        out.push_str(&format!("  return send<{ty}>({}, {url}, {}, {{\n", quoted(&o.method), quoted(match read {
            Read::Json => "json",
            Read::Text => "text",
            Read::Blob => "blob",
            Read::Nothing => "nothing",
        })));
        if !query.is_empty() {
            out.push_str(&format!("    query: {{ {} }},\n", query.join(", ")));
        }
        if !joined.is_empty() {
            out.push_str(&format!("    joined: [{}],\n", joined.join(", ")));
        }
        if !headers.is_empty() {
            out.push_str(&format!("    headers: {{ {} }},\n", headers.join(", ")));
        }
        out.push_str(&sent);
        out.push_str("  }, init);\n}\n");
        Some(out)
    }
}

/// Text inside a template literal.
fn template(s: &str) -> String {
    s.replace('\\', "\\\\").replace('`', "\\`").replace("${", "\\${").replace(['\r', '\n'], " ")
}

/// Every line but an empty one moved to the right.
fn indent(t: &str, pad: &str) -> String {
    t.split_inclusive('\n').map(|l| if l.trim().is_empty() { l.to_string() } else { format!("{pad}{l}") }).collect()
}

fn literal(v: &Value) -> String {
    match v {
        Value::String(s) => quoted(s),
        Value::Null | Value::Bool(_) | Value::Number(_) => v.to_string(),
        _ => "unknown".into(),
    }
}

const RUNTIME: &str = r#"
export interface ApiConfig {
  /** Where the requests go, without a slash at the end. */
  baseUrl: string;
  /** Headers of every request, such as Authorization. */
  headers?: () => Record<string, string>;
  /** Used instead of the global fetch. */
  fetch?: typeof fetch;
}

/** Shared by all the functions below; change its fields before the first call. */
export const config: ApiConfig = { baseUrl: $BASE };

/** An answer whose status is not a success. */
export class ApiError extends Error {
  readonly status: number;
  /** The answer's body: a value when it is JSON, else its text. */
  readonly body: unknown;

  constructor(status: number, statusText: string, body: unknown) {
    super(`${status} ${statusText}`.trim());
    this.name = "ApiError";
    this.status = status;
    this.body = body;
  }
}

interface Parts {
  query?: Record<string, unknown>;
  /** Lists of the query that are sent as one value with commas. */
  joined?: string[];
  headers?: Record<string, unknown>;
  contentType?: string;
  body?: BodyInit | null | undefined;
}

function queryOf(parts: Parts): string {
  const out = new URLSearchParams();
  for (const [name, value] of Object.entries(parts.query ?? {})) {
    if (value === undefined || value === null) continue;
    if (Array.isArray(value)) {
      if (parts.joined?.includes(name)) out.append(name, value.join(","));
      else for (const one of value) out.append(name, String(one));
    } else if (typeof value === "object") {
      for (const [key, one] of Object.entries(value)) if (one !== undefined) out.append(`${name}[${key}]`, String(one));
    } else {
      out.append(name, String(value));
    }
  }
  const text = out.toString();
  return text && `?${text}`;
}

async function send<T>(method: string, path: string, read: "json" | "text" | "blob" | "nothing", parts: Parts, init: RequestInit = {}): Promise<T> {
  const headers = new Headers(config.headers?.());
  if (parts.contentType !== undefined && parts.body !== undefined) headers.set("Content-Type", parts.contentType);
  for (const [name, value] of Object.entries(parts.headers ?? {})) {
    if (value !== undefined && value !== null) headers.set(name, String(value));
  }
  new Headers(init.headers).forEach((value, name) => headers.set(name, value));
  const call = config.fetch ?? fetch;
  const response = await call(config.baseUrl + path + queryOf(parts), { ...init, method, headers, body: parts.body ?? null });
  if (!response.ok) {
    const text = await response.text();
    let body: unknown = text;
    try {
      body = JSON.parse(text);
    } catch {
      // Not JSON: the text is the body.
    }
    throw new ApiError(response.status, response.statusText, body);
  }
  if (read === "nothing") return undefined as T;
  if (read === "blob") return (await response.blob()) as T;
  const text = await response.text();
  if (read === "text") return text as T;
  return (text === "" ? undefined : JSON.parse(text)) as T;
}
"#;

const FORM: &str = r#"
function form<F extends FormData | URLSearchParams>(out: F, fields: object): F {
  for (const [name, value] of Object.entries(fields)) {
    for (const one of Array.isArray(value) ? value : [value]) {
      if (one === undefined || one === null) continue;
      if (one instanceof Blob && out instanceof FormData) out.append(name, one);
      else out.append(name, typeof one === "object" ? JSON.stringify(one) : String(one));
    }
  }
  return out;
}
"#;

#[cfg(test)]
mod tests {
    use super::super::{load, Source};
    use super::*;
    use crate::client::Cancel;

    fn client(name: &str, text: &str) -> String {
        let root = std::env::temp_dir().join(format!("litebrisk-ts-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("api.yaml");
        std::fs::write(&path, text).unwrap();
        let s = load(&Source::File { path, root: root.clone() }, &Cancel::default()).unwrap();
        let _ = std::fs::remove_dir_all(&root);
        let t = s.typescript("../api.yaml");
        assert_eq!(t, s.typescript("../api.yaml"));
        // For `tsc`, which tests do not run: `LITEBRISK_IDE_TS_OUT` names a folder.
        if let Some(dir) = std::env::var_os("LITEBRISK_IDE_TS_OUT") {
            std::fs::write(std::path::Path::new(&dir).join(format!("{name}.ts")), &t).unwrap();
        }
        t
    }

    fn has(t: &str, part: &str) {
        assert!(t.contains(part), "no {part}\n---\n{t}");
    }

    #[test]
    fn types_and_functions() {
        let t = client(
            "shop",
            r##"openapi: 3.1.0
info: {title: Shop, version: "1"}
servers: [{url: "http://127.0.0.1:8000"}]
paths:
  /items/{item_id}:
    get:
      operationId: read_item_items__item_id__get
      summary: Read "one" item */
      parameters:
        - {name: item_id, in: path, required: true, schema: {type: integer}}
        - {name: tag, in: query, schema: {type: array, items: {type: string}}}
        - {name: ids, in: query, explode: false, schema: {type: array, items: {type: integer}}}
        - {name: X-Trace, in: header, description: Which trace, schema: {type: string}}
        - {name: sid, in: cookie, schema: {type: string}}
      responses:
        "200": {description: ok, content: {application/json: {schema: {$ref: '#/components/schemas/Item'}}}}
        "422": {description: bad}
  /items/:
    post:
      operationId: create
      requestBody: {required: true, content: {application/json: {schema: {$ref: '#/components/schemas/Item'}}}}
      responses: {"201": {description: made, content: {application/json: {schema: {type: array, items: {$ref: '#/components/schemas/Item'}}}}}, "204": {description: none}}
    delete:
      operationId: delete
      deprecated: true
      responses: {"204": {description: gone}}
  /upload/{name}:
    post:
      requestBody: {content: {multipart/form-data: {schema: {type: object, required: [file], properties: {file: {type: string, format: binary}, note: {type: string}}}}}}
      responses: {"200": {description: ok, content: {text/plain: {schema: {type: string}}}}}
    put:
      requestBody: {required: true, content: {application/octet-stream: {schema: {type: string, format: binary}}}}
      responses: {"200": {description: ok, content: {image/png: {}}}}
components:
  schemas:
    Error: {type: object, properties: {detail: {}}}
    Base: {type: object, required: [name], properties: {name: {type: string, description: "The name\nin two lines"}}}
    Kind: {type: string, enum: [new, "a\"b", used]}
    Item:
      allOf:
        - $ref: '#/components/schemas/Base'
        - type: object
          required: [id, kind]
          properties:
            id: {type: integer, readOnly: true}
            kind: {$ref: '#/components/schemas/Kind'}
            "price-eur": {type: [number, "null"]}
            parent: {anyOf: [{$ref: '#/components/schemas/Item'}, {type: "null"}]}
            tags: {type: array, items: {enum: [a, b]}}
            pair: {type: array, prefixItems: [{type: string}, {type: integer}]}
            extra: {type: object, additionalProperties: {type: number}}
            error: {$ref: '#/components/schemas/Error'}
            loop: {$ref: '#/components/schemas/Loop'}
            raw: {type: string, format: binary}
            nested: {type: object, additionalProperties: true, required: [a], properties: {a: {type: object, properties: {b: {type: string}}}}}
    Loop: {anyOf: [{$ref: '#/components/schemas/Loop'}, {type: string}]}
"##,
        );
        assert_eq!(source_of(&t), Some("../api.yaml"));
        assert_eq!(source_of("const a = 1;\n// Source: x"), None);
        has(&t, "export type Kind = \"new\" | \"a\\\"b\" | \"used\";");
        has(&t, "export interface ErrorModel {\n  detail?: unknown;\n}");
        has(&t, "export interface Base {\n  /**\n   * The name\n   * in two lines\n   */\n  name: string;\n}");
        has(&t, "export type Item = Base & {\n  readonly id: number;\n  kind: Kind;\n  \"price-eur\"?: number | null;\n  parent?: Item | null;\n  tags?: (\"a\" | \"b\")[];\n  pair?: [string, number];\n  extra?: { [key: string]: number };\n");
        has(&t, "  nested?: {\n    a: {\n      b?: string;\n    };\n    [key: string]: unknown;\n  };\n");
        has(&t, "  loop?: Loop;\n  raw?: string;\n");
        has(&t, "export type Loop = string;");
        has(&t, "/**\n * Read \"one\" item * /\n *\n * Sent by the browser with its cookies: sid.\n */\n");
        has(&t, "export function readItem(args: {\n  item_id: number;\n  tag?: string[];\n  ids?: number[];\n  /** Which trace */\n  \"X-Trace\"?: string;\n}, init?: RequestInit): Promise<Item> {");
        has(&t, "`/items/${encodeURIComponent(String(args.item_id))}`");
        has(&t, "    query: { \"tag\": args.tag, \"ids\": args.ids },\n    joined: [\"ids\"],\n    headers: { \"X-Trace\": args[\"X-Trace\"] },\n");
        has(&t, "export function create(args: {\n  body: Omit<Item, \"id\">;\n}, init?: RequestInit): Promise<Item[] | undefined> {");
        has(&t, "/** @deprecated */\nexport function _delete(init?: RequestInit): Promise<void> {");
        has(&t, "export function postUploadByName(args: {\n  body?: {\n    file: Blob;\n    note?: string;\n  };\n  name: string | number;\n}, init?: RequestInit): Promise<string> {");
        has(&t, "export function putUploadByName(");
        has(&t, "Promise<Blob>");
    }

    #[test]
    fn names_do_not_clash() {
        let t = client(
            "clash",
            r##"swagger: "2.0"
info: {title: Старе, version: "1"}
paths:
  /a/{id}:
    get:
      operationId: list_a__id__get
      parameters: [{name: id, in: path, type: integer, required: true}, {name: id, in: query, type: string}, {name: body, in: query, type: string}, {name: b, in: body, schema: {$ref: '#/definitions/a.Item'}}]
      responses: {"200": {description: ok, schema: {$ref: '#/definitions/b.Item'}}}
  /b/:
    get: {operationId: list_b__get, responses: {default: {description: ok}}}
    post:
      parameters: [{name: note, in: formData, type: string, required: true}]
      responses: {"200": {description: ok, schema: {$ref: '#/definitions/a_Item'}}}
definitions:
  a.Item: {type: object, properties: {x: {type: string}}}
  a_Item: {type: object}
  b.Item: {type: object, properties: {класс: {type: string}, "1": {type: string}}}
"##,
        );
        has(&t, "export function listAIdGet(args: {\n  id: number;\n  query_id?: string;\n  body?: string;\n  request_body: AItem;\n}");
        has(&t, "export function listBGet(init?: RequestInit): Promise<void>");
        has(&t, "export interface AItem {\n  x?: string;\n}");
        has(&t, "export interface AItem2 { [key: string]: unknown }");
        has(&t, "  \"класс\"?: string;\n  \"1\"?: string;\n");
        has(&t, "form(new URLSearchParams(), args.body)");
    }
}
