//! Names of Django models where code uses them as text or as keywords: `filter(author__na`,
//! `order_by("-created")`, `F("price")`, and attributes in templates. The model comes from the
//! code before the call: `Post.objects`, a variable, a method's `self`, a view's `model`.
//! Queries are read here as text from the caret back, for the call is not closed yet.

use crate::django::{Field, Model, Models, Names, Relation};
use crate::{ts, Index, Item, Loc};
use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use tree_sitter::{Node, Tree};

/// How deep an expression is followed.
const DEPTH: usize = 12;
/// How far before the caret a query's call may begin.
const REACH: usize = 4000;

/// What an expression is, as far as models go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value {
    Class(usize),
    /// Several objects; `sure` when nothing on the way can have added names.
    Set { model: usize, sure: bool },
    One(usize),
}

impl Value {
    fn doubted(self) -> Value {
        match self {
            Value::Set { model, .. } => Value::Set { model, sure: false },
            v => v,
        }
    }
}

/// How the names in a call are read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// `filter(a__b__gte=…)`.
    Lookup,
    /// `create(a=…)`: a field of the model itself.
    Assign,
    /// `values("a__b")`.
    Path,
    /// `select_related("a__b")`: relations to one object.
    Select,
    /// `prefetch_related("a__b_set")`.
    Prefetch,
}

const LOOKUP: &[&str] = &["filter", "exclude", "get", "aget", "get_or_create", "aget_or_create", "get_object_or_404", "aget_object_or_404", "get_list_or_404", "aget_list_or_404"];
const ASSIGN: &[&str] = &["create", "acreate", "update", "aupdate", "update_or_create", "aupdate_or_create"];
const PATH: &[&str] = &["order_by", "values", "values_list", "only", "defer", "distinct", "earliest", "latest", "aearliest", "alatest"];
/// Expressions that name a field of the query they are in.
const IN_QUERY: &[&str] = &["F", "Count", "Sum", "Avg", "Min", "Max", "StdDev", "Variance"];
/// Methods that give the same objects under the same names.
const SAME: &[&str] =
    &["all", "filter", "exclude", "order_by", "select_related", "prefetch_related", "distinct", "only", "defer", "reverse", "using", "none", "select_for_update", "iterator", "aiterator"];
const TO_ONE: &[&str] = &["get", "first", "last", "create", "earliest", "latest", "aget", "afirst", "alast", "acreate", "aearliest", "alatest"];
/// Arguments of the calls that are no names of the model.
const OPTIONS: &[&str] = &["defaults", "create_defaults", "flat", "named", "using"];

const ANY: &[&str] = &["exact", "in", "isnull"];
const ORDER: &[&str] = &["gt", "gte", "lt", "lte", "range"];
const TEXT: &[&str] = &["iexact", "contains", "icontains", "startswith", "istartswith", "endswith", "iendswith", "regex", "iregex"];
const DATE: &[&str] = &["year", "iso_year", "quarter", "month", "week", "week_day", "iso_week_day", "day"];
const TIME: &[&str] = &["hour", "minute", "second"];
const JSON: &[&str] = &["contains", "contained_by", "has_key", "has_keys", "has_any_keys"];
/// Lookups of PostgreSQL's own fields and of packages that come with Django.
const OTHER: &[&str] = &["search", "unaccent", "trigram_similar", "trigram_word_similar", "len", "overlap", "date", "time"];

/// Django's fields whose lookups are all known.
const TEXTS: &[&str] = &["CharField", "TextField", "EmailField", "SlugField", "URLField", "UUIDField", "FilePathField", "FileField", "ImageField", "GenericIPAddressField"];
const NUMBERS: &[&str] = &[
    "AutoField", "BigAutoField", "SmallAutoField", "IntegerField", "BigIntegerField", "SmallIntegerField", "PositiveIntegerField", "PositiveBigIntegerField", "PositiveSmallIntegerField",
    "FloatField", "DecimalField", "DurationField",
];

/// The lookups of a field, the ones that fit it best first.
fn lookups(kind: &str) -> Vec<&'static str> {
    let groups: &[&[&str]] = match kind {
        k if TEXTS.contains(&k) => &[TEXT, ANY],
        k if NUMBERS.contains(&k) => &[ORDER, ANY],
        "DateField" => &[ORDER, DATE, ANY],
        "DateTimeField" => &[ORDER, &["date", "time"], DATE, TIME, ANY],
        "TimeField" => &[ORDER, TIME, ANY],
        "BooleanField" | "NullBooleanField" => &[ANY],
        "JSONField" => &[JSON, ANY],
        // A field of a package or of the project.
        _ => &[ANY, ORDER, TEXT],
    };
    groups.concat()
}

/// Whether `name` after a field can only be a mistake.
fn is_no_lookup(kind: &str, name: &str) -> bool {
    let known = TEXTS.contains(&kind) || NUMBERS.contains(&kind) || matches!(kind, "DateField" | "DateTimeField" | "TimeField" | "BooleanField");
    known && ![ANY, ORDER, TEXT, DATE, TIME, JSON, OTHER].iter().any(|g| g.contains(&name))
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// A call around the caret: what is called, up to its bracket.
#[derive(Clone, Debug)]
struct Call {
    callee: Range<usize>,
}

/// Where a name is being written.
#[derive(Debug)]
struct Spot {
    /// The whole name begins here.
    start: usize,
    quoted: bool,
    /// The calls around it, the nearest first.
    calls: Vec<Call>,
}

/// The place of the name that ends at `at`, read from the text alone.
fn spot(src: &str, at: usize) -> Option<Spot> {
    let b = src.as_bytes();
    // A line that begins with `def` or `class` is in no call: what was open before is broken.
    let mut from = 0;
    for (i, _) in src.get(..at)?.match_indices('\n') {
        if ["def ", "class ", "async def ", "@"].iter().any(|w| src[i + 1..].trim_start_matches([' ', '\t']).starts_with(w)) {
            from = i + 1;
        }
    }
    let mut open: Vec<usize> = Vec::new();
    let mut pairs: HashMap<usize, usize> = HashMap::new();
    let mut text: Option<usize> = None;
    let mut i = from;
    while i < at {
        match b[i] {
            b'#' => i = src[i..at].find('\n').map_or(at, |n| i + n),
            q @ (b'"' | b'\'') => {
                let long = b.get(i + 1) == Some(&q) && b.get(i + 2) == Some(&q);
                let width = if long { 3 } else { 1 };
                let content = i + width;
                i = content;
                loop {
                    if i >= at {
                        // `f"…"` holds more than a name.
                        let prefix = src[..content - width].chars().next_back();
                        text = (width == 1 && !prefix.is_some_and(|c| matches!(c, 'f' | 'F' | 'b' | 'B'))).then_some(content);
                        text?;
                        break;
                    }
                    if b[i] == b'\\' {
                        i += 2;
                    } else if b[i] == q && (!long || b.get(i + 1) == Some(&q) && b.get(i + 2) == Some(&q)) {
                        i += width;
                        break;
                    } else if b[i] == b'\n' && !long {
                        break;
                    } else {
                        i += 1;
                    }
                }
                continue;
            }
            b'(' | b'[' | b'{' => open.push(i),
            b')' | b']' | b'}' => {
                if let Some(o) = open.pop() {
                    pairs.insert(i, o);
                }
            }
            _ => {}
        }
        i += 1;
    }
    let quoted = text.is_some();
    let start = text.unwrap_or_else(|| src[..at].rfind(|c| !is_ident(c)).map_or(0, |i| i + src[i..].chars().next().map_or(1, char::len_utf8)));
    let before = src[..start - usize::from(quoted)].trim_end();
    let nearest = *open.last()?;
    if !before.ends_with(['(', ',']) || b[nearest] != b'(' || src[start..at].starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let calls: Vec<Call> = open.iter().rev().filter(|&&o| b[o] == b'(').filter_map(|&o| Some(Call { callee: callee(src, o, &pairs)? })).collect();
    // The bracket around the name has to be a call's.
    (calls.first()?.callee.end == nearest).then_some(Spot { start, quoted, calls })
}

/// What stands before the bracket at `open`: names, dots, and calls and indexes between them.
fn callee(src: &str, open: usize, pairs: &HashMap<usize, usize>) -> Option<Range<usize>> {
    let b = src.as_bytes();
    let blank = |mut i: usize| {
        while i > 0 && b[i - 1].is_ascii_whitespace() {
            i -= 1;
        }
        i
    };
    let mut i = open;
    loop {
        // A name or a bracket.
        let start = src[..i].rfind(|c| !is_ident(c)).map_or(0, |p| p + src[p..].chars().next().map_or(1, char::len_utf8));
        if start < i {
            i = start;
        } else if i > 0 && matches!(b[i - 1], b')' | b']') {
            i = *pairs.get(&(i - 1))?;
            // What is called or indexed stands right before it.
            if src[..i].ends_with(|c: char| is_ident(c) || matches!(c, ')' | ']')) {
                continue;
            }
        } else {
            return None;
        }
        let dot = blank(i);
        if dot > 0 && b[dot - 1] == b'.' {
            i = blank(dot - 1);
        } else {
            return (!src[i..open].trim().is_empty()).then_some(i..open);
        }
    }
}

/// `objects.filter` in two: what the method is on, and its name.
fn method(callee: &str) -> (Option<&str>, &str) {
    let callee = callee.trim();
    match callee.rfind('.').filter(|i| callee[i + 1..].trim().chars().all(is_ident)) {
        Some(i) => (Some(callee[..i].trim_end()), callee[i + 1..].trim()),
        None => (None, callee),
    }
}

/// A Python file and the models of its project.
struct Code<'a> {
    idx: &'a Index,
    models: &'a Models,
    file: &'a Path,
    src: &'a str,
    tree: &'a Tree,
    names: Names,
}

