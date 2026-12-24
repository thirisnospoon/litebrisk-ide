//! Documentation strings: a stub with everything the code says about a function or class
//! (parameters, types, defaults, what it returns, yields and raises, attributes), bringing an
//! existing one up to date without touching what people wrote, and parameters that do not
//! match. Descriptions are never made up: they stay empty.

use crate::intentions::{line_start, src, unit, Returned};
use crate::refactor::Edit;
use std::collections::BTreeMap;
use std::ops::Range;
use tree_sitter::{Node, Tree};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocStyle {
    Google,
    Numpy,
    Rest,
    Epytext,
    /// Text only: nothing is filled in.
    Plain,
}

impl DocStyle {
    /// The most frequent of [`style_counts`].
    pub fn of_counts(counts: [usize; 4]) -> Option<DocStyle> {
        const ALL: [DocStyle; 4] = [DocStyle::Google, DocStyle::Numpy, DocStyle::Rest, DocStyle::Epytext];
        // The first of equal ones.
        (0..4).rev().max_by_key(|&i| counts[i]).filter(|&i| counts[i] > 0).map(|i| ALL[i])
    }
}

/// What a documentation string can tell about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Param,
    Return,
    Yield,
    Raise,
    Attribute,
    /// A section or field of another kind (Examples, Notes): it only ends the one before.
    Other,
}

const GOOGLE: &[(&str, Kind)] = &[
    ("Args", Kind::Param),
    ("Arguments", Kind::Param),
    ("Parameters", Kind::Param),
    ("Params", Kind::Param),
    ("Keyword Args", Kind::Param),
    ("Keyword Arguments", Kind::Param),
    ("Other Parameters", Kind::Param),
    ("Returns", Kind::Return),
    ("Return", Kind::Return),
    ("Yields", Kind::Yield),
    ("Yield", Kind::Yield),
    ("Raises", Kind::Raise),
    ("Attributes", Kind::Attribute),
    ("Example", Kind::Other),
    ("Examples", Kind::Other),
    ("Note", Kind::Other),
    ("Notes", Kind::Other),
    ("Warning", Kind::Other),
    ("Warnings", Kind::Other),
    ("Warns", Kind::Other),
    ("See Also", Kind::Other),
    ("References", Kind::Other),
    ("Todo", Kind::Other),
    ("Methods", Kind::Other),
];

/// The names after `:` or `@`.
const FIELDS: &[(&str, Kind)] = &[
    ("param", Kind::Param),
    ("parameter", Kind::Param),
    ("arg", Kind::Param),
    ("argument", Kind::Param),
    ("key", Kind::Param),
    ("keyword", Kind::Param),
    ("type", Kind::Param),
    ("return", Kind::Return),
    ("returns", Kind::Return),
    ("rtype", Kind::Return),
    ("yield", Kind::Yield),
    ("yields", Kind::Yield),
    ("ytype", Kind::Yield),
    ("raise", Kind::Raise),
    ("raises", Kind::Raise),
    ("except", Kind::Raise),
    ("exception", Kind::Raise),
    ("ivar", Kind::Attribute),
    ("cvar", Kind::Attribute),
    ("var", Kind::Attribute),
    ("vartype", Kind::Attribute),
];

// --- What the code says -------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
struct Param {
    /// Without stars.
    name: String,
    stars: &'static str,
    ty: Option<String>,
    /// The type is written in the signature, not guessed from the default.
    annotated: bool,
    /// `Some(None)`: there is one, too long to repeat.
    default: Option<Option<String>>,
    range: Range<usize>,
}

/// What a `return` or `yield` gives.
#[derive(Clone, Debug, Default, PartialEq)]
struct Value {
    ty: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct Facts {
    /// Of a class: those of its `__init__`.
    params: Vec<Param>,
    returns: Option<Value>,
    yields: Option<Value>,
    raises: Vec<String>,
    /// Of a class: name and type.
    attributes: Vec<(String, Option<String>)>,
    /// The type of the result is not in the code: worth asking a type checker.
    ask: bool,
}

fn kids(n: Node) -> Vec<Node> {
    let mut c = n.walk();
    n.named_children(&mut c).collect()
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").replace("[ ", "[").replace(", ]", "]").replace(" ]", "]")
}

/// An annotation as text; a quoted one without its quotes.
fn type_text(n: Node, text: &str) -> String {
    let t = one_line(src(n, text));
    let bare = ['"', '\''].iter().find_map(|q| t.strip_prefix(*q)?.strip_suffix(*q).filter(|i| !i.contains(*q)));
    bare.map_or(t.clone(), str::to_string)
}

fn literal_type(n: Node, text: &str) -> Option<&'static str> {
    Some(match n.kind() {
        "integer" => "int",
        "float" => "float",
        "true" | "false" => "bool",
        "string" | "concatenated_string" => {
            let s = src(n, text);
            let prefix = &s[..s.find(['"', '\'']).unwrap_or(0)];
            if prefix.contains(['b', 'B']) {
                "bytes"
            } else {
                "str"
            }
        }
        "list" | "list_comprehension" => "list",
        "dictionary" | "dictionary_comprehension" => "dict",
        "set" | "set_comprehension" => "set",
        "tuple" => "tuple",
        _ => return None,
    })
}

fn params_of(def: Node, text: &str) -> Vec<Param> {
    let Some(list) = def.child_by_field_name("parameters") else { return Vec::new() };
    let mut out = Vec::new();
    for p in kids(list) {
        let inner = if p.kind() == "typed_parameter" { p.named_child(0).unwrap_or(p) } else { p };
        let stars = match inner.kind() {
            "list_splat_pattern" => "*",
            "dictionary_splat_pattern" => "**",
            "identifier" | "default_parameter" | "typed_default_parameter" => "",
            _ => continue,
        };
        let name = match (p.child_by_field_name("name"), stars) {
            (Some(n), _) => n,
            (None, "") => inner,
            (None, _) => match inner.named_child(0) {
                Some(n) => n,
                None => continue,
            },
        };
        let annotation = p.child_by_field_name("type").map(|t| type_text(t, text));
        let value = p.child_by_field_name("value");
        let shown = value.map(|v| Some(src(v, text)).filter(|s| !s.contains('\n') && s.chars().count() <= 60).map(str::to_string));
        out.push(Param {
            name: src(name, text).to_string(),
            stars,
            annotated: annotation.is_some(),
            ty: annotation.or_else(|| value.and_then(|v| literal_type(v, text)).map(str::to_string)),
            default: shown,
            range: name.byte_range(),
        });
    }
    // The instance or class a method is called on.
    let outer = def.parent().filter(|p| p.kind() == "decorated_definition");
    let fixed = outer.is_some_and(|o| kids(o).iter().any(|d| d.kind() == "decorator" && src(*d, text).trim_start_matches('@').trim() == "staticmethod"));
    let method = outer.unwrap_or(def).parent().and_then(|b| b.parent()).is_some_and(|c| c.kind() == "class_definition");
    if method && !fixed && out.first().is_some_and(|p| p.stars.is_empty()) {
        out.remove(0);
    }
    out
}

/// Statements that belong to the function itself, in order: not those of functions and
/// classes in it.
fn own<'t>(n: Node<'t>, f: &mut impl FnMut(Node<'t>)) {
    for k in kids(n) {
        if !matches!(k.kind(), "function_definition" | "class_definition" | "lambda") {
            f(k);
            own(k, f);
        }
    }
}

/// `Name` or `module.Name` of the class in `raise Name(…)`, `except Name`.
fn exception_name(n: Node, text: &str) -> Option<String> {
    let n = if n.kind() == "call" { n.child_by_field_name("function")? } else { n };
    matches!(n.kind(), "identifier" | "attribute").then(|| one_line(src(n, text)))
}

/// The classes an `except` clause names, and the name it binds.
fn handler(clause: Node, text: &str) -> (Vec<String>, Option<String>) {
    let mut names = Vec::new();
    let mut bound = None;
    let mut todo: Vec<Node> = kids(clause).into_iter().take_while(|k| k.kind() != "block").collect();
    todo.reverse();
    while let Some(n) = todo.pop() {
        match n.kind() {
            "as_pattern" => {
                bound = n.child_by_field_name("alias").map(|a| src(a, text).to_string());
                todo.extend(n.named_child(0));
            }
            "tuple" | "parenthesized_expression" => todo.extend(kids(n).into_iter().rev()),
            _ => names.extend(exception_name(n, text)),
        }
    }
    (names, bound)
}

