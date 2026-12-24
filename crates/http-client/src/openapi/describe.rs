//! An operation as it is read by a person: its parameters, bodies and answers, their schemas as
//! rows of a tree, and an example of each.

use super::{one_line, scalar, Body, Node, Request, Schema, MAX_HOPS};
use serde_json::Value;
use std::collections::BTreeSet;

/// Rows of one tree: a schema that refers to everything stays readable.
const MAX_ROWS: usize = 1500;
/// Values of an enumeration that are written out.
const MAX_CHOICES: usize = 40;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Details {
    /// As written, usually Markdown; may be empty.
    pub description: String,
    pub id: String,
    /// What it needs to be let in; empty when nothing.
    pub access: Vec<Access>,
    pub params: Vec<Param>,
    /// The bodies it takes; the first is what a request is made with.
    pub bodies: Vec<Content>,
    pub body_required: bool,
    pub answers: Vec<Answer>,
}

/// A secret of a request and the variable it is read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Access {
    /// `Bearer token`, `X-API-Key in the header`.
    pub what: String,
    pub variable: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    /// `path`, `query`, `header` or `cookie`.
    pub place: String,
    pub required: bool,
    pub ty: String,
    pub description: String,
    /// Limits and the default: `at least 1`, `default 20`.
    pub facts: Vec<String>,
    /// The values it may have; empty when any.
    pub choices: Vec<String>,
    /// An example, and whether the schema gives it.
    pub sample: String,
    pub given: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Content {
    pub media: String,
    pub rows: Vec<Row>,
    /// As a `.http` file has it.
    pub example: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    /// `200`, `4XX`, `default`.
    pub status: String,
    pub description: String,
    pub contents: Vec<Content>,
}

/// One field of a schema.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub depth: usize,
    /// Empty for the schema itself and for one of several alternatives.
    pub name: String,
    pub ty: String,
    pub required: bool,
    pub facts: Vec<String>,
    pub note: String,
    /// Rows deeper than this one follow.
    pub open: bool,
}

/// Which side of the exchange a schema is read for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Asked,
    Answered,
}

struct Tree {
    rows: Vec<Row>,
    /// The schemas being written, to end where one repeats.
    inside: Vec<*const Value>,
    side: Side,
}

/// The name a `$ref` ends with.
pub(super) fn ref_name(n: Node) -> String {
    let r = n.text("$ref");
    let r = r.trim_end_matches("/schema").trim_end_matches("/content");
    super::unescape(r.rsplit(['/', '#']).next().unwrap_or(""))
}

impl Schema {
    /// Everything about operation `ix`.
    pub fn details(&self, ix: usize) -> Option<Details> {
        let o = self.operations.get(ix)?;
        let (_, item, op) = self.operation(o)?;
        let params = self.params(item, op);
        let request = self.child(op, "requestBody");
        let mut d = Details {
            description: text_of(op),
            id: one_line(op.text("operationId")),
            access: self.access(op),
            body_required: request.map_or_else(|| params.iter().any(|p| p.text("in") == "body" && p.flag("required")), |b| b.flag("required")),
            ..Default::default()
        };
        d.bodies = self.bodies(op, &params).iter().map(|b| self.content(b, Side::Asked)).collect();
        for p in params.iter().filter(|p| matches!(p.text("in"), "path" | "query" | "header" | "cookie")) {
            let schema = p.get("schema").or_else(|| p.get("content")?.entries().next()?.1.get("schema")).unwrap_or(*p);
            let core = self.deref(schema).map(|s| self.present(s)).unwrap_or(*p);
            let (sample, given) = self.param_sample(*p);
            let mut choices = choices(core);
            if choices.is_empty() && self.type_of(core) == "boolean" {
                choices = vec!["true".into(), "false".into()];
            }
            d.params.push(Param {
                name: one_line(p.text("name")),
                place: p.text("in").into(),
                required: p.flag("required") || p.text("in") == "path",
                ty: self.label(schema),
                description: text_of(*p),
                facts: self.facts(schema),
                choices,
                sample: if sample.is_object() { sample.to_string() } else { scalar(&sample) },
                given,
            });
        }
        for (status, r) in op.get("responses").into_iter().flat_map(|r| r.entries()) {
            let Some(r) = self.deref(r) else { continue };
            let contents = if let Some(c) = r.get("content") {
                c.entries().map(|(t, c)| Body { media: one_line(t), schema: c.get("schema"), content: Some(c), form: Vec::new() }).collect()
            } else if let Some(schema) = r.get("schema") {
                let produces = op.get("produces").or_else(|| self.root().get("produces"));
                let media = produces.and_then(|p| p.items().next()).and_then(|t| t.v.as_str()).unwrap_or("application/json");
                vec![Body { media: one_line(media), schema: Some(schema), content: None, form: Vec::new() }]
            } else {
                Vec::new()
            };
            d.answers.push(Answer { status: one_line(status), description: text_of(r), contents: contents.iter().map(|b| self.content(b, Side::Answered)).collect() });
        }
        Some(d)
    }