impl<'a> Code<'a> {
    fn new(idx: &'a Index, file: &'a Path, src: &'a str, tree: &'a Tree) -> Code<'a> {
        Code { idx, models: &idx.django, file, src, tree, names: Names::of(tree.root_node(), src) }
    }

    fn model(&self, i: usize) -> &'a Model {
        &self.models.list[i]
    }

    /// The value of an expression given as text, as it is at byte `at`.
    fn text_value(&self, expr: &str, at: usize) -> Option<Value> {
        // In brackets it may take several lines.
        let whole = format!("({expr})");
        let tree = ts::parse(&whole)?;
        let node = tree.root_node().named_child(0)?.named_child(0)?;
        self.value(node, &whole, at, 0)
    }

    fn value(&self, n: Node, src: &str, at: usize, depth: usize) -> Option<Value> {
        if depth > DEPTH {
            return None;
        }
        let next = |n: Node| self.value(n, src, at, depth + 1);
        match n.kind() {
            "parenthesized_expression" | "await" => next(n.named_child(0)?),
            "identifier" => {
                let name = ts::text(n, src);
                if name == "self" {
                    return self.itself(at);
                }
                self.variable(name, at, depth).or_else(|| self.models.named(self.idx, self.file, &self.names, name).map(Value::Class))
            }
            "attribute" => {
                let (of, attr) = (n.child_by_field_name("object")?, ts::text(n.child_by_field_name("attribute")?, src));
                let whole = ts::text(n, src);
                if whole == "self.request.user" || whole == "request.user" {
                    return self.models.user.map(Value::One);
                }
                if ts::text(of, src) == "self" {
                    let of_view = match attr {
                        "model" => self.of_class(at, depth).map(|v| Value::Class(model_of(v))),
                        "queryset" | "object_list" => self.of_class(at, depth),
                        "object" => self.of_class(at, depth).map(|v| Value::One(model_of(v))),
                        _ => None,
                    };
                    if of_view.is_some() {
                        return of_view;
                    }
                }
                match next(of) {
                    Some(Value::Class(m)) => self.manager(m, attr),
                    Some(Value::One(m)) => step(self.models, Value::One(m), attr),
                    Some(Value::Set { .. }) => None,
                    None => self.models.named(self.idx, self.file, &self.names, whole).map(Value::Class),
                }
            }
            "subscript" => {
                let slice = n.child_by_field_name("subscript").is_some_and(|s| s.kind() == "slice");
                match next(n.child_by_field_name("value")?)? {
                    Value::Set { model, .. } if !slice => Some(Value::One(model)),
                    v => Some(v),
                }
            }
            "call" => self.call(n, src, at, depth),
            _ => None,
        }
    }

    fn call(&self, n: Node, src: &str, at: usize, depth: usize) -> Option<Value> {
        let next = |n: Node| self.value(n, src, at, depth + 1);
        let f = n.child_by_field_name("function")?;
        let name = ts::call_name(n, src)?;
        let first = || ts::args(n).0.first().copied();
        match name.trim_start_matches('a') {
            "get_object_or_404" => return Some(Value::One(model_of(next(first()?)?))),
            "get_list_or_404" => return Some(next(first()?)?.doubted()),
            "get_user_model" => return self.models.user.map(Value::Class),
            _ => {}
        }
        if f.kind() != "attribute" {
            return match name {
                "list" | "sorted" | "reversed" | "tuple" => next(first()?),
                _ => match next(f)? {
                    Value::Class(m) => Some(Value::One(m)),
                    _ => None,
                },
            };
        }
        let of = f.child_by_field_name("object")?;
        let on = ts::text(of, src);
        if on == "self" || on.starts_with("super(") {
            match name {
                "get_queryset" => return self.of_class(at, depth).or_else(|| self.itself(at)).map(Value::doubted),
                "get_object" => return self.of_class(at, depth).map(|v| Value::One(model_of(v))),
                _ => {}
            }
        }
        match next(of)? {
            Value::Set { model, .. } if TO_ONE.contains(&name) => Some(Value::One(model)),
            v @ Value::Set { .. } if SAME.contains(&name) => Some(v),
            // `count`, `exists`, `aggregate`: no objects; other methods are the project's.
            Value::Set { .. } if matches!(name, "count" | "exists" | "aggregate" | "delete" | "update" | "get_or_create" | "update_or_create" | "in_bulk") => None,
            v @ Value::Set { .. } => Some(v.doubted()),
            _ => None,
        }
    }

    /// `Post.objects`.
    fn manager(&self, m: usize, attr: &str) -> Option<Value> {
        let model = self.model(m);
        let known = model.managers.iter().find(|(n, _)| n == attr);
        match (known, attr) {
            (Some((_, plain)), _) => Some(Value::Set { model: m, sure: *plain }),
            (None, "objects") if model.managers.is_empty() => Some(Value::Set { model: m, sure: model.complete }),
            (None, "objects" | "_default_manager" | "_base_manager") => Some(Value::Set { model: m, sure: false }),
            _ => None,
        }
    }

    /// The line at `at` and those above it that begin less deep, nearest first.
    fn outer_lines(&self, at: usize) -> Vec<(usize, &'a str)> {
        let mut out = Vec::new();
        let line_at = self.src[..at].rfind('\n').map_or(0, |i| i + 1);
        let indent = |l: &str| l.len() - l.trim_start().len();
        let mut depth = indent(self.src[line_at..].split('\n').next().unwrap_or(""));
        let mut end = line_at;
        // Lines inside brackets say nothing about depth; a `def` or `class` always does.
        while end > 0 && depth > 0 {
            let start = self.src[..end - 1].rfind('\n').map_or(0, |i| i + 1);
            let line = &self.src[start..end - 1];
            let t = line.trim_start();
            if (t.starts_with("def ") || t.starts_with("async def ") || t.starts_with("class ")) && indent(line) < depth {
                depth = indent(line);
                out.push((start, t));
            }
            end = start;
        }
        out
    }

    /// The class whose method `at` is in: its name, where it begins.
    fn class_around(&self, at: usize) -> Option<(usize, &'a str)> {
        let (start, line) = self.outer_lines(at).into_iter().find(|(_, l)| l.starts_with("class "))?;
        let name = line["class ".len()..].split(|c| !is_ident(c)).next()?;
        Some((start, name))
    }

    /// `self`: an object of the model, or the query set of a manager's class.
    fn itself(&self, at: usize) -> Option<Value> {
        let (_, name) = self.class_around(at)?;
        if let Some(m) = self.models.list.iter().position(|m| m.name == name && m.at.as_ref().is_some_and(|l| l.path == self.file)) {
            return Some(Value::One(m));
        }
        self.models.of_manager(name).map(|model| Value::Set { model, sure: false })
    }

    /// What a view, a serializer or a form says it is for: `queryset = …`, `model = …`.
    fn of_class(&self, at: usize, depth: usize) -> Option<Value> {
        let (start, _) = self.class_around(at)?;
        self.said_by_class(self.around_at("class_definition", start, at)?, depth)
    }

    /// The class or function that begins on the line at `start` and has `at` in it. Broken
    /// code may have none.
    fn around_at(&self, kind: &str, start: usize, at: usize) -> Option<Node<'a>> {
        let inner = self.tree.root_node().descendant_for_byte_range(at, at)?;
        std::iter::successors(Some(inner), |n| n.parent()).find(|n| n.kind() == kind && n.start_byte() >= start).or_else(|| {
            let mut found = None;
            ts::walk(self.tree.root_node(), &mut |n| {
                if found.is_none() && n.kind() == kind && (start..at).contains(&n.start_byte()) {
                    found = Some(n);
                }
            });
            found
        })
    }

    fn said_by_class(&self, class: Node<'a>, depth: usize) -> Option<Value> {
        let mut out = None;
        ts::walk(class, &mut |n| {
            let (Some(l), Some(r)) = (n.child_by_field_name("left"), n.child_by_field_name("right")) else { return };
            if n.kind() != "assignment" || out.is_some() || r.end_byte() > class.end_byte() {
                return;
            }
            out = match ts::text(l, self.src) {
                "queryset" => self.value(r, self.src, r.start_byte(), depth + 1).map(Value::doubted),
                "model" => match self.value(r, self.src, r.start_byte(), depth + 1) {
                    Some(Value::Class(model)) => Some(Value::Set { model, sure: false }),
                    _ => None,
                },
                _ => None,
            };
        });
        out
    }

    /// The last thing `name` was given before `at`, in the function around it or the module.
    fn variable(&self, name: &str, at: usize, depth: usize) -> Option<Value> {
        let root = self.tree.root_node();
        let gives = |n: Node<'a>| (n.start_byte() < at && self.gives(n, name, at)).then_some(n);
        let mut found: Vec<Node<'a>> = Vec::new();
        if let Some((start, _)) = self.outer_lines(at).into_iter().find(|(_, l)| !l.starts_with("class ")) {
            let scope = self.around_at("function_definition", start, at).filter(|f| f.end_byte() >= at).unwrap_or(root);
            ts::walk(scope, &mut |n| found.extend(gives(n).filter(|n| n.start_byte() >= start)));
        }
        if found.is_empty() {
            let mut c = root.walk();
            for st in root.named_children(&mut c) {
                // What cannot be parsed keeps its statements one level deeper.
                let mut cc = st.walk();
                found.extend(gives(st));
                found.extend(st.named_children(&mut cc).filter_map(gives));
            }
        }
        let value = self.given(*found.last()?, at, depth)?;
        // Another branch may have added names.
        let added = ["annotate(", "alias(", "extra(", "values"];
        let doubt = found.iter().any(|n| n.child_by_field_name("right").is_some_and(|r| added.iter().any(|w| ts::text(r, self.src).contains(w))));
        Some(if doubt { value.doubted() } else { value })
    }

    fn gives(&self, n: Node, name: &str, at: usize) -> bool {
        let is = |n: Option<Node>| n.is_some_and(|l| ts::text(l, self.src) == name);
        match n.kind() {
            "assignment" => n.end_byte() <= at && is(n.child_by_field_name("left")),
            "named_expression" => n.end_byte() <= at && is(n.child_by_field_name("name")),
            "for_statement" | "for_in_clause" => is(n.child_by_field_name("left")),
            "typed_parameter" => is(n.named_child(0)),
            "typed_default_parameter" => is(n.child_by_field_name("name")),
            _ => false,
        }
    }

    /// What a node that [`gives`](Self::gives) a name gives it.
    fn given(&self, n: Node, at: usize, depth: usize) -> Option<Value> {
        let of = |field: &str| n.child_by_field_name(field).filter(|r| r.end_byte() <= at).and_then(|r| self.value(r, self.src, r.start_byte(), depth + 1));
        let typed = || n.child_by_field_name("type").and_then(|t| self.typed(t));
        match n.kind() {
            "assignment" => typed().or_else(|| of("right")),
            "named_expression" => of("value"),
            "for_statement" | "for_in_clause" => match of("right")? {
                Value::Set { model, .. } => Some(Value::One(model)),
                _ => None,
            },
            _ => typed(),
        }
    }

    /// `Post`, `"Post"`, `Post | None`, `Optional[Post]`, `QuerySet[Post]`.
    fn typed(&self, t: Node) -> Option<Value> {
        let of: String = ts::text(t, self.src).chars().filter(|c| !c.is_whitespace() && !matches!(c, '"' | '\'')).collect();
        let of = of.trim_end_matches("|None").trim_start_matches("None|");
        let (outer, inner) = of.strip_suffix(']').and_then(|o| o.split_once('[')).unwrap_or(("", of));
        let model = self.models.named(self.idx, self.file, &self.names, inner.split(',').next()?)?;
        match outer.rsplit('.').next()? {
            "" | "Optional" => Some(Value::One(model)),
            "QuerySet" | "Manager" | "RelatedManager" | "BaseManager" => Some(Value::Set { model, sure: false }),
            _ => None,
        }
    }

    /// How a name in these calls is read, and the model it is of.
    fn reading(&self, calls: &[Call], quoted: bool) -> Option<(Mode, usize, bool)> {
        let nearest = calls.first()?;
        let (on, name) = method(&self.src[nearest.callee.clone()]);
        let at = nearest.callee.start;
        let on_set = |on: &str, at: usize| match self.text_value(on, at)? {
            Value::Set { model, sure } => Some((model, sure)),
            _ => None,
        };
        if quoted {
            let mode = match name {
                n if PATH.contains(&n) => Mode::Path,
                "select_related" => Mode::Select,
                "prefetch_related" => Mode::Prefetch,
                "Prefetch" => return self.around(&calls[1..], &["prefetch_related"]).map(|(m, s)| (Mode::Prefetch, m, s)),
                n if IN_QUERY.contains(&n) => return self.around(&calls[1..], &[]).map(|(m, s)| (Mode::Path, m, s)),
                _ => return None,
            };
            return on_set(on?, at).map(|(m, s)| (mode, m, s));
        }
        if name == "Q" {
            return self.around(&calls[1..], &[]).map(|(m, s)| (Mode::Lookup, m, s));
        }
        if name.ends_with("_or_404") && LOOKUP.contains(&name) {
            // The model or query set is the first argument.
            let rest = &self.src[nearest.callee.end + 1..];
            let first = rest.split([',', '\n']).next()?;
            return match self.text_value(first, at)? {
                Value::Class(m) => self.manager(m, "objects").map(|v| (Mode::Lookup, m, matches!(v, Value::Set { sure: true, .. }))),
                Value::Set { model, sure } => Some((Mode::Lookup, model, sure)),
                Value::One(_) => None,
            };
        }
        let mode = if LOOKUP.contains(&name) {
            Some(Mode::Lookup)
        } else {
            ASSIGN.contains(&name).then_some(Mode::Assign)
        };
        if let Some((m, s)) = mode.and(on).and_then(|on| on_set(on, at)) {
            return Some((mode?, m, s));
        }
        // `Post(title=…)`.
        match self.text_value(&self.src[nearest.callee.clone()], at)? {
            Value::Class(m) => Some((Mode::Assign, m, false)),
            _ => None,
        }
    }

    /// The query a call is an argument of, however deep: `filter(Q(…) | Q(…))`.
    fn around(&self, calls: &[Call], only: &[&str]) -> Option<(usize, bool)> {
        calls.iter().find_map(|c| {
            let (on, name) = method(&self.src[c.callee.clone()]);
            if !only.is_empty() && !only.contains(&name) {
                return None;
            }
            if name.ends_with("_or_404") {
                return self.reading(std::slice::from_ref(c), false).map(|(_, m, s)| (m, s));
            }
            match self.text_value(on?, c.callee.start)? {
                Value::Set { model, sure } => Some((model, sure)),
                _ => None,
            }
        })
    }
}

