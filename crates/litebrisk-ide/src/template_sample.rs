//! Sample data for a Django or Jinja template, made from the names it uses: objects for
//! dotted names, two items for what a loop goes over, a likely value for the rest. It is a
//! start for the user to edit, so a name that is missed or guessed wrong does no harm.

use serde_json::{json, Map, Value};

/// Nested objects deeper than this are left out.
const MAX_DEPTH: usize = 12;
const ITEM: &str = "[]";

#[derive(Default)]
struct Node {
    fields: Vec<(String, Node)>,
    items: Option<Box<Node>>,
    /// Written to the page, not only asked about in an `if`.
    printed: bool,
    /// Looped over as pairs of names and values.
    pairs: bool,
}

impl Node {
    fn at(&mut self, path: &[String]) -> &mut Node {
        let Some((first, rest)) = path.split_first() else { return self };
        if first == ITEM {
            return self.items.get_or_insert_default().at(rest);
        }
        let i = self.fields.iter().position(|(n, _)| n == first).unwrap_or_else(|| {
            self.fields.push((first.clone(), Node::default()));
            self.fields.len() - 1
        });
        self.fields[i].1.at(rest)
    }

    fn value(&self, name: &str) -> Value {
        if let Some(item) = &self.items {
            let one = item.value(name.strip_suffix('s').unwrap_or(name));
            return json!([one, one]);
        }
        if !self.fields.is_empty() {
            return Value::Object(self.fields.iter().map(|(n, f)| (n.clone(), f.value(n))).collect::<Map<_, _>>());
        }
        if self.pairs {
            return json!({"key": "value"});
        }
        if !self.printed {
            return json!(true);
        }
        let words: Vec<&str> = name.split('_').collect();
        let has = |list: &[&str]| words.iter().any(|w| list.contains(w));
        if has(&["is", "has", "can", "show"]) {
            json!(true)
        } else if has(&["id", "pk", "count", "total", "price", "amount", "number", "quantity", "age", "year", "size", "length"]) {
            json!(1)
        } else if has(&["url", "href", "link", "src"]) {
            json!("#")
        } else if has(&["email"]) {
            json!("name@example.com")
        } else {
            json!(words.join(" "))
        }
    }
}

/// What a name stands for inside a block: a place in the data, or something the template made.
type Names = Vec<(String, Option<Vec<String>>)>;

struct Reader {
    root: Node,
    /// The names of the blocks open now, each with the word that opened it.
    scopes: Vec<(&'static str, Names)>,
}

/// A name with its dots, and what follows it.
struct Path {
    names: Vec<String>,
    call: bool,
}

const WORDS: &[&str] = &[
    "and", "or", "not", "in", "is", "if", "else", "elif", "as", "with", "only", "by", "true", "false", "none", "True", "False", "None", "loop", "forloop", "self", "super", "block",
    "csrf_token", "ignore", "missing", "context", "without", "recursive", "reversed", "empty", "asvar", "varargs", "kwargs", "caller",
];

/// The names used in an expression; not filters, tests, functions and names of arguments.
fn paths(s: &str) -> Vec<Path> {
    let c: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let mut skip = false;
    while i < c.len() {
        match c[i] {
            q @ ('"' | '\'') => {
                i += 1;
                while i < c.len() && c[i] != q {
                    i += if c[i] == '\\' { 2 } else { 1 };
                }
                i += 1;
                skip = false;
            }
            '|' => {
                skip = true;
                i += 1;
            }
            a if a.is_alphabetic() || a == '_' => {
                let start = i;
                while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_' || c[i] == '.' && c.get(i + 1).is_some_and(|n| n.is_alphanumeric() || *n == '_')) {
                    i += 1;
                }
                let word: String = c[start..i].iter().collect();
                let next = c[i..].iter().position(|c| !c.is_whitespace()).map(|n| i + n);
                let is = |ch: char| next.is_some_and(|n| c[n] == ch);
                let argument = is('=') && next.is_some_and(|n| c.get(n + 1) != Some(&'='));
                let named = skip;
                skip = word == "is" || named && word == "not";
                if !named && !argument && !WORDS.contains(&word.split('.').next().unwrap_or("")) {
                    out.push(Path { names: word.split('.').map(str::to_string).collect(), call: is('(') });
                }
            }
            d if d.is_numeric() => {
                while i < c.len() && (c[i].is_alphanumeric() || c[i] == '.') {
                    i += 1;
                }
            }
            ch => {
                // `.name` after a bracket or a call belongs to what that gave.
                skip = ch == '.' || skip && ch.is_whitespace();
                i += 1;
            }
        }
    }
    out
}