/// The exceptions that leave the function through a `raise` in it.
fn raises_of(body: Node, text: &str) -> Vec<String> {
    let mut found = Vec::new();
    own(body, &mut |n| {
        if n.kind() != "raise_statement" {
            return;
        }
        // The handler around it, and the `except` clauses that would catch it.
        let (mut inside, mut catchers) = (None, Vec::new());
        let mut at = n;
        while let Some(p) = at.parent().filter(|_| at != body) {
            if matches!(p.kind(), "except_clause" | "except_group_clause") && inside.is_none() {
                inside = Some(handler(p, text));
            }
            if p.kind() == "try_statement" && p.child_by_field_name("body") == Some(at) {
                catchers.extend(kids(p).into_iter().filter(|k| k.kind() == "except_clause").map(|k| handler(k, text).0));
            }
            at = p;
        }
        let what = n.named_child(0).filter(|k| k.kind() != "comment");
        let names = match (what.and_then(|w| exception_name(w, text)), inside) {
            // `raise`, or `raise e` of the handler.
            (None, Some((names, _))) if what.is_none() => names,
            (Some(name), Some((names, Some(bound)))) if name == bound => names,
            (Some(name), _) if name.rsplit('.').next().is_some_and(|l| l.starts_with(char::is_uppercase)) => vec![name],
            _ => Vec::new(),
        };
        for name in names {
            let caught = catchers.iter().any(|c| c.is_empty() || c.iter().any(|c| *c == name || c == "Exception" || c == "BaseException"));
            if !caught && !found.contains(&name) {
                found.push(name);
            }
        }
    });
    found
}

/// `Base[a, b[c]]` → `Base` and its arguments.
fn generic(ty: &str) -> (&str, Vec<&str>) {
    let Some((base, rest)) = ty.split_once('[') else { return (ty, Vec::new()) };
    let Some(inner) = rest.strip_suffix(']') else { return (ty, Vec::new()) };
    let (mut depth, mut from, mut args) = (0usize, 0, Vec::new());
    for (i, c) in inner.char_indices() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                args.push(inner[from..i].trim());
                from = i + 1;
            }
            _ => {}
        }
    }
    args.push(inner[from..].trim());
    (base.rsplit('.').next().unwrap_or(base), args)
}

/// `result`: the type a type checker gives, for a function without an annotation.
fn facts(def: Node, text: &str, result: Option<&str>) -> Facts {
    let Some(body) = def.child_by_field_name("body") else { return Facts::default() };
    if def.kind() == "class_definition" {
        let init = kids(body)
            .into_iter()
            .map(|m| m.child_by_field_name("definition").unwrap_or(m))
            .find(|m| m.kind() == "function_definition" && m.child_by_field_name("name").is_some_and(|n| src(n, text) == "__init__"));
        let params = init.map(|i| params_of(i, text)).unwrap_or_default();
        return Facts { attributes: attributes_of(body, init, &params, text), params, ..Default::default() };
    }
    let (mut gives, mut yields) = (Vec::new(), false);
    own(body, &mut |n| match n.kind() {
        "return_statement" => gives.push(n),
        "yield" => yields = true,
        _ => {}
    });
    let annotation = def.child_by_field_name("return_type").map(|t| type_text(t, text));
    let known = annotation.clone().or_else(|| result.map(one_line));
    let returns_value = gives.iter().any(|r| r.named_child(0).is_some_and(|v| v.kind() != "none"));
    let mut f = Facts { params: params_of(def, text), raises: raises_of(body, text), ..Default::default() };
    if yields {
        let (base, args) = known.as_deref().map(generic).unwrap_or_default();
        let made = matches!(base, "Generator" | "AsyncGenerator" | "Iterator" | "AsyncIterator" | "Iterable" | "AsyncIterable");
        f.yields = Some(Value { ty: args.first().filter(|_| made).map(|t| t.to_string()) });
        if returns_value {
            f.returns = Some(Value { ty: args.get(2).filter(|_| base == "Generator").map(|t| t.to_string()) });
        }
        f.ask = known.is_none();
        return f;
    }
    let nothing = |t: &str| matches!(t.rsplit('.').next(), Some("None" | "NoReturn" | "Never"));
    match known {
        Some(t) if nothing(&t) => {}
        Some(t) => f.returns = Some(Value { ty: Some(t) }),
        None if returns_value => {
            let mut types: Vec<String> = Vec::new();
            for r in crate::intentions::returns_in(body, text) {
                match r {
                    Returned::Known(t) if !types.contains(&t) => types.push(t),
                    Returned::Known(_) => {}
                    _ => f.ask = true,
                }
            }
            types.sort_by_key(|t| t == "None");
            f.returns = Some(Value { ty: (!f.ask).then(|| types.join(" | ")) });
        }
        None => {}
    }
    f
}

/// The public names set in the class's body and on `self` in `__init__`.
fn attributes_of(body: Node, init: Option<Node>, params: &[Param], text: &str) -> Vec<(String, Option<String>)> {
    let mut out: Vec<(String, Option<String>)> = Vec::new();
    let mut add = |a: Node, name: &str| {
        if name.starts_with('_') {
            return;
        }
        let right = a.child_by_field_name("right");
        let passed = || right.filter(|r| r.kind() == "identifier").and_then(|r| params.iter().find(|p| p.stars.is_empty() && p.name == src(r, text))?.ty.clone());
        let ty = a.child_by_field_name("type").map(|t| type_text(t, text)).or_else(|| right.and_then(|r| literal_type(r, text)).map(str::to_string)).or_else(passed);
        match out.iter_mut().find(|(n, _)| n == name) {
            Some((_, old)) => *old = old.take().or(ty),
            None => out.push((name.to_string(), ty)),
        }
    };
    for m in kids(body) {
        let Some(a) = m.named_child(0).filter(|a| m.kind() == "expression_statement" && a.kind() == "assignment") else { continue };
        if let Some(l) = a.child_by_field_name("left").filter(|l| l.kind() == "identifier") {
            add(a, src(l, text));
        }
    }
    if let Some(b) = init.and_then(|i| i.child_by_field_name("body")) {
        own(b, &mut |a| {
            let left = a.child_by_field_name("left").filter(|l| a.kind() == "assignment" && l.kind() == "attribute");
            if let Some(l) = left.filter(|l| l.child_by_field_name("object").is_some_and(|o| src(o, text) == "self")) {
                add(a, l.child_by_field_name("attribute").map_or("", |n| src(n, text)));
            }
        });
    }
    out
}

// --- What the documentation string says ---------------------------------------------------

/// A documentation string in the text: the quotes and what is between them.
#[derive(Clone, Debug)]
struct Quoted {
    open: Range<usize>,
    content: Range<usize>,
    close: Range<usize>,
}

fn docstring_node<'t>(def: Node<'t>) -> Option<Node<'t>> {
    let first = kids(def.child_by_field_name("body")?).into_iter().find(|k| k.kind() != "comment")?;
    first.named_child(0).filter(|s| first.kind() == "expression_statement" && s.kind() == "string")
}

fn quoted(def: Node, text: &str) -> Option<Quoted> {
    let s = docstring_node(def)?;
    let t = src(s, text);
    let q = t.find(['"', '\''])?;
    if t[..q].contains(['f', 'F', 'b', 'B', 't', 'T']) {
        return None;
    }
    let n = if t[q..].starts_with("\"\"\"") || t[q..].starts_with("'''") { 3 } else { 1 };
    let (a, z) = (s.start_byte() + q + n, s.end_byte().checked_sub(n)?);
    (a <= z && text[z..].starts_with(&t[q..q + n])).then(|| Quoted { open: s.start_byte()..a, content: a..z, close: z..s.end_byte() })
}

/// Something documented: a parameter, an exception, the result.
#[derive(Clone, Debug)]
struct Entry {
    kind: Kind,
    /// A field that only gives the type (`:type x:`, `:rtype:`).
    type_only: bool,
    /// Without stars; several in NumPy's `a, b : int`.
    names: Vec<(String, Range<usize>)>,
    ty: Option<Range<usize>>,
    /// From the start of its first line to the end of its last one with text.
    lines: Range<usize>,
    /// Somebody wrote a description.
    written: bool,
}

#[derive(Clone, Debug)]
struct Section {
    kind: Kind,
    lines: Range<usize>,
}

struct Doc {
    style: DocStyle,
    entries: Vec<Entry>,
    /// Google's and NumPy's.
    sections: Vec<Section>,
}

/// A line of the documentation string: its bytes without the line break, its indentation in
/// bytes, its text.
struct Line<'a> {
    range: Range<usize>,
    indent: usize,
    text: &'a str,
}

fn lines<'a>(text: &'a str, content: &Range<usize>) -> Vec<Line<'a>> {
    let mut at = content.start;
    let mut out = Vec::new();
    for l in text[content.clone()].split('\n') {
        let t = l.trim();
        out.push(Line { range: at..at + l.trim_end().len(), indent: l.len() - l.trim_start().len(), text: t });
        at += l.len() + 1;
    }
    out
}