fn model_of(v: Value) -> usize {
    match v {
        Value::Class(m) | Value::One(m) | Value::Set { model: m, .. } => m,
    }
}

/// An attribute of an object, or what a template may ask of several.
fn step(models: &Models, v: Value, name: &str) -> Option<Value> {
    match v {
        Value::One(m) => {
            let f = models.list[m].fields.iter().find(|f| f.accessor == name)?;
            let model = f.to?;
            Some(match f.relation {
                Relation::Many | Relation::ReverseMany => Value::Set { model, sure: models.list[model].managers.iter().all(|(_, plain)| *plain) },
                _ => Value::One(model),
            })
        }
        Value::Set { model, .. } => match name {
            "all" => Some(v),
            "first" | "last" => Some(Value::One(model)),
            n if n.chars().all(|c| c.is_ascii_digit()) => Some(Value::One(model)),
            _ => None,
        },
        Value::Class(_) => None,
    }
}

/// Where a name written with `__` leads.
enum End<'m> {
    Model(usize),
    /// A field that leads no further, by its kind.
    Field(&'m str),
}

/// A part of a name that is not there: its place in the name, and what it was looked for on.
struct Missing {
    at: Range<usize>,
    model: Option<usize>,
}

/// Follows a whole name. The fields on the way are given to `seen` with their place.
fn follow<'m>(models: &'m Models, mode: Mode, model: usize, name: &str, seen: &mut dyn FnMut(Range<usize>, Option<&'m Field>)) -> Result<End<'m>, Missing> {
    let mut end = End::Model(model);
    let mut at = 0;
    for part in name.split("__") {
        let place = at..at + part.len();
        at = place.end + 2;
        end = match end {
            End::Model(m) => {
                let of = &models.list[m];
                let named = |f: &&Field| if mode == Mode::Prefetch { f.accessor == part } else { f.name == part };
                let field = of.fields.iter().find(named);
                // The key of a relation: `author_id`.
                let key = || part.strip_suffix("_id").and_then(|p| of.field(p)).filter(|f| f.relation == Relation::One);
                if let Some(f) = field {
                    seen(place, Some(f));
                    match (f.relation, f.to) {
                        (Relation::None, _) => End::Field(&f.kind),
                        (_, Some(to)) => End::Model(to),
                        (_, None) => return Ok(End::Field("")),
                    }
                } else if part == "pk" || key().is_some() {
                    seen(place, key());
                    End::Field("AutoField")
                } else if place.start > 0 && (ANY.contains(&part) || ORDER.contains(&part)) {
                    End::Field("BooleanField")
                } else {
                    return Err(Missing { at: place, model: Some(m) });
                }
            }
            End::Field(kind) if is_no_lookup(kind, part) => return Err(Missing { at: place, model: None }),
            // `created__year__gte`.
            End::Field(_) if DATE.contains(&part) || TIME.contains(&part) => End::Field("IntegerField"),
            End::Field(kind) => End::Field(if kind == "JSONField" { "JSONField" } else { "" }),
        };
    }
    Ok(end)
}

fn detail(models: &Models, f: &Field) -> String {
    match f.to {
        Some(to) if f.relation != Relation::None => {
            let target = &models.list[to].name;
            if f.kind == *target { target.clone() } else { format!("{} → {target}", f.kind) }
        }
        _ => f.kind.clone(),
    }
}

/// A field or lookup that does not exist, for a warning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unknown {
    pub range: Range<usize>,
    pub name: String,
    /// The model it is looked for on; none for a lookup.
    pub model: Option<String>,
}