impl Reader {
    /// Where a name of the template is in the data.
    fn place(&self, p: &Path) -> Option<Vec<String>> {
        let mut names = p.names.clone();
        if p.call {
            // A method needs its object to be there; it is not a value itself.
            names.pop();
        }
        let first = names.first()?;
        let bound = self.scopes.iter().rev().flat_map(|(_, n)| n.iter().rev()).find(|(n, _)| n == first);
        if let Some((_, to)) = bound {
            let mut at = to.clone()?;
            at.extend(names.drain(1..));
            names = at;
        }
        let list = |n: &String| n.chars().all(|c| c.is_ascii_digit());
        Some(names.into_iter().map(|n| if list(&n) { ITEM.to_string() } else { n }).collect::<Vec<_>>()).filter(|n| n.len() <= MAX_DEPTH)
    }

    fn expression(&mut self, s: &str, printed: bool) {
        for p in paths(s) {
            if let Some(at) = self.place(&p) {
                self.root.at(&at).printed |= printed && !p.call;
            }
        }
    }

    fn bind(&mut self, name: &str, to: Option<Vec<String>>) {
        if let Some((_, names)) = self.scopes.last_mut() {
            names.push((name.trim().to_string(), to));
        }
    }

    fn close(&mut self, word: &str) {
        if let Some(i) = self.scopes.iter().skip(1).rposition(|(w, _)| *w == word) {
            self.scopes.truncate(i + 1);
        }
    }

    fn tag(&mut self, s: &str) {
        let (word, rest) = s.split_once(char::is_whitespace).unwrap_or((s, ""));
        match word {
            "for" => {
                let Some((names, over)) = rest.split_once(" in ") else { return };
                let names: Vec<&str> = names.split(',').map(str::trim).collect();
                let over = over.split(" if ").next().unwrap_or(over);
                let mut item = None;
                if let Some(mut p) = paths(over).into_iter().next() {
                    let pairs = p.names.len() > 1 && p.names.last().is_some_and(|n| n == "items");
                    if pairs && !p.call {
                        p.names.pop();
                    }
                    let function = p.call && p.names.len() == 1;
                    if let Some(at) = self.place(&p).filter(|_| !function) {
                        if pairs {
                            self.root.at(&at).pairs = true;
                        } else {
                            let mut one = at.clone();
                            one.push(ITEM.to_string());
                            self.root.at(&one).printed = true;
                            item = Some(one);
                        }
                    }
                }
                self.scopes.push(("for", Vec::new()));
                match names.as_slice() {
                    [one] => self.bind(one, item),
                    many => {
                        // `for a, b in pairs`: a list of lists.
                        many.iter().for_each(|n| self.bind(n, None));
                        for _ in many.iter().filter(|_| item.is_some()) {
                            let mut at = item.clone().unwrap_or_default();
                            at.push(ITEM.to_string());
                            self.root.at(&at).printed = true;
                        }
                    }
                }
            }
            "endfor" => self.close("for"),
            "with" => {
                self.expression(rest, true);
                self.scopes.push(("with", Vec::new()));
                self.assigned(rest);
            }
            "endwith" => self.close("with"),
            "macro" => {
                self.scopes.push(("macro", Vec::new()));
                let args = rest.split_once('(').map_or("", |(_, a)| a);
                args.split([',', ')']).for_each(|a| self.bind(a.split('=').next().unwrap_or(a), None));
            }
            "endmacro" => self.close("macro"),
            "set" => {
                if let Some((names, value)) = rest.split_once('=') {
                    self.expression(value, true);
                    names.split(',').for_each(|n| self.bind(n, None));
                } else {
                    self.bind(rest, None);
                }
            }
            "if" | "elif" => self.expression(rest, false),
            "extends" | "block" | "load" | "import" | "from" | "call" | "static" | "trans" | "translate" | "blocktrans" | "blocktranslate" | "filter" | "autoescape" | "now" | "comment" => {}
            w if w.starts_with("end") => {}
            _ => {
                // `{% url 'x' as link %}`
                let (rest, name) = rest.rsplit_once(" as ").map_or((rest, None), |(r, n)| (r, Some(n)));
                self.expression(rest, true);
                if let Some(name) = name {
                    self.bind(name, None);
                }
            }
        }
    }

    /// The names that `{% with a=b c=d %}` gives.
    fn assigned(&mut self, s: &str) {
        let c: Vec<char> = s.chars().collect();
        for (i, _) in c.iter().enumerate().filter(|(_, c)| **c == '=') {
            let name: String = c[..i].iter().rev().skip_while(|c| c.is_whitespace()).take_while(|c| c.is_alphanumeric() || **c == '_').collect();
            self.bind(&name.chars().rev().collect::<String>(), None);
        }
        if let Some((_, name)) = s.rsplit_once(" as ") {
            self.bind(name, None);
        }
    }
}