fn is_rule(l: &Line) -> bool {
    l.text.len() >= 3 && l.text.bytes().all(|b| b == b'-')
}

fn named<'k>(table: &'k [(&str, Kind)], name: &str) -> Option<&'k (&'k str, Kind)> {
    table.iter().find(|(n, _)| n.eq_ignore_ascii_case(name))
}

/// `:param int x: text` or `@param x: text`: the field's name, its argument and where the
/// text begins.
fn field(l: &str, mark: char) -> Option<(&str, &str, usize)> {
    let rest = l.strip_prefix(mark)?;
    let end = rest.find(':')?;
    let (name, arg) = rest[..end].split_once(char::is_whitespace).unwrap_or((&rest[..end], ""));
    named(FIELDS, name).map(|_| (name, arg.trim(), 1 + end + 1))
}

/// Which style a documentation string is in, when it shows.
fn style_of(text: &str, content: &Range<usize>) -> Option<DocStyle> {
    let ls = lines(text, content);
    for (i, l) in ls.iter().enumerate() {
        if field(l.text, ':').is_some() {
            return Some(DocStyle::Rest);
        }
        if field(l.text, '@').is_some() {
            return Some(DocStyle::Epytext);
        }
        if named(GOOGLE, l.text).is_some() && ls.get(i + 1).is_some_and(is_rule) {
            return Some(DocStyle::Numpy);
        }
        if l.text.strip_suffix(':').and_then(|n| named(GOOGLE, n)).is_some_and(|k| k.1 != Kind::Other) && ls.get(i + 1).is_some_and(|n| n.indent > l.indent || n.text.is_empty()) {
            return Some(DocStyle::Google);
        }
    }
    None
}

/// Whether text is a type and not words about one.
fn looks_like_type(t: &str) -> bool {
    let mut depth = 0i32;
    let b = t.as_bytes();
    !t.is_empty()
        && t.char_indices().all(|(i, c)| match c {
            '[' | '(' => {
                depth += 1;
                true
            }
            ']' | ')' => {
                depth -= 1;
                depth >= 0
            }
            ' ' => depth > 0 || i > 0 && b[i - 1] == b'|' || b.get(i + 1) == Some(&b'|'),
            ',' => depth > 0,
            _ => c.is_alphanumeric() || matches!(c, '_' | '.' | '|' | '"' | '\''),
        })
        && depth == 0
}

/// The first `:` outside brackets.
fn colon(t: &str) -> Option<usize> {
    let mut depth = 0i32;
    t.char_indices().find(|&(_, c)| {
        match c {
            '[' | '(' | '{' => depth += 1,
            ']' | ')' | '}' => depth -= 1,
            _ => {}
        }
        c == ':' && depth <= 0
    }).map(|(i, _)| i)
}

/// A name with its stars taken off, and where the name itself is. `at`: where `t` begins.
fn bare(t: &str, at: usize) -> Option<(String, Range<usize>)> {
    let t = t.trim_end();
    let n = t.trim_start().trim_start_matches(['*', '\\', '`']);
    let from = at + t.len() - n.len();
    let n = n.trim_end_matches('`');
    let ok = !n.is_empty() && n.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'));
    ok.then(|| (n.to_string(), from..from + n.len()))
}

/// Words other than the default the stub writes itself.
fn is_written(description: &str) -> bool {
    let d = description.trim();
    !d.is_empty() && !(d.starts_with("Defaults to ") && !d.contains(". "))
}

fn parse_doc(text: &str, content: &Range<usize>, style: DocStyle) -> Doc {
    let ls = lines(text, content);
    // The first line begins after the quotes: the others say what the margin is.
    let margin = ls.iter().skip(1).filter(|l| !l.text.is_empty()).map(|l| l.indent).min().unwrap_or(0);
    let at_margin = |i: usize| i == 0 || ls[i].indent <= margin;
    let start = |i: usize| ls[i].range.start + if i == 0 { 0 } else { ls[i].indent };
    let mut doc = Doc { style, entries: Vec::new(), sections: Vec::new() };
    // The last line with text before `to`, which is after line `i`.
    let last_text = |i: usize, to: usize| (i..to).rev().find(|&k| !ls[k].text.is_empty()).unwrap_or(i);
    let description = |i: usize, to: usize, first: &str| {
        let more: Vec<&str> = (i + 1..=last_text(i, to)).map(|k| ls[k].text).collect();
        is_written(first) || more.iter().any(|m| is_written(m))
    };
    match style {
        DocStyle::Plain => {}
        DocStyle::Rest | DocStyle::Epytext => {
            let mark = if style == DocStyle::Rest { ':' } else { '@' };
            let mut i = 0;
            while i < ls.len() {
                let Some((name, arg, desc)) = field(ls[i].text, mark) else {
                    i += 1;
                    continue;
                };
                let mut to = i + 1;
                while to < ls.len() && !ls[to].text.is_empty() && ls[to].indent > ls[i].indent.max(margin) {
                    to += 1;
                }
                let kind = named(FIELDS, name).map_or(Kind::Other, |f| f.1);
                let type_only = matches!(name, "type" | "rtype" | "ytype" | "vartype");
                let first = &ls[i].text[desc..];
                let line = start(i);
                let arg_at = line + 1 + name.len() + (ls[i].text[1 + name.len()..].len() - ls[i].text[1 + name.len()..].trim_start().len());
                // `:param int x:`.
                let (inline, plain, plain_at) = match arg.rsplit_once(char::is_whitespace) {
                    Some((t, n)) if matches!(kind, Kind::Param | Kind::Attribute) => (Some(arg_at..arg_at + t.trim_end().len()), n, arg_at + arg.len() - n.len()),
                    _ => (None, arg, arg_at),
                };
                let value = first.trim();
                let value_at = line + desc + (first.len() - first.trim_start().len());
                doc.entries.push(Entry {
                    kind,
                    type_only,
                    names: bare(plain, plain_at).into_iter().collect(),
                    ty: if type_only { Some(value_at..value_at + value.len()) } else { inline },
                    lines: ls[i].range.start..ls[last_text(i, to)].range.end,
                    written: !type_only && description(i, to, first),
                });
                i = to;
            }
        }
        DocStyle::Google | DocStyle::Numpy => {
            let numpy = style == DocStyle::Numpy;
            let header = |i: usize| -> Option<Kind> {
                if !at_margin(i) {
                    return None;
                }
                if numpy {
                    let ruled = ls.get(i + 1).is_some_and(is_rule) && !ls[i].text.is_empty();
                    return ruled.then(|| named(GOOGLE, ls[i].text).map_or(Kind::Other, |k| k.1));
                }
                ls[i].text.strip_suffix(':').and_then(|n| named(GOOGLE, n)).map(|k| k.1)
            };
            let mut i = 0;
            while i < ls.len() {
                let Some(kind) = header(i) else {
                    i += 1;
                    continue;
                };
                let first = i + if numpy { 2 } else { 1 };
                let mut to = first;
                while to < ls.len() && header(to).is_none() && (numpy || ls[to].text.is_empty() || !at_margin(to)) {
                    to += 1;
                }
                doc.sections.push(Section { kind, lines: ls[i].range.start..ls[last_text(first - 1, to)].range.end });
                let entry_indent = (first..to).find(|&k| !ls[k].text.is_empty()).map(|k| ls[k].indent);
                let starts: Vec<usize> = (first..to).filter(|&k| kind != Kind::Other && !ls[k].text.is_empty() && Some(ls[k].indent) == entry_indent).collect();
                for (n, &k) in starts.iter().enumerate() {
                    // One text about the result, over several lines.
                    if n > 0 && !numpy && matches!(kind, Kind::Return | Kind::Yield) {
                        break;
                    }
                    let to = starts.get(n + 1).copied().filter(|_| numpy || !matches!(kind, Kind::Return | Kind::Yield)).unwrap_or(to);
                    let (t, at) = (ls[k].text, start(k));
                    let mut e = Entry { kind, type_only: false, names: Vec::new(), ty: None, lines: ls[k].range.start..ls[last_text(k, to)].range.end, written: false };
                    match (kind, numpy) {
                        (Kind::Return | Kind::Yield, true) => {
                            let ty = colon(t).map_or(0, |c| c + 1);
                            let from = ty + t[ty..].len() - t[ty..].trim_start().len();
                            e.ty = Some(at + from..at + t.len());
                            e.written = description(k, to, "");
                        }
                        (Kind::Return | Kind::Yield, false) => {
                            let ty = colon(t).filter(|&c| looks_like_type(&t[..c]));
                            e.ty = ty.map(|c| at..at + c);
                            e.written = description(k, to, &t[ty.map_or(0, |c| c + 1)..]);
                        }
                        (Kind::Raise, true) => {
                            e.names.extend(bare(t, at));
                            e.written = description(k, to, "");
                        }
                        (_, true) => {
                            let c = colon(t);
                            let mut from = 0;
                            for part in t[..c.unwrap_or(t.len())].split(',') {
                                let lead = part.len() - part.trim_start().len();
                                e.names.extend(bare(&part[lead..], at + from + lead));
                                from += part.len() + 1;
                            }
                            e.ty = c.map(|c| at + c + 1 + (t[c + 1..].len() - t[c + 1..].trim_start().len())..at + t.len()).filter(|r| r.start < r.end);
                            e.written = description(k, to, "");
                        }
                        (_, false) => {
                            let c = colon(t);
                            let head = &t[..c.unwrap_or(t.len())];
                            // `name (type)`.
                            let split = head.find('(').filter(|_| head.trim_end().ends_with(')'));
                            e.names.extend(bare(&head[..split.unwrap_or(head.len())], at));
                            e.ty = split.map(|s| at + s + 1..at + head.trim_end().len() - 1);
                            e.written = description(k, to, c.map_or("", |c| &t[c + 1..]));
                        }
                    }
                    doc.entries.push(e);
                }
                i = to.max(i + 1);
            }
        }
    }
    doc
}