/// Whether the text before the caret ends in a call that may name fields: a cheap look at the
/// last lines, before the file is parsed.
pub fn may_name_field(before: &str) -> bool {
    let mut from = before.len().saturating_sub(REACH);
    while !before.is_char_boundary(from) {
        from += 1;
    }
    let near = &before[from..];
    spot(near, near.len()).is_some_and(|s| {
        let (_, name) = method(&near[s.calls[0].callee.clone()]);
        let known = [LOOKUP, ASSIGN, PATH, IN_QUERY, &["select_related", "prefetch_related", "Prefetch", "Q"]];
        known.iter().any(|k| k.contains(&name)) || !s.quoted && name.starts_with(char::is_uppercase)
    })
}

fn may_query(src: &str, at: usize) -> bool {
    let mut from = at.saturating_sub(REACH);
    while !src.is_char_boundary(from) {
        from += 1;
    }
    src.get(from..at).is_some_and(|s| s.contains('('))
}

/// What a query set and a manager have, for a project whose type checker does not know it.
const OF_SET: &[&str] = &[
    "all", "filter", "exclude", "get", "first", "last", "create", "count", "exists", "order_by", "values", "values_list", "annotate", "aggregate", "select_related", "prefetch_related", "update", "delete",
    "get_or_create", "update_or_create", "bulk_create", "bulk_update", "distinct", "only", "defer", "reverse", "latest", "earliest", "in_bulk", "iterator", "union", "intersection", "difference", "dates",
    "datetimes", "none", "using", "raw", "explain", "select_for_update", "contains", "alias", "aget", "acreate", "acount", "aexists", "afirst", "alast",
];
const OF_OBJECT: &[&str] = &["save", "delete", "refresh_from_db", "full_clean"];

/// A name after a dot; `call` when it is a method.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attribute {
    pub item: Item,
    pub call: bool,
}

/// Whether `n` is the text of a string that nobody closed: then it is parsed as code.
fn in_open_string(n: Node) -> bool {
    let mut at = Some(n);
    while let Some(k) = at {
        let mut before = k.prev_sibling();
        while let Some(b) = before.filter(|b| b.kind() != "string_end") {
            if b.kind() == "string_start" {
                return true;
            }
            before = b.prev_sibling();
        }
        at = k.parent();
    }
    false
}