/// The sample as JSON to edit.
pub fn sample(template: &str) -> String {
    let mut r = Reader { root: Node::default(), scopes: vec![("", Vec::new())] };
    let mut rest = template;
    while let Some(i) = rest.find('{') {
        rest = &rest[i + 1..];
        let (close, kind) = match rest.as_bytes().first() {
            Some(b'{') => ("}}", '{'),
            Some(b'%') => ("%}", '%'),
            Some(b'#') => ("#}", '#'),
            _ => continue,
        };
        let Some(end) = rest[1..].find(close) else { continue };
        let inside = rest[1..1 + end].trim_matches(['-', '+']).trim();
        rest = &rest[1 + end + 2..];
        match kind {
            '{' => r.expression(inside, true),
            '%' => {
                let word = inside.split_whitespace().next().unwrap_or("");
                if ["raw", "verbatim", "comment"].contains(&word) {
                    // What is inside is not the template's.
                    rest = rest.find(&format!("end{word}")).map_or("", |i| &rest[i..]);
                    continue;
                }
                r.tag(inside);
            }
            _ => {}
        }
    }
    let v = if r.root.fields.is_empty() { json!({}) } else { r.root.value("") };
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(t: &str) -> Value {
        serde_json::from_str(&sample(t)).unwrap()
    }

    #[test]
    fn names_loops_and_conditions() {
        let t = r#"{% extends "base.html" %}{% load static %}
            <h1>{{ page.title|upper|default:site_name }}</h1>
            {% if user.is_staff and beta %}{{ user.email }}{% endif %}
            {% for o in orders %}{{ o.id }} {{ loop.index }} {{ forloop.counter }}{% for l in o.lines %}{{ l.product.name }}{% endfor %}{% endfor %}
            {{ o }}"#;
        let v = of(t);
        assert_eq!(v["page"]["title"], "title");
        assert_eq!(v["site_name"], "site name");
        assert_eq!(v["user"], json!({"is_staff": true, "email": "name@example.com"}));
        assert_eq!(v["beta"], true);
        assert_eq!(v["orders"], json!([{"id": 1, "lines": [{"product": {"name": "name"}}, {"product": {"name": "name"}}]}, {"id": 1, "lines": [{"product": {"name": "name"}}, {"product": {"name": "name"}}]}]));
        assert_eq!(v["o"], "o", "after the loop the name is another one");
        assert!(v.get("loop").is_none() && v.get("forloop").is_none());
    }

    #[test]
    fn what_the_template_makes_itself_is_no_data() {
        let t = "{% set total = cart.sum %}{{ total }}{% with a=b.c %}{{ a }}{% endwith %}{% macro f(x, y=1) %}{{ x }}{{ y }}{% endmacro %}{{ f(z) }}{% url 'n' item.pk as link %}{{ link }}";
        assert_eq!(of(t), json!({"cart": {"sum": "sum"}, "b": {"c": "c"}, "z": "z", "item": {"pk": 1}}));
    }

    #[test]
    fn pairs_lists_methods_and_tests() {
        let t = "{% for k, v in prices.items() %}{{ k }}{{ v }}{% endfor %}{% for a in tags %}{{ a }}{% endfor %}{% for i in range(3) %}{{ i }}{% endfor %}\
                 {% if x is not defined %}{% endif %}{{ user.get_name() }}{{ rows.0.name }}{{ d['k'].z }}{{ 'a.b' }}{{ 1.5 }}{{ g(h=i) }}";
        let v = of(t);
        assert_eq!(v["prices"], json!({"key": "value"}));
        assert_eq!(v["tags"], json!(["tag", "tag"]));
        assert_eq!(v["rows"][0]["name"], "name");
        assert_eq!(v["i"], "i");
        for no in ["range", "defined", "k", "z", "a", "g", "h"] {
            assert!(v.get(no).is_none(), "{no} in {v}");
        }
        assert!(v["user"].get("get_name").is_none());
    }

    #[test]
    fn broken_and_foreign_text() {
        assert_eq!(of(""), json!({}));
        assert_eq!(of("no template { x } {{ open"), json!({}));
        assert_eq!(of("{% raw %}{{ a }}{% endraw %}{# {{ b }} #}{% comment %}{{ c }}{% endcomment %}{{ ім'я }}{{ назва }}"), json!({"ім": "ім", "назва": "назва"}));
        of("{% for %}{% for x in %}{% endfor %}{% endfor %}{% endwith %}{{ | }}{{ .. }}{{ a.b.c.d.e.f.g.h.i.j.k.l.m.n.o }}{{ \"\\ }}");
        of(&"{% for a in a %}".repeat(5000));
    }
}