    fn access(&self, op: Node) -> Vec<Access> {
        let mut r = Request::default();
        let mut secrets = BTreeSet::new();
        self.authorize(op, &mut r, &mut secrets);
        let sent = |variable: &String| {
            let holds = |v: &str| v.contains(&format!("{{{{{variable}}}}}"));
            if let Some((name, value)) = r.headers.iter().find(|(_, v)| holds(v)) {
                let scheme = value.split(' ').next().filter(|_| name == "Authorization").unwrap_or("");
                return if scheme.is_empty() { format!("{name} in the header") } else { format!("{scheme} {variable}") };
            }
            let place = |list: &[(String, String)], at: &str| list.iter().find(|(_, v)| holds(v)).map(|(n, _)| format!("{n} in the {at}"));
            place(&r.query, "query").or_else(|| place(&r.cookies, "cookie")).unwrap_or_else(|| variable.clone())
        };
        secrets.iter().map(|v| Access { what: sent(v), variable: v.clone() }).collect()
    }

    fn content(&self, b: &Body, side: Side) -> Content {
        let mut t = Tree { rows: Vec::new(), inside: Vec::new(), side };
        if let Some(s) = b.schema {
            self.tree(s, String::new(), false, 0, &mut t);
        }
        for p in &b.form {
            self.tree(*p, one_line(p.text("name")), p.flag("required"), 0, &mut t);
        }
        let mut r = Request::default();
        let example = match side {
            Side::Asked => {
                self.put_body(&mut r, b);
                r.body.map(|(_, t)| t).unwrap_or_default()
            }
            // An answer shows its value; how it is sent does not matter to who reads it.
            Side::Answered => match b.content.and_then(|c| self.example(c)).or_else(|| self.sample_for(b.schema?, side)) {
                Some(Value::String(s)) if !b.media.contains("json") => s,
                Some(v) => serde_json::to_string_pretty(&v).unwrap_or_default(),
                None => String::new(),
            },
        };
        Content { media: b.media.clone(), rows: t.rows, example }
    }

    fn sample_for(&self, n: Node, side: Side) -> Option<Value> {
        self.make(n, &mut super::Making { answer: side == Side::Answered, ..Default::default() })
    }

    /// A type in words: `string (email)`, `array of Pet`, `Cat or Dog`.
    pub(super) fn label(&self, n: Node) -> String {
        self.label_in(n, 0)
    }