// --- Writing ------------------------------------------------------------------------------

/// The indentation inside a documentation string: of its lines, and one step more.
struct Margin<'a> {
    base: &'a str,
    step: &'a str,
}

fn param_lines(p: &Param, style: DocStyle, m: &Margin) -> Vec<String> {
    let (b, s) = (m.base, m.step);
    let shown = p.default.as_ref().and_then(|d| d.as_deref());
    let says = |quote: &str| shown.map(|d| format!("Defaults to {quote}{d}{quote}.")).unwrap_or_default();
    let ty = p.ty.as_deref();
    match style {
        DocStyle::Google => {
            let ty = ty.map(|t| if p.default.is_some() { format!(" ({t}, optional)") } else { format!(" ({t})") }).unwrap_or_default();
            vec![format!("{b}{s}{}{}{ty}: {}", p.stars, p.name, says(""))]
        }
        DocStyle::Numpy => {
            let extra = match (&p.default, shown) {
                (None, _) => None,
                (_, Some(d)) if d != "None" => Some(format!("default {d}")),
                _ => Some("optional".to_string()),
            };
            let about: Vec<String> = ty.map(str::to_string).into_iter().chain(extra).collect();
            let about = if about.is_empty() { String::new() } else { format!(" : {}", about.join(", ")) };
            vec![format!("{b}{}{}{about}", p.stars, p.name)]
        }
        DocStyle::Rest | DocStyle::Epytext => {
            let (c, quote) = if style == DocStyle::Rest { (':', "``") } else { ('@', "") };
            let mut v = vec![format!("{b}{c}param {}: {}", p.name, says(quote))];
            v.extend(ty.map(|t| format!("{b}{c}type {}: {t}", p.name)));
            v
        }
        DocStyle::Plain => Vec::new(),
    }
}

fn attribute_lines((name, ty): &(String, Option<String>), style: DocStyle, m: &Margin) -> Vec<String> {
    let (b, s) = (m.base, m.step);
    let c = if style == DocStyle::Rest { ':' } else { '@' };
    match (style, ty) {
        (DocStyle::Google, Some(t)) => vec![format!("{b}{s}{name} ({t}): ")],
        (DocStyle::Google, None) => vec![format!("{b}{s}{name}: ")],
        (DocStyle::Numpy, Some(t)) => vec![format!("{b}{name} : {t}")],
        (DocStyle::Numpy, None) => vec![format!("{b}{name}")],
        (DocStyle::Plain, _) => Vec::new(),
        (_, ty) => {
            let word = if style == DocStyle::Rest { "vartype" } else { "type" };
            let mut v = vec![format!("{b}{c}ivar {name}: ")];
            v.extend(ty.as_ref().map(|t| format!("{b}{c}{word} {name}: {t}")));
            v
        }
    }
}

fn value_lines(kind: Kind, v: &Value, style: DocStyle, m: &Margin) -> Vec<String> {
    let (b, s) = (m.base, m.step);
    let ty = v.ty.as_deref();
    match style {
        DocStyle::Google => vec![ty.map_or(format!("{b}{s}"), |t| format!("{b}{s}{t}: "))],
        DocStyle::Numpy => vec![ty.map_or(String::new(), |t| format!("{b}{t}"))],
        DocStyle::Rest => {
            let (word, type_word) = if kind == Kind::Return { ("return", "rtype") } else { ("yields", "ytype") };
            let mut v = vec![format!("{b}:{word}: ")];
            v.extend(ty.map(|t| format!("{b}:{type_word}: {t}")));
            v
        }
        DocStyle::Epytext => {
            let mut v = vec![format!("{b}@return: ")];
            v.extend(ty.map(|t| format!("{b}@rtype: {t}")));
            v
        }
        DocStyle::Plain => Vec::new(),
    }
}

fn raise_line(name: &str, style: DocStyle, m: &Margin) -> Vec<String> {
    let (b, s) = (m.base, m.step);
    vec![match style {
        DocStyle::Google => format!("{b}{s}{name}: "),
        DocStyle::Numpy => format!("{b}{name}"),
        DocStyle::Rest => format!("{b}:raises {name}: "),
        DocStyle::Epytext => format!("{b}@raise {name}: "),
        DocStyle::Plain => return Vec::new(),
    }]
}

/// The lines about one kind of thing under their heading.
fn section(kind: Kind, body: Vec<String>, style: DocStyle, m: &Margin) -> Vec<String> {
    let title = match kind {
        Kind::Param if style == DocStyle::Numpy => "Parameters",
        Kind::Param => "Args",
        Kind::Return => "Returns",
        Kind::Yield => "Yields",
        Kind::Raise => "Raises",
        Kind::Attribute => "Attributes",
        Kind::Other => return body,
    };
    let mut out = match style {
        DocStyle::Google => vec![format!("{}{title}:", m.base)],
        DocStyle::Numpy => vec![format!("{}{title}", m.base), format!("{}{}", m.base, "-".repeat(title.len()))],
        _ => Vec::new(),
    };
    out.extend(body);
    out
}

/// Everything in `f`, by kind.
fn all_parts(f: &Facts, class: bool, style: DocStyle, m: &Margin) -> Vec<(Kind, Vec<String>)> {
    let mut out = Vec::new();
    let mut add = |k, l: Vec<String>| {
        if !l.is_empty() {
            out.push((k, l));
        }
    };
    if class {
        add(Kind::Attribute, f.attributes.iter().flat_map(|a| attribute_lines(a, style, m)).collect());
        return out;
    }
    add(Kind::Param, f.params.iter().flat_map(|p| param_lines(p, style, m)).collect());
    for (k, v) in [(Kind::Return, &f.returns), (Kind::Yield, &f.yields)] {
        add(k, v.as_ref().map(|v| value_lines(k, v, style, m)).unwrap_or_default());
    }
    add(Kind::Raise, f.raises.iter().flat_map(|r| raise_line(r, style, m)).collect());
    out
}

/// The parts as text after a summary: a blank line first, and between Google's and NumPy's
/// sections.
fn stub(parts: Vec<(Kind, Vec<String>)>, style: DocStyle, m: &Margin) -> String {
    let sections = matches!(style, DocStyle::Google | DocStyle::Numpy);
    let mut out = String::new();
    for (i, (k, l)) in parts.into_iter().enumerate() {
        out += if i == 0 || sections { "\n\n" } else { "\n" };
        out += &section(k, l, style, m).join("\n");
    }
    out
}

/// A function or class a documentation string can be written for.
#[derive(Clone, Debug, PartialEq)]
pub struct DocTarget {
    pub name: String,
    /// The byte of its name: what to pass to [`doc_edits`], and where a type checker shows its
    /// result.
    pub at: usize,
    /// It has one with text in it.
    pub documented: bool,
    /// The type of the result is not written in the code.
    pub ask: bool,
}

/// Edits that write or update a documentation string.
#[derive(Clone, Debug, PartialEq)]
pub struct DocEdits {
    pub edits: Vec<Edit>,
    /// Where the summary goes, in the text after the edits; `None` when there is one.
    pub caret: Option<usize>,
}

fn is_def(n: &Node) -> bool {
    matches!(n.kind(), "function_definition" | "class_definition")
}

fn def_named(tree: &Tree, at: usize) -> Option<Node<'_>> {
    let n = tree.root_node().descendant_for_byte_range(at, at)?;
    n.parent().filter(|p| is_def(p) && p.child_by_field_name("name") == Some(n))
}