impl Index {
    /// What the model, the object or the query set before the dot that ends at byte `dot` has:
    /// the names Django makes too. Empty when it is none of these.
    pub fn names_after(&self, file: &Path, src: &str, dot: usize) -> Vec<Attribute> {
        let mut out: Vec<Attribute> = Vec::new();
        let Some(before) = src.get(..dot).and_then(|s| s.strip_suffix('.')).filter(|_| !self.django.is_empty()) else { return out };
        // The text up to the dot: whatever follows cannot break it.
        let Some(tree) = ts::parse(before) else { return out };
        let end = before.len();
        let is_value = |n: &Node| n.end_byte() == end && matches!(n.kind(), "identifier" | "attribute" | "call" | "subscript" | "parenthesized_expression");
        let mut node = tree.root_node().descendant_for_byte_range(end.saturating_sub(1), end);
        while let Some(n) = node.filter(|n| !is_value(n)) {
            node = n.parent().filter(|p| p.end_byte() == end);
        }
        let Some(mut node) = node else { return out };
        while let Some(p) = node.parent().filter(is_value) {
            node = p;
        }
        if in_open_string(node) {
            return out;
        }
        let mut add = |label: &str, detail: String, call: bool| {
            if !label.is_empty() && !out.iter().any(|i| i.item.label == label) {
                out.push(Attribute { item: Item { label: label.into(), detail }, call });
            }
        };
        match Code::new(self, file, before, &tree).value(node, before, end, 0) {
            Some(Value::One(m)) => {
                let of = &self.django.list[m];
                of.fields.iter().for_each(|f| add(&f.accessor, detail(&self.django, f), false));
                of.fields.iter().filter(|f| f.relation == Relation::One && f.at.is_some()).for_each(|f| add(&format!("{}_id", f.name), f.kind.clone(), false));
                of.attrs.iter().filter(|a| !a.0.starts_with('_')).for_each(|(a, _)| add(a, of.name.clone(), false));
                add("pk", String::new(), false);
                OF_OBJECT.iter().for_each(|n| add(n, "Model".into(), true));
            }
            Some(Value::Set { model, .. }) => OF_SET.iter().for_each(|n| add(n, self.django.list[model].name.clone(), true)),
            Some(Value::Class(m)) => {
                let of = &self.django.list[m];
                of.managers.iter().for_each(|(n, _)| add(n, of.name.clone(), false));
                if of.managers.is_empty() {
                    add("objects", of.name.clone(), false);
                }
                ["DoesNotExist", "MultipleObjectsReturned"].iter().for_each(|n| add(n, of.name.clone(), false));
            }
            None => {}
        }
        out
    }

    /// The names of a model that fit at byte `at` of a Python file, and where the part of the
    /// name being written begins. None when no model's name is written there.
    pub fn query_names(&self, file: &Path, src: &str, at: usize) -> Option<(usize, Vec<Item>)> {
        if self.django.is_empty() || !may_query(src, at) {
            return None;
        }
        let s = spot(src, at)?;
        let tree = ts::parse(src)?;
        let code = Code::new(self, file, src, &tree);
        let (mode, model, _) = code.reading(&s.calls, s.quoted)?;
        let start = s.start + usize::from(s.quoted && src[s.start..at].starts_with('-'));
        let written = &src[start..at];
        if !written.chars().all(is_ident) {
            return None;
        }
        let (before, part) = written.rfind("__").map_or(("", start), |i| (&written[..i], start + i + 2));
        let models = &self.django;
        let end = if before.is_empty() { End::Model(model) } else { follow(models, mode, model, before, &mut |_, _| {}).ok()? };
        let item = |label: &str, detail: String| Item { label: label.to_string(), detail };
        let mut out: Vec<Item> = Vec::new();
        match end {
            End::Model(m) => {
                let of = &models.list[m];
                for f in of.fields.iter().filter(|f| !f.name.is_empty()) {
                    let fits = match mode {
                        Mode::Lookup | Mode::Path => true,
                        Mode::Assign => matches!(f.relation, Relation::None | Relation::One),
                        Mode::Select => matches!(f.relation, Relation::One | Relation::ReverseOne),
                        Mode::Prefetch => f.relation != Relation::None,
                    };
                    if fits {
                        out.push(item(if mode == Mode::Prefetch { &f.accessor } else { &f.name }, detail(models, f)));
                    }
                }
                if !matches!(mode, Mode::Select | Mode::Prefetch) {
                    out.push(item("pk", String::new()));
                    out.extend(of.fields.iter().filter(|f| f.relation == Relation::One && f.at.is_some() && f.kind != "GenericForeignKey").map(|f| item(&format!("{}_id", f.name), f.kind.clone())));
                }
                if mode == Mode::Lookup && !before.is_empty() {
                    out.extend(ANY.iter().map(|l| item(l, String::new())));
                }
            }
            End::Field(kind) if matches!(mode, Mode::Lookup | Mode::Path) => {
                let last = before.rsplit("__").next().unwrap_or_default();
                // A lookup ends the name; a part of a date does not.
                let ended = [ANY, ORDER, TEXT].iter().any(|g| g.contains(&last)) && before.contains("__");
                let fits = |l: &&str| mode == Mode::Lookup || DATE.contains(l) || TIME.contains(l) || matches!(*l, "date" | "time");
                out.extend(lookups(kind).iter().filter(|_| !ended).filter(|l| fits(l)).map(|l| item(l, String::new())));
            }
            End::Field(_) => {}
        }
        Some((part, out))
    }

    /// Where the field named at byte `at` of a query is written.
    pub fn query_target(&self, file: &Path, src: &str, at: usize) -> Option<Loc> {
        if self.django.is_empty() || !may_query(src, at) {
            return None;
        }
        let end = at + src.get(at..)?.find(|c| !is_ident(c)).unwrap_or(src.len() - at);
        let s = spot(src, end)?;
        let tree = ts::parse(src)?;
        let (mode, model, _) = Code::new(self, file, src, &tree).reading(&s.calls, s.quoted)?;
        let start = s.start + usize::from(src[s.start..end].starts_with('-'));
        let mut found = None;
        let _ = follow(&self.django, mode, model, &src[start..end], &mut |place, f| {
            if (place.start..=place.end).contains(&(at.saturating_sub(start))) && found.is_none() {
                found = f.and_then(|f| f.at.clone());
            }
        });
        found
    }

    /// The names in the queries of a Python file that its models certainly do not have.
    pub fn unknown_names(&self, file: &Path, src: &str, tree: &Tree) -> Vec<Unknown> {
        let mut out = Vec::new();
        if self.django.is_empty() || self.django.open || !["filter(", "exclude(", "get(", "_404(", "create(", "order_by(", "values", "_related("].iter().any(|w| src.contains(w)) {
            return out;
        }
        let code = Code::new(self, file, src, tree);
        ts::walk(tree.root_node(), &mut |n| {
            if n.kind() != "call" || n.has_error() {
                return;
            }
            let (Some(name), Some(f)) = (ts::call_name(n, src), n.child_by_field_name("function")) else { return };
            let quoted = PATH.contains(&name) || matches!(name, "select_related" | "prefetch_related");
            if !quoted && !LOOKUP.contains(&name) && !ASSIGN.contains(&name) {
                return;
            }
            // `callee` ends at the bracket.
            let Some(bracket) = n.child_by_field_name("arguments").filter(|a| a.kind() == "argument_list") else { return };
            let calls = [Call { callee: f.start_byte()..bracket.start_byte() }];
            let Some((mode, model, true)) = code.reading(&calls, quoted) else { return };
            let mut names = Vec::new();
            collect(bracket, src, quoted, &mut names);
            for (start, name) in names {
                let Err(m) = follow(&self.django, mode, model, &name, &mut |_, _| {}) else { continue };
                let part = &name[m.at.clone()];
                if let Some(of) = m.model.map(|m| &self.django.list[m]) {
                    let written_here = of.at.as_ref().is_some_and(|l| l.path == file) && [" =", ":", "="].iter().any(|e| src.contains(&format!("    {part}{e}")));
                    // A package's field can look like any other attribute: `tags = TaggableManager()`.
                    let other = of.attrs.iter().any(|a| a.0 == part) || of.managers.iter().any(|m| m.0 == part);
                    if !of.complete || other || written_here {
                        continue;
                    }
                }
                let model = m.model.map(|m| self.django.list[m].name.clone());
                out.push(Unknown { range: start + m.at.start..start + m.at.end, name: part.to_string(), model });
            }
        });
        out
    }