    fn label_in(&self, n: Node, hops: usize) -> String {
        let name = if n.v.get("$ref").is_some() { one_line(&ref_name(n)) } else { String::new() };
        let Some(d) = self.deref(n).filter(|_| hops < 8) else { return if name.is_empty() { "any".into() } else { name } };
        let nullable = d.flag("nullable")
            || d.v.get("type").and_then(Value::as_array).is_some_and(|a| a.iter().any(|t| t == "null"))
            || d.get("anyOf").or_else(|| d.get("oneOf")).is_some_and(|a| a.items().any(|o| o.text("type") == "null"));
        let ty = self.type_of(d);
        let one_of = |key: &str| {
            let all: BTreeSet<usize> = d.get(key)?.items().enumerate().filter(|(_, o)| o.text("type") != "null").map(|(i, _)| i).collect();
            let names: Vec<String> = d.get(key)?.items().enumerate().filter(|(i, _)| all.contains(i)).take(5).map(|(_, o)| self.label_in(o, hops + 1)).collect();
            let more = if all.len() > names.len() { " or others" } else { "" };
            (!names.is_empty()).then(|| format!("{}{more}", names.join(" or ")))
        };
        let own = if !name.is_empty() && matches!(ty, "object" | "") {
            name
        } else if ty == "array" {
            match d.get("items").filter(|i| i.v.is_object()) {
                Some(i) => format!("array of {}", self.label_in(i, hops + 1)),
                None => "array".into(),
            }
        } else if let Some(alternatives) = one_of("anyOf").or_else(|| one_of("oneOf")) {
            alternatives
        } else if let Some(first) = d.get("allOf").and_then(|a| a.items().find(|p| p.v.get("$ref").is_some())) {
            self.label_in(first, hops + 1)
        } else {
            let format = one_line(d.text("format"));
            match (ty, d.v.get("enum").is_some() || d.v.get("const").is_some()) {
                ("", true) => "one of".into(),
                ("", false) => "any".into(),
                (t, _) if !format.is_empty() => format!("{t} ({format})"),
                (t, _) => one_line(t),
            }
        };
        if nullable {
            format!("{own} or null")
        } else {
            own
        }
    }

    fn facts(&self, n: Node) -> Vec<String> {
        let Some(outer) = self.deref(n) else { return Vec::new() };
        let d = self.present(outer);
        let mut out = Vec::new();
        let value = |k: &str| d.v.get(k).filter(|v| !v.is_null() && !v.is_boolean()).map(scalar);
        for (key, words) in [
            ("minimum", "at least"),
            ("exclusiveMinimum", "over"),
            ("maximum", "at most"),
            ("exclusiveMaximum", "under"),
            ("multipleOf", "a multiple of"),
            ("minLength", "characters: at least"),
            ("maxLength", "characters: at most"),
            ("minItems", "items: at least"),
            ("maxItems", "items: at most"),
            ("pattern", "matches"),
        ] {
            if let Some(v) = value(key) {
                out.push(format!("{words} {}", one_line(&v)));
            }
        }
        if let Some(v) = n.v.get("default").or_else(|| outer.v.get("default")).filter(|v| !v.is_null()) {
            out.push(format!("default {}", one_line(&if v.is_string() && scalar(v).is_empty() { "\"\"".into() } else { cut(&scalar(v), 60) })));
        }
        for (key, words) in [("readOnly", "read only"), ("writeOnly", "write only"), ("deprecated", "deprecated"), ("uniqueItems", "all different")] {
            if d.flag(key) || n.flag(key) {
                out.push(words.into());
            }
        }
        out
    }