/// The function or class whose header or documentation string is at `byte`.
pub fn doc_target(tree: &Tree, text: &str, byte: usize) -> Option<DocTarget> {
    let mut n = tree.root_node().descendant_for_byte_range(byte, byte)?;
    // At the end of the header's line the caret is past its last token.
    if matches!(n.kind(), "module" | "block" | "class_definition" | "function_definition") && byte > 0 {
        n = text[..byte].char_indices().next_back().and_then(|(b, _)| tree.root_node().descendant_for_byte_range(b, b)).unwrap_or(n);
    }
    let def = loop {
        if is_def(&n) {
            break n;
        }
        n = n.parent()?;
    };
    let body = def.child_by_field_name("body")?;
    let header = text[line_start(text, byte)..byte].trim().is_empty() || byte < body.start_byte();
    let in_header = header && byte < body.start_byte() && !(body.start_position().row > def.start_position().row && line_start(text, byte) == line_start(text, body.start_byte()));
    let in_doc = docstring_node(def).is_some_and(|d| (d.start_byte()..=d.end_byte()).contains(&byte));
    if !in_header && !in_doc {
        return None;
    }
    // `def f(): pass` on one line has no place for it.
    if docstring_node(def).is_none() && body.start_position().row == body.prev_sibling().map_or(0, |c| c.end_position().row) {
        return None;
    }
    let name = def.child_by_field_name("name")?;
    let q = quoted(def, text);
    if docstring_node(def).is_some() && q.is_none() {
        return None;
    }
    Some(DocTarget {
        name: src(name, text).to_string(),
        at: name.start_byte(),
        documented: q.is_some_and(|q| !text[q.content].trim().is_empty()),
        ask: facts(def, text, None).ask,
    })
}

/// The change that gives the function or class at `at` (see [`DocTarget`]) a documentation
/// string with all that is known, or brings the one it has up to date. `result` is the type of
/// the result from a type checker. `None`: there is nothing to add.
pub fn doc_edits(tree: &Tree, text: &str, at: usize, style: DocStyle, result: Option<&str>) -> Option<DocEdits> {
    let def = def_named(tree, at)?;
    let f = facts(def, text, result);
    let class = def.kind() == "class_definition";
    let body = def.child_by_field_name("body")?;
    let step = unit(text, def, body);
    let Some(q) = quoted(def, text) else {
        if docstring_node(def).is_some() {
            return None;
        }
        let colon = body.prev_sibling().filter(|c| c.kind() == ":" || c.kind() == "comment")?;
        let line = colon.end_byte() + text[colon.end_byte()..].find('\n')? + 1;
        let base = crate::intentions::indent_at(text, body.start_byte());
        let m = Margin { base, step: &step };
        let filled = stub(all_parts(&f, class, style, &m), style, &m);
        let new = format!("{base}\"\"\"\n{base}{filled}\n{base}\"\"\"\n");
        return Some(DocEdits { edits: vec![(line..line, new)], caret: Some(line + base.len() + 4 + base.len()) });
    };
    let base = crate::intentions::indent_at(text, q.open.start);
    let m = Margin { base, step: &step };
    let content = &text[q.content.clone()];
    if content.trim().is_empty() {
        let parts = all_parts(&f, class, style, &m);
        if parts.is_empty() {
            return None;
        }
        let new = format!("\n{base}{}\n{base}", stub(parts, style, &m));
        return Some(DocEdits { edits: triple(&q, text, vec![(q.content.clone(), new)]), caret: Some(q.content.start + 1 + base.len()) });
    }
    let style = style_of(text, &q.content).unwrap_or(style);
    let doc = parse_doc(text, &q.content, style);
    let mut up = Update { text, doc: &doc, m: &m, end: q.content.start + content.trim_end().len(), edits: Vec::new(), added: BTreeMap::new() };
    if class {
        up.attributes(&f.attributes);
        if doc.entries.iter().any(|e| e.kind == Kind::Param) {
            up.params(&f.params);
        }
    } else {
        up.params(&f.params);
        up.value(Kind::Return, f.returns.as_ref());
        up.value(Kind::Yield, f.yields.as_ref());
        up.raises(&f.raises);
    }
    let edits = up.finish(&q);
    (!edits.is_empty()).then_some(DocEdits { edits, caret: None })
}

/// A string in single quotes gets triple ones when it grows to several lines.
fn triple(q: &Quoted, text: &str, mut edits: Vec<Edit>) -> Vec<Edit> {
    if q.close.len() == 1 && edits.iter().any(|e| e.1.contains('\n')) {
        let open = &text[q.open.clone()];
        edits.push((q.open.clone(), format!("{}\"\"\"", &open[..open.len() - 1])));
        edits.push((q.close.clone(), "\"\"\"".into()));
        edits.sort_by_key(|e| e.0.start);
    }
    edits
}

struct Update<'a> {
    text: &'a str,
    doc: &'a Doc,
    m: &'a Margin<'a>,
    /// The end of the last line with text.
    end: usize,
    edits: Vec<Edit>,
    /// Lines to add after the line that ends at this byte.
    added: BTreeMap<usize, String>,
}