    /// The names after the dot at the end of `chain` in a template (`post.author.`), read up
    /// to the tag at `tag`. Reads files of the project.
    pub(crate) fn template_names_on(&self, file: &Path, src: &str, tag: usize, chain: &str) -> Vec<Item> {
        let mut out: Vec<Item> = Vec::new();
        let mut add = |label: &str, detail: String| {
            if !label.is_empty() && !label.starts_with('_') && !out.iter().any(|i| i.label == label) {
                out.push(Item { label: label.into(), detail });
            }
        };
        match self.template_value(file, src, tag, chain, 0) {
            Some(Value::One(m)) => {
                let of = &self.django.list[m];
                of.fields.iter().for_each(|f| add(&f.accessor, detail(&self.django, f)));
                of.attrs.iter().for_each(|(a, _)| add(a, String::new()));
                add("pk", String::new());
            }
            Some(Value::Set { .. }) => ["all", "count", "exists", "first", "last"].iter().for_each(|n| add(n, String::new())),
            _ => {}
        }
        out
    }

    /// Where the attribute that ends `chain` (`post.author`) is written.
    pub(crate) fn template_attribute(&self, file: &Path, before: &str, chain: &str) -> Option<Loc> {
        let (of, name) = chain.rsplit_once('.')?;
        let Value::One(m) = self.template_value(file, before, before.len(), of, 0)? else { return None };
        let of = &self.django.list[m];
        of.fields.iter().find(|f| f.accessor == name).and_then(|f| f.at.clone()).or_else(|| of.attrs.iter().find(|a| a.0 == name).map(|a| a.1.clone()))
    }

    fn template_value(&self, file: &Path, src: &str, tag: usize, chain: &str, depth: usize) -> Option<Value> {
        if self.django.is_empty() || depth > DEPTH {
            return None;
        }
        // Filters and brackets change what it is.
        let chain = chain.trim();
        if chain.is_empty() || !chain.chars().all(|c| is_ident(c) || c == '.') {
            return None;
        }
        let mut parts = chain.split('.');
        let first = parts.next()?;
        let mut v = match crate::complete::given_in_template(src.get(..tag)?, first) {
            Some((expr, each)) => match self.template_value(file, src, expr.1, expr.0, depth + 1)? {
                Value::Set { model, .. } if each => Value::One(model),
                v if !each => v,
                _ => return None,
            },
            None if first == "request" && parts.clone().next() == Some("user") => {
                parts.next();
                Value::One(self.django.user?)
            }
            None => match self.passed(file, first) {
                Some(v) => v,
                None if first == "user" => Value::One(self.django.user?),
                None => return None,
            },
        };
        for p in parts {
            v = step(&self.django, v, p)?;
        }
        Some(v)
    }

    /// What the views give the template under `name`.
    fn passed(&self, file: &Path, name: &str) -> Option<Value> {
        let templates = self.template_names(file);
        for py in &self.py_files {
            let Ok(text) = std::fs::read_to_string(py) else { continue };
            let text = text.replace("\r\n", "\n");
            for t in templates.iter().filter(|t| text.contains(t.as_str())) {
                let Some(tree) = ts::parse(&text) else { continue };
                let code = Code::new(self, py, &text, &tree);
                let mut found = None;
                ts::walk(tree.root_node(), &mut |n| {
                    if found.is_none() && n.kind() == "string" && ts::string_value(n, &text).as_deref() == Some(t) {
                        found = code.passed_as(n, name);
                    }
                });
                if found.is_some() {
                    return found;
                }
            }
        }
        // `{% include %}` and `{% extends %}` pass on what they have; that is not followed.
        None
    }
}

impl<'a> Code<'a> {
    /// The value of `name` in the context given with the template named at `mention`.
    fn passed_as(&self, mention: Node<'a>, name: &str) -> Option<Value> {
        let up = |kind: &str| std::iter::successors(mention.parent(), |p| p.parent()).find(|p| p.kind() == kind);
        let scope = up("function_definition").or_else(|| up("class_definition"))?;
        let mut found = None;
        ts::walk(scope, &mut |n| {
            let value = match n.kind() {
                "pair" if n.child_by_field_name("key").and_then(|k| ts::string_value(k, self.src)).as_deref() == Some(name) => n.child_by_field_name("value"),
                "keyword_argument" if n.child_by_field_name("name").is_some_and(|k| ts::text(k, self.src) == name) => n.child_by_field_name("value"),
                "assignment" => n
                    .child_by_field_name("left")
                    .filter(|l| l.kind() == "subscript" && l.child_by_field_name("subscript").and_then(|k| ts::string_value(k, self.src)).as_deref() == Some(name))
                    .and_then(|_| n.child_by_field_name("right")),
                _ => None,
            };
            if let Some(v) = value.filter(|_| found.is_none()) {
                found = self.value(v, self.src, v.start_byte(), 0);
            }
        });
        if found.is_some() || scope.kind() != "class_definition" {
            return found;
        }
        // A view made of a class names its objects itself.
        let model = model_of(self.said_by_class(scope, 0)?);
        let lower = self.model(model).name.to_lowercase();
        let bases = scope.child_by_field_name("superclasses").map_or("", |b| ts::text(b, self.src));
        let many = bases.contains("ListView") || bases.contains("ArchiveView");
        let mut own = None;
        ts::walk(scope, &mut |n| {
            if n.kind() == "assignment" && n.child_by_field_name("left").is_some_and(|l| ts::text(l, self.src) == "context_object_name") {
                own = n.child_by_field_name("right").and_then(|r| ts::string_value(r, self.src));
            }
        });
        let set = Value::Set { model, sure: false };
        match name {
            n if own.as_deref() == Some(n) => Some(if many { set } else { Value::One(model) }),
            "object_list" | "page_obj" if many => Some(set),
            n if many && n.strip_suffix("_list") == Some(&lower) => Some(set),
            "object" if !many => Some(Value::One(model)),
            n if !many && n == lower => Some(Value::One(model)),
            _ => None,
        }
    }
}