    /// The fields of an object with those of its `allOf`, in order; a later one replaces an
    /// earlier one with its name.
    pub(super) fn fields<'a>(&'a self, n: Node<'a>, hops: usize) -> Vec<(String, Node<'a>, bool)> {
        let mut out: Vec<(String, Node<'a>, bool)> = Vec::new();
        if hops > MAX_HOPS {
            return out;
        }
        let mut add = |name: String, p: Node<'a>, required: bool| match out.iter_mut().find(|(n, ..)| *n == name) {
            Some(old) => *old = (name, p, required || old.2),
            None => out.push((name, p, required)),
        };
        for part in n.get("allOf").into_iter().flat_map(|a| a.items()).filter_map(|p| self.deref(p)) {
            self.fields(part, hops + 1).into_iter().for_each(|(n, p, r)| add(n, p, r));
        }
        let required: Vec<&str> = n.get("required").into_iter().flat_map(|r| r.items()).filter_map(|r| r.v.as_str()).collect();
        for (k, p) in n.get("properties").into_iter().flat_map(|p| p.entries()) {
            add(k.to_string(), p, required.contains(&k));
        }
        // `required` may stand next to an `allOf` that has the field.
        out.iter_mut().for_each(|(n, _, r)| *r |= required.contains(&n.as_str()));
        out
    }

    fn tree(&self, n: Node, name: String, required: bool, depth: usize, t: &mut Tree) {
        if t.rows.len() >= MAX_ROWS {
            if t.rows.len() == MAX_ROWS {
                t.rows.push(Row { depth, ty: "The rest is not shown".into(), ..Default::default() });
            }
            return;
        }
        let at = t.rows.len();
        let mut row = Row { depth, name: one_line(&name), ty: self.label(n), required, facts: self.facts(n), note: one_line(&text_of(n)), open: false };
        let Some(mut d) = self.deref(n).map(|d| self.present(d)) else { return t.rows.push(row) };
        let mut entered = 0;
        let mut again = false;
        // The fields of an array are those of its items.
        for _ in 0..MAX_HOPS {
            let id: *const Value = d.v;
            if t.inside.contains(&id) {
                again = true;
                break;
            }
            t.inside.push(id);
            entered += 1;
            match d.get("items").filter(|i| i.v.is_object() && self.type_of(d) == "array").and_then(|i| self.deref(i)) {
                Some(i) => d = self.present(i),
                None => break,
            }
        }
        let choices = choices(d);
        if !choices.is_empty() {
            row.facts.insert(0, format!("one of {}", choices.join(", ")));
        }
        if again {
            row.facts.push("as above".into());
        }
        t.rows.push(row);
        if !again && depth < MAX_HOPS {
            for (k, p, required) in self.fields(d, 0) {
                let hidden = if t.side == Side::Asked { "readOnly" } else { "writeOnly" };
                if p.flag(hidden) || self.deref(p).is_some_and(|p| p.flag(hidden)) {
                    continue;
                }
                self.tree(p, k, required, depth + 1, t);
            }
            let more = d.get("additionalProperties").filter(|a| a.v.as_object().is_some_and(|m| !m.is_empty()));
            if let Some(more) = more {
                self.tree(more, "(any other)".into(), false, depth + 1, t);
            }
            for alternative in d.get("oneOf").or_else(|| d.get("anyOf")).into_iter().flat_map(|a| a.items()) {
                let fields = |n: Node| self.deref(n).is_some_and(|n| !self.fields(n, 0).is_empty());
                if fields(alternative) {
                    self.tree(alternative, String::new(), false, depth + 1, t);
                }
            }
        }
        t.rows[at].open = t.rows.len() > at + 1;
        t.inside.truncate(t.inside.len() - entered);
    }
}