impl Update<'_> {
    fn add(&mut self, at: usize, lines: &[String]) {
        let s = self.added.entry(at).or_default();
        for l in lines {
            s.push('\n');
            s.push_str(l);
        }
    }

    /// Where something about `name` ends: a parameter's `:type:` follows its `:param:`.
    fn end_of(&self, kind: Kind, name: &str) -> Option<usize> {
        let about = |e: &&Entry| e.kind == kind && e.names.iter().any(|(n, _)| n == name);
        self.doc.entries.iter().filter(about).map(|e| e.lines.end).max()
    }

    /// Lines of a kind the documentation string has nothing about yet: after what comes
    /// before that kind, else before what comes after it, else at the end.
    fn add_kind(&mut self, kind: Kind, lines: Vec<String>) {
        if lines.is_empty() {
            return;
        }
        let sections = matches!(self.doc.style, DocStyle::Google | DocStyle::Numpy);
        let spans: Vec<(Kind, Range<usize>)> = if sections {
            self.doc.sections.iter().map(|s| (s.kind, s.lines.clone())).collect()
        } else {
            self.doc.entries.iter().map(|e| (e.kind, e.lines.clone())).collect()
        };
        let before = spans.iter().filter(|(k, _)| *k < kind).map(|(_, r)| r.end).max();
        let after = || {
            let first = spans.iter().filter(|(k, _)| *k > kind).map(|(_, r)| r.start).min()?;
            // Text above it; without any it cannot go there.
            let above = self.text[..first].trim_end();
            (above.ends_with(|c: char| c != '"' && c != '\'')).then_some(above.len())
        };
        let next_to_field = !sections && before.is_some();
        let at = before.or_else(after).unwrap_or(self.end);
        let mut all = if next_to_field { Vec::new() } else { vec![String::new()] };
        // Other lines may already be added there, a blank line apart.
        if !sections && self.added.get(&at).is_some_and(|s| s.starts_with("\n\n")) {
            all.clear();
        }
        all.extend(section(kind, lines, self.doc.style, self.m));
        self.add(at, &all);
    }

    /// The type a person or an earlier update wrote, replaced when the code says another one.
    fn retype(&mut self, range: &Range<usize>, ty: &str) {
        let old = &self.text[range.clone()];
        // `int, optional`, `int, default 3`.
        let base = old.split(", optional").next().and_then(|t| t.split(", default").next()).unwrap_or(old).trim_end();
        if looks_like_type(base) && one_line(base) != ty {
            self.edits.push((range.start..range.start + base.len(), ty.to_string()));
        }
    }

    fn params(&mut self, params: &[Param]) {
        let documented: Vec<&Entry> = self.doc.entries.iter().filter(|e| e.kind == Kind::Param && !e.type_only && !e.names.is_empty()).collect();
        let names: Vec<&str> = documented.iter().flat_map(|e| e.names.iter().map(|(n, _)| n.as_str())).collect();
        let known = |n: &str| params.iter().any(|p| p.name == n);
        // One that is gone where a new one stands between the same neighbours was renamed.
        let mut renamed: Vec<(&str, &str)> = Vec::new();
        for (i, p) in params.iter().enumerate().filter(|(_, p)| !names.contains(&p.name.as_str())) {
            let left = i.checked_sub(1).map(|k| params[k].name.as_str());
            let right = params.get(i + 1).map(|p| p.name.as_str());
            let place = left.map_or(Some(0), |l| names.iter().position(|n| *n == l).map(|k| k + 1));
            let old = place.and_then(|k| names.get(k)).filter(|o| !known(o));
            if let Some(old) = old.filter(|_| place.and_then(|k| names.get(k + 1)).copied() == right) {
                renamed.push((old, &p.name));
            }
        }
        for (old, new) in &renamed {
            for e in self.doc.entries.iter().filter(|e| e.kind == Kind::Param) {
                self.edits.extend(e.names.iter().filter(|(n, _)| n == old).map(|(_, r)| (r.clone(), new.to_string())));
            }
        }
        // Gone, and nobody wrote anything about it.
        for e in &documented {
            let gone = e.names.iter().all(|(n, _)| !known(n) && !renamed.iter().any(|(o, _)| o == n));
            if gone && !e.written && !params.iter().any(|p| p.stars == "**") {
                self.remove(&e.names[0].0);
            }
        }
        let mut fresh = Vec::new();
        // Added lines go after the parameter before them.
        let mut after: Option<usize> = None;
        for p in params {
            let shown = renamed.iter().find(|(_, n)| *n == p.name).map_or(p.name.as_str(), |(o, _)| o);
            if let Some(end) = self.end_of(Kind::Param, shown) {
                after = Some(end);
                if p.annotated {
                    let typed: Vec<Range<usize>> =
                        self.doc.entries.iter().filter(|e| e.kind == Kind::Param && matches!(&e.names[..], [(n, _)] if n == shown)).filter_map(|e| e.ty.clone()).collect();
                    for r in typed {
                        self.retype(&r, p.ty.as_deref().unwrap_or_default());
                    }
                }
                continue;
            }
            let lines = param_lines(p, self.doc.style, self.m);
            match after {
                Some(at) => self.add(at, &lines),
                None => fresh.extend(lines),
            }
        }
        if fresh.is_empty() {
            return;
        }
        match documented.first().map(|e| e.lines.start) {
            Some(first) if self.text[..first].ends_with('\n') => self.add(first - 1, &fresh),
            Some(_) => self.add(documented.last().map_or(self.end, |e| e.lines.end), &fresh),
            None => self.add_kind(Kind::Param, fresh),
        }
    }

    fn remove(&mut self, name: &str) {
        for e in self.doc.entries.iter().filter(|e| e.kind == Kind::Param && matches!(&e.names[..], [(n, _)] if n == name)) {
            self.edits.push(whole_lines(self.text, &e.lines));
        }
    }

    fn value(&mut self, kind: Kind, value: Option<&Value>) {
        let Some(v) = value else { return };
        // Epytext has no word for `yield`: it is documented as the result.
        let as_result = |e: &&Entry| e.kind == kind || self.doc.style == DocStyle::Epytext && kind == Kind::Yield && e.kind == Kind::Return;
        let found: Vec<Entry> = self.doc.entries.iter().filter(as_result).cloned().collect();
        if found.is_empty() && !self.doc.sections.iter().any(|s| s.kind == kind) {
            return self.add_kind(kind, value_lines(kind, v, self.doc.style, self.m));
        }
        if let ([e], Some(ty)) = (&found.iter().filter(|e| e.ty.is_some()).collect::<Vec<_>>()[..], &v.ty) {
            self.retype(e.ty.as_ref().unwrap_or(&(0..0)), ty);
        }
    }

    fn raises(&mut self, raises: &[String]) {
        let last = |n: &str| n.rsplit('.').next().unwrap_or(n).to_string();
        let had: Vec<String> = self.doc.entries.iter().filter(|e| e.kind == Kind::Raise).flat_map(|e| e.names.iter().map(|(n, _)| last(n))).collect();
        let new: Vec<String> = raises.iter().filter(|r| !had.contains(&last(r))).flat_map(|r| raise_line(r, self.doc.style, self.m)).collect();
        match self.doc.entries.iter().filter(|e| e.kind == Kind::Raise).map(|e| e.lines.end).max() {
            Some(end) => self.add(end, &new),
            None => self.add_kind(Kind::Raise, new),
        }
    }

    fn attributes(&mut self, attributes: &[(String, Option<String>)]) {
        let mut fresh = Vec::new();
        let mut after = None;
        for a in attributes {
            if let Some(end) = self.end_of(Kind::Attribute, &a.0) {
                after = Some(end);
                continue;
            }
            let lines = attribute_lines(a, self.doc.style, self.m);
            match after {
                Some(at) => self.add(at, &lines),
                None => fresh.extend(lines),
            }
        }
        match self.doc.entries.iter().find(|e| e.kind == Kind::Attribute).map(|e| e.lines.end) {
            Some(end) => self.add(end, &fresh),
            None => self.add_kind(Kind::Attribute, fresh),
        }
    }

    fn finish(mut self, q: &Quoted) -> Vec<Edit> {
        self.added.retain(|_, s| !s.is_empty());
        for (at, s) in std::mem::take(&mut self.added) {
            // The closing quotes go on a line of their own.
            if at == self.end && !self.text[at..q.content.end].contains('\n') {
                self.edits.push((at..q.content.end, format!("{s}\n{}", self.m.base)));
            } else {
                self.edits.push((at..at, s));
            }
        }
        self.edits.sort_by_key(|e| (e.0.start, e.0.end));
        triple(q, self.text, self.edits)
    }
}

/// Removes lines together with the line break before them.
fn whole_lines(text: &str, lines: &Range<usize>) -> Edit {
    let start = if text[..lines.start].ends_with('\n') { lines.start - 1 } else { lines.start };
    (start..lines.end, String::new())
}

// --- Parameters that do not match ---------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct DocProblem {
    /// The parameter in the signature, or the name in the documentation string.
    pub range: Range<usize>,
    pub name: String,
    /// Documented, but not a parameter (any more).
    pub unknown: bool,
}

fn problems_of(def: Node, text: &str, out: &mut Vec<DocProblem>) {
    let Some(q) = quoted(def, text) else { return };
    let Some(style) = style_of(text, &q.content) else { return };
    let doc = parse_doc(text, &q.content, style);
    let documented: Vec<&(String, Range<usize>)> = doc.entries.iter().filter(|e| e.kind == Kind::Param && !e.type_only).flat_map(|e| &e.names).collect();
    if documented.is_empty() {
        return;
    }
    let params = facts(def, text, None).params;
    if params.is_empty() && def.kind() == "class_definition" {
        return;
    }
    // `**kwargs` takes any name.
    if !params.iter().any(|p| p.stars == "**") {
        let unknown = documented.iter().filter(|(n, _)| !params.iter().any(|p| p.name == *n) && n != "self" && n != "cls");
        out.extend(unknown.map(|(n, r)| DocProblem { range: r.clone(), name: n.clone(), unknown: true }));
    }
    let missing = params.iter().filter(|p| p.stars.is_empty() && !p.name.starts_with('_') && !documented.iter().any(|(n, _)| *n == p.name));
    out.extend(missing.map(|p| DocProblem { range: p.range.clone(), name: p.name.clone(), unknown: false }));
}

fn each_def<'t>(tree: &'t Tree, f: &mut impl FnMut(Node<'t>)) {
    let mut todo = vec![tree.root_node()];
    while let Some(n) = todo.pop() {
        if is_def(&n) {
            f(n);
        }
        todo.extend(kids(n));
    }
}

/// Parameters missing in documentation strings that describe others, and documented ones that
/// do not exist.
pub fn doc_problems(tree: &Tree, text: &str) -> Vec<DocProblem> {
    let mut out = Vec::new();
    each_def(tree, &mut |d| problems_of(d, text, &mut out));
    out.sort_by_key(|p| p.range.start);
    out
}

/// Takes the documented parameter at `byte` out, when the function does not have it: its name
/// and the change.
pub fn remove_unknown_param(tree: &Tree, text: &str, byte: usize) -> Option<(String, Vec<Edit>)> {
    let mut found = None;
    let mut n = tree.root_node().descendant_for_byte_range(byte, byte)?;
    while found.is_none() {
        if is_def(&n) {
            let mut all = Vec::new();
            problems_of(n, text, &mut all);
            let row = line_start(text, byte);
            found = all.into_iter().find(|p| p.unknown && line_start(text, p.range.start) == row).map(|p| (n, p));
            break;
        }
        n = n.parent()?;
    }
    let (def, p) = found?;
    let q = quoted(def, text)?;
    let doc = parse_doc(text, &q.content, style_of(text, &q.content)?);
    let edits: Vec<Edit> = doc
        .entries
        .iter()
        .filter(|e| e.kind == Kind::Param && matches!(&e.names[..], [(n, _)] if *n == p.name))
        .map(|e| whole_lines(text, &e.lines))
        .collect();
    (!edits.is_empty()).then_some((p.name, edits))
}