/// The names written in the arguments of a query: keywords or strings, and those of `Q()`.
fn collect(args: Node, src: &str, quoted: bool, out: &mut Vec<(usize, String)>) {
    let mut stack = vec![args];
    while let Some(n) = stack.pop() {
        let mut c = n.walk();
        for a in n.named_children(&mut c) {
            match a.kind() {
                "keyword_argument" if !quoted => {
                    if let Some(k) = a.child_by_field_name("name").filter(|k| !OPTIONS.contains(&ts::text(*k, src))) {
                        out.push((k.start_byte(), ts::text(k, src).to_string()));
                    }
                }
                "string" if quoted => {
                    let Some(value) = ts::string_value(a, src) else { continue };
                    let name = value.trim_start_matches('-');
                    let start = ts::text(a, src).find(name).map(|i| a.start_byte() + i);
                    if let Some(start) = start.filter(|_| !name.is_empty() && name.chars().all(is_ident)) {
                        out.push((start, name.to_string()));
                    }
                }
                "call" if !quoted && ts::call_name(a, src) == Some("Q") => stack.extend(a.child_by_field_name("arguments")),
                "binary_operator" | "unary_operator" | "not_operator" | "parenthesized_expression" if !quoted => stack.push(a),
                _ => {}
            }
        }
        // `Q(a=1) | Q(b=2)`: the calls are the operator's own children.
    }
    out.sort();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const SHOP: &[(&str, &str)] = &[
        ("shop site/manage.py", "import django\n"),
        ("shop site/config/settings.py", "INSTALLED_APPS = ['django.contrib.auth']\nAUTH_USER_MODEL = 'accounts.Member'\n"),
        ("shop site/core/__init__.py", ""),
        ("shop site/core/models.py", "from django.db import models\n\n\nclass Stamped(models.Model):\n    created = models.DateTimeField(auto_now_add=True)\n    editor = models.ForeignKey('accounts.Member', on_delete=models.SET_NULL, related_name='%(class)s_edits')\n\n    class Meta:\n        abstract = True\n"),
        ("shop site/accounts/__init__.py", ""),
        ("shop site/accounts/models.py", "from django.contrib.auth.models import AbstractUser\nfrom django.db import models\n\n\nclass Member(AbstractUser):\n    points = models.IntegerField(default=0)\n"),
        ("shop site/blog/__init__.py", ""),
        ("shop site/blog/models/__init__.py", "from .post import Post\nfrom .other import *\n"),
        ("shop site/blog/models/post.py", "from django.conf import settings\nfrom django.db import models\n\nfrom core.models import Stamped\n\n\nclass Post(Stamped):\n    title = models.CharField(max_length=99)\n    author = models.ForeignKey(settings.AUTH_USER_MODEL, on_delete=models.CASCADE, related_name='posts')\n    tags = models.ManyToManyField('Tag', blank=True)\n    parent = models.ForeignKey('self', null=True, on_delete=models.CASCADE)\n    data = models.JSONField(default=dict)\n\n    def short(self):\n        return self.tags.filter()\n\n\nclass Tag(models.Model):\n    name = models.SlugField(primary_key=True)\n"),
        ("shop site/blog/models/other.py", "from django.db import models\nfrom .post import Post\n\n\nclass CommentQuerySet(models.QuerySet):\n    def shown(self):\n        return self.filter()\n\n\nclass Comment(models.Model):\n    post = models.ForeignKey(Post, on_delete=models.CASCADE)\n    text = models.TextField()\n    hidden = models.OneToOneField(Post, on_delete=models.CASCADE, related_name='+')\n    objects = CommentQuerySet.as_manager()\n"),
        ("shop site/blog/templates/blog/post.html", ""),
        ("shop site/blog/templates/blog/list.html", ""),
        ("shop site/blog/views.py", "from django.shortcuts import get_object_or_404, render\nfrom django.views.generic import ListView\nfrom . import models\nfrom .models import Post\n\n\ndef show(request, pk):\n    post = get_object_or_404(Post, pk=pk)\n    return render(request, 'blog/post.html', {'post': post, 'all': Post.objects.order_by('title')})\n\n\nclass Posts(ListView):\n    template_name = 'blog/list.html'\n    model = models.Post\n    context_object_name = 'items'\n"),
    ];

    struct Site {
        root: PathBuf,
        idx: Index,
    }

    impl Drop for Site {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn site(name: &str) -> Site {
        let root = std::env::temp_dir().join(format!("litebrisk-models-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (rel, text) in SHOP {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        Site { idx: Index::scan(&root), root }
    }

    const HEAD: &str = "from blog.models import Comment, Post, Tag\nfrom django.db.models import F, Q, Count, Prefetch\n\n";

    impl Site {
        fn file(&self) -> PathBuf {
            self.root.join("shop site/blog/use.py")
        }

        /// The names at `¦`.
        fn at(&self, code: &str) -> Option<Vec<String>> {
            let src = format!("{HEAD}{code}");
            let at = src.find('¦').unwrap();
            let src = src.replace('¦', "");
            self.idx.query_names(&self.file(), &src, at).map(|(_, v)| v.into_iter().map(|i| i.label).collect())
        }

        fn has(&self, code: &str, names: &[&str]) {
            let found = self.at(code).unwrap_or_default();
            assert!(names.iter().all(|n| found.iter().any(|f| f == n)), "{code}: {found:?}");
        }

        fn unknown(&self, code: &str) -> Vec<String> {
            let src = format!("{HEAD}{code}");
            let tree = ts::parse(&src).unwrap();
            self.idx.unknown_names(&self.file(), &src, &tree).into_iter().map(|u| {
                assert_eq!(src[u.range.clone()], u.name);
                format!("{} on {}", u.name, u.model.unwrap_or_else(|| "a field".into()))
            }).collect()
        }
    }

    #[test]
    fn models_of_a_project() {
        let s = site("models");
        let of = |name: &str| s.idx.django.list.iter().find(|m| m.name == name).unwrap();
        let names = |name: &str| of(name).fields.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
        assert_eq!(names("Post"), ["title", "author", "tags", "parent", "data", "created", "editor", "id", "comment", "post"]);
        assert_eq!(names("Tag"), ["name", "post"]);
        assert!(of("Post").complete && !of("Member").complete && of("Stamped").is_abstract);
        let member = names("Member");
        assert!(["points", "username", "posts", "post_edits"].iter().all(|n| member.iter().any(|m| m == n)), "{member:?}");
        assert_eq!(of("Post").app, "blog");
        assert_eq!(of("Post").field("comment").unwrap().accessor, "comment_set");
    }

    #[test]
    fn names_in_queries() {
        let s = site("queries");
        s.has("Post.objects.filter(ti¦)", &["title", "author", "author_id", "pk", "comment", "created"]);
        s.has("Post.objects.filter(title='a', ¦", &["title"]);
        s.has("Post.objects.filter(author__¦)", &["username", "points", "posts", "isnull"]);
        s.has("Post.objects.filter(\n    title__¦\n)", &["icontains", "in"]);
        s.has("Post.objects.filter(created__year__¦)", &["gte"]);
        s.has("Post.objects.all().exclude(Q(title='x') | ~Q(comment__te¦))", &["text"]);
        s.has("Post.objects.order_by('title', '-cr¦')", &["created"]);
        s.has("Post.objects.values('author__¦", &["email"]);
        s.has("Post.objects.annotate(n=Count('com¦'))", &["comment"]);
        s.has("Post.objects.filter(title=F('¦'))", &["title"]);
        s.has("Post.objects.create(ti¦)", &["title", "author"]);
        s.has("Post(ti¦)", &["title"]);
        s.has("get_object_or_404(Post, ti¦)", &["title"]);
        s.has("def f(p: Post):\n    p.comment_set.shown().filter(te¦)", &["text"]);
        s.has("def f():\n    qs = Post.objects.all()\n    qs = qs.filter(id=1)\n    return qs.filter(ti¦)", &["title"]);
        s.has("def f():\n    for p in Post.objects.all():\n        p.tags.filter(¦)", &["name"]);
        s.has("class V(ListView):\n    queryset = Post.objects.all()\n\n    def get_queryset(self):\n        return super().get_queryset().filter(ti¦)", &["title"]);
        assert_eq!(s.at("Post.objects.select_related('¦')").unwrap(), ["author", "parent", "editor"]);
        let many = s.at("Post.objects.prefetch_related('¦')").unwrap();
        assert!(many.contains(&"comment_set".into()) && !many.contains(&"title".into()));
        s.has("Post.objects.prefetch_related(Prefetch('ta¦'))", &["tags"]);
        for none in ["¦", "f(ti¦)", "x.filter(ti¦)", "Post.objects.filter(title='¦')", "Post.objects.filter(title=ti¦)", "Post.objects.filter(1¦)", "Post.objects.order_by(f'¦')", "# Post.objects.filter(¦", "Post.objects.filter(\ndef f(¦"] {
            assert_eq!(s.at(none), None, "{none}");
        }
        // Inside the models themselves.
        let post = s.root.join("shop site/blog/models/post.py");
        let src = std::fs::read_to_string(&post).unwrap();
        let (_, v) = s.idx.query_names(&post, &src, src.find("self.tags.filter(").unwrap() + 17).unwrap();
        assert!(v.iter().any(|i| i.label == "name"));
        let other = s.root.join("shop site/blog/models/other.py");
        let src = std::fs::read_to_string(&other).unwrap();
        let (_, v) = s.idx.query_names(&other, &src, src.find("self.filter(").unwrap() + 12).unwrap();
        assert!(v.iter().any(|i| i.label == "text"));
    }

    #[test]
    fn names_after_a_dot() {
        let s = site("after");
        let of = |code: &str| {
            let src = format!("{HEAD}{code}");
            let at = src.find('¦').unwrap();
            s.idx.names_after(&s.file(), &src.replace('¦', ""), at).into_iter().map(|a| a.item.label).collect::<Vec<_>>()
        };
        for (code, want) in [
            ("Post.objects.¦", "filter"),
            ("Post.objects.filter(title='a').¦exc", "exclude"),
            ("print(Post.objects.order_by('title').¦", "values"),
            ("Post.¦\nx = 1", "objects"),
            ("p = Post.objects.first()\np.¦ti\ndef broken(", "title"),
            ("def f(p: Post):\n    p.¦", "author_id"),
            ("def f(p: Post):\n    return [p.parent.¦", "comment_set"),
            ("for t in Post.objects.first().tags.all():\n    t.¦", "save"),
        ] {
            assert!(of(code).iter().any(|n| n == want), "{code}: {:?}", of(code));
        }
        for none in ["¦", ".¦", "x.¦", "x = f'see Post.¦", "Post¦", "'Post.¦", "Post.objects.count().¦", "p.title.¦", "Post.objects..¦"] {
            assert!(of(none).is_empty(), "{none}: {:?}", of(none));
        }
    }

    #[test]
    fn going_to_a_field() {
        let s = site("goto");
        let to = |code: &str| {
            let src = format!("{HEAD}{code}");
            let at = src.find('¦').unwrap();
            let l = s.idx.query_target(&s.file(), &src.replace('¦', ""), at)?;
            Some(format!("{}:{}", l.path.file_name().unwrap().to_string_lossy(), l.line + 1))
        };
        assert_eq!(to("Post.objects.filter(ti¦tle__in=[])").as_deref(), Some("post.py:8"));
        assert_eq!(to("Post.objects.filter(comment__te¦xt='')").as_deref(), Some("other.py:12"));
        assert_eq!(to("Post.objects.filter(com¦ment__text='')").as_deref(), Some("other.py:11"));
        assert_eq!(to("Post.objects.order_by('-crea¦ted')").as_deref(), Some("models.py:5"));
        assert_eq!((to("Post.objects.filter(title__i¦n=[])"), to("Post.objects.filter(nam¦e=1)")), (None, None));
    }

    #[test]
    fn names_that_do_not_exist() {
        let s = site("unknown");
        assert_eq!(s.unknown("Post.objects.filter(titel='x')"), ["titel on Post"]);
        assert_eq!(s.unknown("Post.objects.filter(Q(comment__txt=1) | Q(title__contain=2), id=1).order_by('-creatd')"), ["creatd on Post", "txt on Comment", "contain on a field"]);
        assert_eq!(s.unknown("Post.objects.select_related('autor').get(pk=1, author_id=2)"), ["autor on Post"]);
        assert_eq!(s.unknown("def f():\n    qs = Post.objects.all()\n    qs.values('titel')\n"), ["titel on Post"]);
        for fine in [
            "Post.objects.filter(title__icontains='x', created__date__gte=1, data__a__b=1, tags__name__in=[], comment__isnull=True)",
            // Other names may have been added on the way.
            "Post.objects.annotate(n=Count('tags')).filter(n__gt=1)",
            "Comment.objects.filter(nope=1)",
            "Post.objects.custom().filter(nope=1)",
            // Packages add relations to the user.
            "Post.objects.filter(author__auth_token=1)",
            "unknown.objects.filter(nope=1)",
            "Post.objects.order_by('?')",
            "Post.objects.filter(**{'a': 1})",
            "Post.objects.get_or_create(title='x', defaults={})",
            "Post.objects.values_list('title', flat=True)",
        ] {
            assert!(s.unknown(fine).is_empty(), "{fine}: {:?}", s.unknown(fine));
        }
    }

    #[test]
    fn attributes_in_templates() {
        let s = site("templates");
        let at = |file: &str, src: &str| {
            let at = src.find('¦').unwrap();
            let src = src.replace('¦', "");
            let Some((want, _)) = crate::template_spot(&src, at) else { return Vec::new() };
            s.idx.complete(&s.root.join("shop site/blog/templates/blog").join(file), &src, at, want).into_iter().map(|i| i.label).collect::<Vec<_>>()
        };
        let has = |file: &str, src: &str, name: &str| assert!(at(file, src).iter().any(|n| n == name), "{src}: {:?}", at(file, src));
        has("post.html", "{{ post.ti¦ }}", "title");
        has("post.html", "{{ post.¦ }}", "short");
        has("post.html", "{{ post.author.¦ }}", "points");
        has("post.html", "{% for c in post.comment_set.all %}{{ c.¦ }}{% endfor %}", "text");
        has("post.html", "{% for p in all %}{% if p.¦ %}", "title");
        has("post.html", "{% with a=post.author %}{{ a.¦ }}", "points");
        has("post.html", "{{ request.user.¦ }}", "points");
        has("post.html", "{{ post.tags.¦ }}", "all");
        has("list.html", "{% for x in items %}{{ x.¦ }}{% endfor %}", "title");
        has("list.html", "{% for x in object_list %}{{ x.author.¦ }}{% endfor %}", "email");
        assert!(at("post.html", "{{ other.¦ }}").is_empty() && at("post.html", "{{ post|x.¦ }}").is_empty() && at("post.html", "{{ 1.¦ }}").is_empty());
        let src = "{{ post.author.points }}";
        let l = s.idx.resolve(&s.root.join("shop site/blog/templates/blog/post.html"), &crate::template_ref(src, 19).unwrap());
        assert_eq!(l[0].line, 5);
    }

    #[test]
    fn a_project_without_django() {
        let root = std::env::temp_dir().join(format!("litebrisk-models-none-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.py"), "class A(Model):\n    x = CharField()\n").unwrap();
        std::fs::write(root.join("models.py"), "from pydantic import BaseModel, Field\n\nclass A(BaseModel):\n    x: int = Field()\n").unwrap();
        let idx = Index::scan(&root);
        assert!(idx.django.is_empty() && idx.query_names(&root.join("a.py"), "A.objects.filter(", 17).is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}