fn cut(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

/// `description` without control characters. FastAPI ends the public part of a docstring with
/// a form feed.
fn text_of(n: Node) -> String {
    let t = n.text("description").split('\u{c}').next().unwrap_or("");
    t.chars().filter(|c| !c.is_control() || *c == '\n').collect::<String>().trim().to_string()
}

fn choices(n: Node) -> Vec<String> {
    let one = n.v.get("const").into_iter();
    let all = n.v.get("enum").and_then(Value::as_array).into_iter().flatten();
    let mut v: Vec<String> = one.chain(all).filter(|v| !v.is_null()).map(|v| one_line(&scalar(v))).take(MAX_CHOICES + 1).collect();
    if v.len() > MAX_CHOICES {
        v.truncate(MAX_CHOICES);
        v.push("…".into());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::super::{load, Fill, Source};
    use super::*;
    use crate::client::Cancel;

    fn schema(name: &str, text: &str) -> Schema {
        let root = std::env::temp_dir().join(format!("litebrisk-describe-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("api.yaml");
        std::fs::write(&path, text).unwrap();
        let s = load(&Source::File { path, root: root.clone() }, &Cancel::default());
        let _ = std::fs::remove_dir_all(&root);
        s.unwrap()
    }

    const SHOP: &str = r##"openapi: 3.1.0
info: {title: Shop, version: "1"}
security: [{login: []}]
paths:
  /items/{id}:
    parameters:
      - {name: id, in: path, required: true, schema: {type: integer, minimum: 3}}
    put:
      tags: [items]
      operationId: change_item
      description: "Changes *one* item.\n\nTwice."
      parameters:
        - {name: tag, in: query, schema: {type: array, items: {type: string}}}
        - {name: full, in: query, schema: {anyOf: [{type: boolean}, {type: "null"}], default: false}}
        - {name: X-Trace, in: header, schema: {type: string, enum: [a, b]}}
      requestBody:
        required: true
        content:
          text/plain: {schema: {type: string}}
          application/json: {schema: {$ref: '#/components/schemas/Item'}}
      responses:
        "200": {description: Done, content: {application/json: {schema: {type: array, items: {$ref: '#/components/schemas/Item'}}}}}
        "204": {description: Nothing}
components:
  securitySchemes:
    login: {type: http, scheme: bearer}
  schemas:
    Named: {type: object, required: [name], properties: {name: {type: string, maxLength: 9, description: What it is called}}}
    Card: {type: object, properties: {number: {type: string}}}
    Cash: {type: object, properties: {currency: {type: string}}}
    Item:
      allOf: [{$ref: '#/components/schemas/Named'}]
      required: [price]
      properties:
        id: {type: integer, readOnly: true}
        secret: {type: string, writeOnly: true}
        price: {type: number, exclusiveMinimum: 0}
        parent: {anyOf: [{$ref: '#/components/schemas/Item'}, {type: "null"}]}
        pay: {oneOf: [{$ref: '#/components/schemas/Card'}, {$ref: '#/components/schemas/Cash'}]}
        more: {type: object, additionalProperties: {type: integer}}
"##;

    fn shown(rows: &[Row]) -> String {
        rows.iter()
            .map(|r| {
                let facts = if r.facts.is_empty() { String::new() } else { format!(" [{}]", r.facts.join("; ")) };
                format!("{}{}{}: {}{facts}\n", "  ".repeat(r.depth), r.name, if r.required { "*" } else { "" }, r.ty)
            })
            .collect()
    }

    #[test]
    fn an_operation_is_described() {
        let s = schema("shop", SHOP);
        let d = s.details(0).unwrap();
        assert_eq!(d.description, "Changes *one* item.\n\nTwice.");
        assert_eq!(d.access, [Access { what: "Bearer token".into(), variable: "token".into() }]);
        let params: Vec<String> = d.params.iter().map(|p| format!("{} {} {} {} {:?} {:?} {}", p.place, p.name, p.ty, p.required, p.facts, p.choices, p.sample)).collect();
        assert_eq!(
            params,
            [
                "path id integer true [\"at least 3\"] [] 3",
                "query tag array of string false [] [] string",
                "query full boolean or null false [\"default false\"] [\"true\", \"false\"] false",
                "header X-Trace string false [] [\"a\", \"b\"] a",
            ]
        );
        assert!(d.body_required);
        assert_eq!(d.bodies.iter().map(|b| b.media.as_str()).collect::<Vec<_>>(), ["application/json", "text/plain"]);
        assert_eq!(
            shown(&d.bodies[0].rows),
            ": Item\n  name*: string [characters: at most 9]\n  secret: string [write only]\n  price*: number [over 0]\n  parent: Item or null [as above]\n  pay: Card or Cash\n    : Card\n      number: string\n    : Cash\n      currency: string\n  more: object\n    (any other): integer\n"
        );
        assert_eq!(d.bodies[0].rows[1].note, "What it is called");
        assert!(!d.bodies[0].example.contains("\"id\""), "{}", d.bodies[0].example);
        let a = &d.answers[0];
        assert_eq!((a.status.as_str(), a.description.as_str()), ("200", "Done"));
        assert_eq!(a.contents[0].rows[0].ty, "array of Item");
        let names: Vec<&str> = a.contents[0].rows.iter().filter(|r| r.depth == 1).map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["name", "id", "price", "parent", "pay", "more"]);
        assert!(a.contents[0].example.contains("\"id\": 1") && !a.contents[0].example.contains("secret"), "{}", a.contents[0].example);
        assert!(d.answers[1].contents.is_empty());
        assert!(s.details(1).is_none());
    }

    #[test]
    fn a_filled_request_is_what_was_filled_in() {
        let s = schema("fill", SHOP);
        let v = |place: &str, name: &str, value: &str| (place.to_string(), name.to_string(), value.to_string());
        let fill = Fill {
            params: vec![v("path", "id", "a/b c"), v("query", "tag", "x, y&z"), v("query", "full", ""), v("header", "X-Trace", "b\r\nEvil: 1")],
            body: Some(("application/json".into(), "{\"name\": \"é\"}\n### not a request".into())),
            authorize: true,
        };
        let (text, secrets) = s.request_with(0, "http://127.0.0.1:1", &fill).unwrap();
        assert_eq!(secrets, ["token"]);
        let f = crate::parse(&text);
        assert_eq!(f.requests.len(), 1, "{text}");
        let mut f2 = f.clone();
        f2.vars.push(crate::parse::FileVar { name: "token".into(), value: "s3".into(), line: 0 });
        let p = crate::prepare(&f2, 0, &Default::default(), None, std::path::Path::new(".")).unwrap();
        assert_eq!(p.url, "http://127.0.0.1:1/items/a%2Fb%20c?tag=x&tag=y%26z");
        let headers: Vec<String> = p.headers.iter().map(|(k, v)| format!("{k}: {v}")).collect();
        assert_eq!(headers, ["Authorization: Bearer s3", "X-Trace: b Evil: 1", "Accept: application/json", "Content-Type: application/json"]);
        assert_eq!(String::from_utf8(p.body).unwrap(), "{\"name\": \"é\"}\n ### not a request");

        // Nothing filled in, and nothing to be let in with.
        let (text, secrets) = s.request_with(0, "http://127.0.0.1:1", &Fill::default()).unwrap();
        assert!(secrets.is_empty() && !text.contains("Authorization") && text.contains("@id = 3\n") && text.contains("/items/{{id}}\n"), "{text}");
    }

    #[test]
    fn a_schema_of_swagger_2_and_a_wide_one() {
        let s = schema(
            "two",
            "swagger: '2.0'\ninfo: {title: Old, version: '1'}\nhost: 127.0.0.1:9\nproduces: [application/json]\npaths:\n  /up:\n    post:\n      parameters:\n        - {name: note, in: formData, type: string, required: true}\n        - {name: f, in: formData, type: file}\n        - {name: ids, in: query, type: array, collectionFormat: multi, items: {type: integer}}\n      responses:\n        200: {description: ok, schema: {type: object, properties: {n: {type: integer}}}}\n",
        );
        let d = s.details(0).unwrap();
        assert_eq!(d.bodies[0].media, "multipart/form-data");
        assert_eq!(shown(&d.bodies[0].rows), "note*: string\nf: file\n");
        assert!(d.bodies[0].example.contains("< ./file.bin"));
        assert_eq!(shown(&d.answers[0].contents[0].rows), ": object\n  n: integer\n");
        let fill = Fill { params: vec![("query".into(), "ids".into(), "1,2".into())], body: Some(("multipart/form-data".into(), d.bodies[0].example.clone())), authorize: true };
        let (text, _) = s.request_with(0, "http://127.0.0.1:9", &fill).unwrap();
        assert!(text.contains("?ids={{ids}}&ids={{query_ids}}") && text.contains("\n< ./file.bin\n") && text.contains("boundary=boundary"), "{text}");

        // Every type refers to every other one.
        let names: Vec<String> = (0..12).map(|i| format!("T{i}")).collect();
        let props: String = names.iter().map(|n| format!("{n}: {{$ref: '#/components/schemas/{n}'}}, ")).collect();
        let types: String = names.iter().map(|n| format!("    {n}: {{type: object, properties: {{{props}}}}}\n")).collect();
        let s = schema(
            "wide",
            &format!("openapi: 3.0.0\npaths:\n  /x:\n    get:\n      responses:\n        '200': {{description: ok, content: {{application/json: {{schema: {{$ref: '#/components/schemas/T0'}}}}}}}}\ncomponents:\n  schemas:\n{types}"),
        );
        let d = s.details(0).unwrap();
        assert_eq!(d.answers[0].contents[0].rows.len(), MAX_ROWS + 1);
    }
}