/// Where the documentation string of the function whose name is at `at` tells about its
/// parameter `name`; for `__init__` the class's own is looked at too.
pub fn documented_param(tree: &Tree, text: &str, at: usize, name: &str) -> Vec<Range<usize>> {
    let Some(def) = def_named(tree, at) else { return Vec::new() };
    let outer = def.parent().filter(|p| p.kind() == "decorated_definition").unwrap_or(def);
    let class = outer.parent().and_then(|b| b.parent()).filter(|c| c.kind() == "class_definition" && def.child_by_field_name("name").is_some_and(|n| src(n, text) == "__init__"));
    let mut out = Vec::new();
    for d in std::iter::once(def).chain(class) {
        let Some(q) = quoted(d, text) else { continue };
        let Some(style) = style_of(text, &q.content) else { continue };
        let entries = parse_doc(text, &q.content, style).entries.into_iter().filter(|e| e.kind == Kind::Param);
        out.extend(entries.flat_map(|e| e.names).filter(|(n, _)| n == name).map(|(_, r)| r));
    }
    out
}

/// The text with the documented parameters of the function at `at` brought in line with its
/// signature: `dropped` ones are taken out, new ones added in their places. A documentation
/// string that says nothing about parameters stays as it is; `None` when nothing changes.
pub fn follow_signature(text: &str, at: usize, dropped: &[String]) -> Option<String> {
    let parsed = |t: &str| crate::parse_full(crate::Lang::Python, t, None);
    let tree = parsed(text)?;
    let q = quoted(def_named(&tree, at)?, text)?;
    let style = style_of(text, &q.content)?;
    let doc = parse_doc(text, &q.content, style);
    let documented: Vec<&Entry> = doc.entries.iter().filter(|e| e.kind == Kind::Param).collect();
    if documented.is_empty() {
        return None;
    }
    let gone = |e: &&&Entry| !e.names.is_empty() && e.names.iter().all(|(n, _)| dropped.contains(n));
    let mut out = text.to_string();
    let lines: Vec<Range<usize>> = if documented.iter().all(|e| gone(&e)) && !doc.sections.is_empty() {
        // With the blank lines behind it: those before it stay.
        let to_next = |end: usize| {
            let rest = &text[end..q.content.end];
            let blank: usize = rest.split_inclusive('\n').skip(1).take_while(|l| l.trim().is_empty() && l.ends_with('\n')).map(str::len).sum();
            if blank > 0 && rest.starts_with('\n') { end + blank } else { end }
        };
        doc.sections.iter().filter(|s| s.kind == Kind::Param).map(|s| s.lines.start..to_next(s.lines.end)).collect()
    } else {
        documented.iter().filter(gone).map(|e| e.lines.clone()).collect()
    };
    for (r, t) in lines.iter().rev().map(|l| whole_lines(text, l)) {
        out.replace_range(r, &t);
    }
    let tree = parsed(&out)?;
    let def = def_named(&tree, at)?;
    let q = quoted(def, &out)?;
    let doc = parse_doc(&out, &q.content, style);
    let base = crate::intentions::indent_at(&out, q.open.start);
    let step = def.child_by_field_name("body").map(|b| unit(&out, def, b)).unwrap_or_default();
    let m = Margin { base, step: &step };
    let end = q.content.start + out[q.content.clone()].trim_end().len();
    let mut up = Update { text: &out, doc: &doc, m: &m, end, edits: Vec::new(), added: BTreeMap::new() };
    up.params(&params_of(def, &out));
    let edits = up.finish(&q);
    for (r, t) in edits.into_iter().rev() {
        out.replace_range(r, &t);
    }
    (out != text).then_some(out)
}

/// How many documentation strings of a file are in Google's, NumPy's, reStructuredText's and
/// Epytext's style.
pub fn style_counts(tree: &Tree, text: &str) -> [usize; 4] {
    let mut out = [0; 4];
    each_def(tree, &mut |d| {
        match quoted(d, text).and_then(|q| style_of(text, &q.content)) {
            Some(DocStyle::Google) => out[0] += 1,
            Some(DocStyle::Numpy) => out[1] += 1,
            Some(DocStyle::Rest) => out[2] += 1,
            Some(DocStyle::Epytext) => out[3] += 1,
            Some(DocStyle::Plain) | None => {}
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(t: &str) -> Tree {
        crate::parse_full(crate::Lang::Python, t, None).unwrap()
    }

    fn apply(text: &str, edits: Vec<Edit>) -> String {
        let mut s = text.to_string();
        for (r, t) in edits.into_iter().rev() {
            s.replace_range(r, &t);
        }
        assert!(!tree(&s).root_node().has_error(), "{s}");
        s
    }

    /// The text with the documentation of what is at `at` written or updated.
    fn write(text: &str, at: &str, style: DocStyle, result: Option<&str>) -> Option<String> {
        let t = tree(text);
        let target = doc_target(&t, text, text.find(at).unwrap())?;
        Some(apply(text, doc_edits(&t, text, target.at, style, result)?.edits))
    }

    const F: &str = "def f(a, b: int, c='x', *args: str, d: \"Foo\" = None, **kw) -> dict[str, int]:\n    if a:\n        raise ValueError(a)\n    return {}\n";

    #[test]
    fn all_styles() {
        let doc = |style| write(F, "f(", style, None).unwrap().split("\"\"\"").nth(1).unwrap().to_string();
        assert_eq!(
            doc(DocStyle::Google),
            "\n    \n\n    Args:\n        a: \n        b (int): \n        c (str, optional): Defaults to 'x'.\n        *args (str): \n        d (Foo, optional): Defaults to None.\n        **kw: \n\n    Returns:\n        dict[str, int]: \n\n    Raises:\n        ValueError: \n    "
        );
        assert_eq!(
            doc(DocStyle::Numpy),
            "\n    \n\n    Parameters\n    ----------\n    a\n    b : int\n    c : str, default 'x'\n    *args : str\n    d : Foo, optional\n    **kw\n\n    Returns\n    -------\n    dict[str, int]\n\n    Raises\n    ------\n    ValueError\n    "
        );
        assert_eq!(
            doc(DocStyle::Rest),
            "\n    \n\n    :param a: \n    :param b: \n    :type b: int\n    :param c: Defaults to ``'x'``.\n    :type c: str\n    :param args: \n    :type args: str\n    :param d: Defaults to ``None``.\n    :type d: Foo\n    :param kw: \n    :return: \n    :rtype: dict[str, int]\n    :raises ValueError: \n    "
        );
        assert!(doc(DocStyle::Epytext).contains("\n    @param b: \n    @type b: int\n"));
        assert_eq!(doc(DocStyle::Plain), "\n    \n    ");
    }

    #[test]
    fn the_documentation_follows_a_changed_signature() {
        let doc = "    \"\"\"Sums.\n\n    Args:\n        a: first\n            of all\n        b: second\n\n    Returns:\n        It.\n    \"\"\"\n";
        let src = format!("def f(b, c: int = 0):\n{doc}");
        let got = follow_signature(&src, 4, &["a".into()]).unwrap();
        assert!(got.contains("    Args:\n        b: second\n        c (int, optional): Defaults to 0.\n\n    Returns:"), "{got}");
        // Nothing is left to tell about, then something new.
        let got = follow_signature(&format!("def f():\n{doc}"), 4, &["a".into(), "b".into()]).unwrap();
        assert!(!got.contains("Args") && got.contains("Sums.\n\n    Returns:"), "{got}");
        let got = follow_signature(&format!("def f(z):\n{doc}"), 4, &["a".into(), "b".into()]).unwrap();
        assert!(got.contains("    Args:\n        z: \n"), "{got}");
        assert_eq!(follow_signature("def f(z):\n    \"\"\"Only words.\"\"\"\n", 4, &["a".into()]), None);
        let rest = "class A:\n    \"\"\"\n    :param a: x\n    \"\"\"\n    def __init__(self, a):\n        \"\"\"\n        :param a: x\n        :type a: int\n        \"\"\"\n";
        assert_eq!(documented_param(&tree(rest), rest, rest.find("__init__").unwrap(), "a").len(), 3);
    }

    #[test]
    fn a_written_stub_reads_back() {
        for style in [DocStyle::Google, DocStyle::Numpy, DocStyle::Rest, DocStyle::Epytext] {
            let once = write(F, "f(", style, None).unwrap().replacen("\"\"\"\n    ", "\"\"\"\n    Sums.", 1);
            let t = tree(&once);
            let at = doc_target(&t, &once, 5).unwrap().at;
            assert_eq!(doc_edits(&t, &once, at, DocStyle::Plain, None), None, "{style:?}\n{once}");
            assert_eq!(doc_problems(&t, &once), vec![], "{style:?}");
            assert_eq!(DocStyle::of_counts(style_counts(&t, &once)), Some(style));
        }
    }

    #[test]
    fn results() {
        let ret = |code: &str, ty: Option<&str>| {
            let s = write(code, "def", DocStyle::Google, ty).unwrap();
            s.split("\"\"\"").nth(1).unwrap().lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("|")
        };
        assert_eq!(ret("def f():\n    return 1\n    return None\n", None), "Returns:|int | None:");
        assert_eq!(ret("def f():\n    return g()\n", None), "Returns:");
        assert_eq!(ret("def f():\n    return g()\n", Some("list[int]")), "Returns:|list[int]:");
        assert_eq!(ret("def f() -> None:\n    return\n", None), "");
        assert_eq!(ret("def f():\n    def g():\n        return 1\n    lambda: (yield)\n", None), "");
        assert_eq!(ret("def f() -> Iterator[tuple[int, str]]:\n    yield 1, 'a'\n", None), "Yields:|tuple[int, str]:");
        assert_eq!(ret("def f() -> Generator[int, None, str]:\n    yield 1\n    return 'a'\n", None), "Returns:|str:|Yields:|int:");
        assert!(doc_target(&tree("def f():\n    return g()\n"), "def f():\n    return g()\n", 4).unwrap().ask);
    }

    #[test]
    fn exceptions_that_leave() {
        let code = "def f(x):
    try:
        raise KeyError(x)
    except KeyError:
        raise
    except (OSError, a.Bad) as e:
        raise e
    try:
        raise TypeError
    except Exception:
        pass
    else:
        raise json.JSONDecodeError('', '', 0) from None
    raise err
    raise make()
    def g():
        raise IndexError
";
        assert_eq!(facts(tree(code).root_node().named_child(0).unwrap(), code, None).raises, ["KeyError", "OSError", "a.Bad", "json.JSONDecodeError"]);
    }

    #[test]
    fn classes() {
        let code = "class A(B):\n    n: int = 0\n    _p = 1\n    label = 'x'\n\n    def __init__(self, size: float, other):\n        self.size = size\n        self.other: str = other\n        self._hidden = 1\n        self.n = 2\n";
        let s = write(code, "A(", DocStyle::Google, None).unwrap();
        assert!(s.starts_with("class A(B):\n    \"\"\"\n    \n\n    Attributes:\n        n (int): \n        label (str): \n        size (float): \n        other (str): \n    \"\"\"\n    n: int"), "{s}");
        let s = write(code, "__init__", DocStyle::Rest, None).unwrap();
        assert!(s.contains("        \"\"\"\n        \n\n        :param size: \n        :type size: float\n        :param other: \n        \"\"\"\n        self.size"), "{s}");
    }

    #[test]
    fn methods_leave_self_out() {
        let code = "class A:\n    @staticmethod\n    def f(self, a): pass\n    @classmethod\n    def g(klass, a):\n        x\n";
        let t = tree(code);
        assert_eq!(doc_target(&t, code, code.find("f(").unwrap()), None);
        let s = write(code, "g(", DocStyle::Rest, None).unwrap();
        assert!(s.contains(":param a: ") && !s.contains(":param klass"));
    }

    #[test]
    fn google_update_keeps_the_words() {
        let old = "def f(a: int, new, c: str = 'x', *, e=1) -> str:
    \"\"\"Сума 🙂 of things.

    More words: here.

    Args:
        a (float): The first: one.
            And more of it.
        b: Used to be here.
        gone:
        c (str or None): Third.

    Returns:
        int: The text.

    Example:
        >>> f(1)\"\"\"
    raise E
";
        let new = write(old, "f(", DocStyle::Rest, None).unwrap();
        let want = old
            .replace("a (float)", "a (int)")
            .replace("\n        gone:", "")
            .replace("        a (float): The first: one.\n            And more of it.\n", "        a (int): The first: one.\n            And more of it.\n        new: \n")
            .replace("            And more of it.\n        b", "            And more of it.\n        new: \n        b")
            .replace("Third.\n", "Third.\n        e (int, optional): Defaults to 1.\n")
            .replace("int: The text.", "str: The text.")
            .replace("The text.\n", "The text.\n\n    Raises:\n        E: \n");
        assert_eq!(new, want);
    }

    #[test]
    fn renamed_in_place() {
        let t = "def f(a, size, c):\n    \"\"\"S.\n\n    :param a: A\n    :param int width: How wide.\n    :type width: int\n    :param c: C\n    \"\"\"\n";
        assert_eq!(write(t, "f(", DocStyle::Google, None).unwrap(), t.replace("width", "size"));
    }

    #[test]
    fn one_line_and_single_quotes() {
        assert_eq!(write("def f(a):\n    \"\"\"Sum.\"\"\"\n", "f(", DocStyle::Google, None).unwrap(), "def f(a):\n    \"\"\"Sum.\n\n    Args:\n        a: \n    \"\"\"\n");
        assert_eq!(write("def f(a):\n    r'Sum.'\n", "f(", DocStyle::Rest, None).unwrap(), "def f(a):\n    r\"\"\"Sum.\n\n    :param a: \n    \"\"\"\n");
        assert_eq!(write("def f():\n    \"\"\"Sum.\"\"\"\n", "f(", DocStyle::Google, None), None);
        assert_eq!(write("def f(a):\n    f'Sum {a}'\n", "f(", DocStyle::Google, None), None);
    }

    #[test]
    fn fields_go_in_order() {
        let t = "def f(a, b):\n    \"\"\"\n    S.\n\n    :param b: B\n    :raises E: always\n    \"\"\"\n    return 1\n";
        let s = write(t, "f(", DocStyle::Google, None).unwrap();
        assert_eq!(s, t.replace("    :param b: B\n", "    :param a: \n    :param b: B\n    :return: \n    :rtype: int\n"));
    }

    #[test]
    fn numpy_update() {
        let t = "def f(a, b, c: int):\n    \"\"\"S.\n\n    Parameters\n    ----------\n    a, b : float\n        Both.\n\n    Notes\n    -----\n    text\n    \"\"\"\n    return 'x'\n";
        let s = write(t, "f(", DocStyle::Google, None).unwrap();
        assert_eq!(s, t.replace("        Both.\n", "        Both.\n    c : int\n\n    Returns\n    -------\n    str\n"));
    }

    #[test]
    fn mismatches() {
        let t = "def f(a, b, *args, _x=1):\n    \"\"\"S.\n\n    Args:\n        a: A.\n        c: Was here.\n    \"\"\"\n\ndef g(a, **kw):\n    \"\"\"S.\n\n    Args:\n        a: A.\n        c: In kw.\n    \"\"\"\n\ndef h(a):\n    \"\"\"No parameters here.\"\"\"\n";
        let tr = tree(t);
        let p: Vec<(String, bool)> = doc_problems(&tr, t).into_iter().map(|p| (p.name, p.unknown)).collect();
        assert_eq!(p, [("b".to_string(), false), ("c".to_string(), true)]);
        let (name, edits) = remove_unknown_param(&tr, t, t.find("Was").unwrap()).unwrap();
        assert_eq!((name.as_str(), apply(t, edits)), ("c", t.replacen("\n        c: Was here.", "", 1)));
        assert_eq!(remove_unknown_param(&tr, t, t.find("In kw").unwrap()), None);
    }

    #[test]
    fn caret_goes_to_the_summary() {
        let t = "def f(ж):\n    \"\"\"\n    \n    \"\"\"\n";
        let tr = tree(t);
        let target = doc_target(&tr, t, t.find("\n    \n").unwrap() + 5).unwrap();
        assert!(!target.documented);
        let d = doc_edits(&tr, t, target.at, DocStyle::Google, None).unwrap();
        let caret = d.caret.unwrap();
        let s = apply(t, d.edits);
        assert_eq!(&s[caret - 5..caret], "\n    ");
        assert!(s[caret..].starts_with("\n\n    Args:\n        ж: \n    \"\"\"\n"), "{s}");
    }

    #[test]
    fn odd_code_does_no_harm() {
        for t in ["def f(", "class A:\n", "def f(a):\n    \"\"\"", "def (a):\n    pass\n", "def f(a, /, *, b):\n\t'''\n\t@param: x\n\t:param\n\tArgs:\n\t'''\n", "def f(a):\n    \"\"\"Args:\n\n    Returns:\"\"\"\n"] {
            let tr = tree(t);
            for at in (0..=t.len()).filter(|&i| t.is_char_boundary(i)) {
                if let Some(d) = doc_target(&tr, t, at) {
                    let _ = doc_edits(&tr, t, d.at, DocStyle::Google, None);
                }
                let _ = remove_unknown_param(&tr, t, at);
            }
            doc_problems(&tr, t);
        }
    }
}
