//! Python classes for a piece of JSON: Pydantic models, dataclasses or TypedDicts.
//!
//! All samples of an object (the items of a list) are merged first: a key that some of them
//! lack is optional, values of several types become a union. Classes come out innermost
//! first, so no name is used before it is defined.

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use syntax::classes::is_identifier;
use syntax::signature::{import_row_byte, imports};
use syntax::{import_edit, Tree};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Pydantic,
    Dataclass,
    TypedDict,
}

pub struct Options<'a> {
    pub style: Style,
    pub root: &'a str,
    /// The project's Python (major, minor).
    pub python: (u32, u32),
    /// Names the file already has.
    pub taken: &'a [String],
    /// `import datetime` is in the file: its classes are `datetime.date`, not a new import.
    pub datetime_module: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Classes {
    pub code: String,
    /// Module and the names needed from it.
    pub imports: BTreeMap<&'static str, BTreeSet<&'static str>>,
}

impl Classes {
    /// The import lines and the code, as shown before it is inserted.
    pub fn preview(&self) -> String {
        if self.imports.is_empty() {
            return self.code.clone();
        }
        format!("{}\n\n\n{}", import_lines(self.imports.iter().map(|(m, names)| (*m, names.iter().copied().collect())).collect()), self.code)
    }
}

/// The import statements, the standard library's in a group of their own.
fn import_lines(imports: Vec<(&str, Vec<&str>)>) -> String {
    let (packages, std): (Vec<_>, Vec<_>) = imports.into_iter().partition(|(m, _)| *m == "pydantic");
    let group = |g: Vec<(&str, Vec<&str>)>| g.into_iter().map(|(m, names)| format!("from {m} import {}", names.join(", "))).collect::<Vec<_>>().join("\n");
    [group(std), group(packages)].into_iter().filter(|g| !g.is_empty()).collect::<Vec<_>>().join("\n\n")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Text {
    Plain,
    Date,
    DateTime,
}

/// What is known of a value from all its samples.
#[derive(Clone, Debug, Default)]
struct Shape {
    seen: usize,
    null: bool,
    boolean: bool,
    int: bool,
    float: bool,
    text: Option<Text>,
    /// The items of all its lists.
    list: Option<Box<Shape>>,
    object: Option<Fields>,
}

#[derive(Clone, Debug, Default)]
struct Fields {
    /// How many objects were seen: a field seen less often is optional.
    count: usize,
    fields: Vec<(String, Shape)>,
    index: HashMap<String, usize>,
}

impl Shape {
    fn add(&mut self, v: &Value) {
        self.seen += 1;
        match v {
            Value::Null => self.null = true,
            Value::Bool(_) => self.boolean = true,
            Value::Number(n) if n.is_f64() => self.float = true,
            Value::Number(_) => self.int = true,
            Value::String(s) => {
                let kind = text_kind(s);
                self.text = Some(if self.text.is_none_or(|t| t == kind) { kind } else { Text::Plain });
            }
            Value::Array(items) => {
                let shape = self.list.get_or_insert_with(Default::default);
                items.iter().for_each(|i| shape.add(i));
            }
            Value::Object(m) => {
                let o = self.object.get_or_insert_with(Default::default);
                o.count += 1;
                for (k, v) in m {
                    let i = *o.index.entry(k.clone()).or_insert_with(|| {
                        o.fields.push((k.clone(), Shape::default()));
                        o.fields.len() - 1
                    });
                    o.fields[i].1.add(v);
                }
            }
        }
    }
}

/// `2024-05-31` or `2024-05-31T10:20:30.5+02:00`, a day and a time that exist. Anything less
/// complete stays a string.
fn text_kind(s: &str) -> Text {
    let digits = |r: Range<usize>| s.get(r).filter(|d| d.bytes().all(|b| b.is_ascii_digit())).and_then(|d| d.parse::<u32>().ok());
    let day = || {
        let (y, m, d) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
        let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
        let days = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
        let real = y > 0 && (1..=12).contains(&m) && d > 0 && d <= days[m as usize - 1];
        (real && &s[4..5] == "-" && &s[7..8] == "-").then_some(())
    };
    let time = || {
        let (h, m, sec) = (digits(11..13)?, digits(14..16)?, digits(17..19)?);
        if h > 23 || m > 59 || sec > 59 || !matches!(s.as_bytes()[10], b'T' | b' ') || s.as_bytes()[13] != b':' || s.as_bytes()[16] != b':' {
            return None;
        }
        let mut rest = &s[19..];
        if let Some(f) = rest.strip_prefix('.') {
            let n = f.bytes().take_while(u8::is_ascii_digit).count();
            if n == 0 {
                return None;
            }
            rest = &f[n..];
        }
        let zone = match rest.as_bytes() {
            [] | [b'Z'] => true,
            [b'+' | b'-', h1, h2, b':', m1, m2] => [h1, h2, m1, m2].iter().all(|b| b.is_ascii_digit()) && (h1, h2) < (&b'2', &b'4') && *m1 < b'6',
            _ => false,
        };
        zone.then_some(())
    };
    match s.len() {
        10 if s.is_ascii() && day().is_some() => Text::Date,
        19.. if s.is_ascii() && day().is_some() && time().is_some() => Text::DateTime,
        _ => Text::Plain,
    }
}

/// The merged shape of a JSON text, ready to be written as classes of any style.
#[derive(Clone, Debug)]
pub struct Model {
    root: Fields,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReadError {
    /// Why, with the place.
    NotJson(String),
    /// Valid JSON without an object at its root (or in the root's list).
    NoObject,
}

impl Model {
    pub fn read(text: &str) -> Result<Model, ReadError> {
        let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| ReadError::NotJson(e.to_string()))?;
        let mut shape = Shape::default();
        shape.add(&v);
        while shape.object.is_none() {
            shape = *shape.list.take().ok_or(ReadError::NoObject)?;
        }
        shape.object.map(|root| Model { root }).ok_or(ReadError::NoObject)
    }

    pub fn classes(&self, o: &Options) -> Classes {
        let mut w = Writer { o, imports: BTreeMap::new(), names: o.taken.iter().cloned().collect(), done: Vec::new(), done_names: HashSet::new() };
        w.class(&self.root, o.root, "");
        w.done_names = w.done.iter().map(|c| c.name.clone()).collect();
        let code: Vec<String> = std::mem::take(&mut w.done).iter().map(|c| w.write(c)).collect();
        Classes { code: code.join("\n\n"), imports: w.imports }
    }
}

/// Names the generated code uses: a field or a class called like one of them would hide it.
const USED: &[&str] = &[
    "Any", "BaseModel", "Dict", "Field", "List", "NotRequired", "Optional", "TypedDict", "Union", "bool", "dataclass", "date", "datetime", "dict", "float", "int",
    "list", "str",
];

/// Attributes of `pydantic.BaseModel` that a field may not replace.
const MODEL_ATTRIBUTES: &[&str] = &[
    "construct", "copy", "dict", "from_orm", "json", "model_computed_fields", "model_config", "model_construct", "model_copy", "model_dump",
    "model_dump_json", "model_extra", "model_fields", "model_fields_set", "model_json_schema", "model_parametrized_name", "model_post_init", "model_rebuild",
    "model_validate", "model_validate_json", "model_validate_strings", "parse_file", "parse_obj", "parse_raw", "schema", "schema_json", "update_forward_refs",
    "validate",
];

#[derive(Clone, Debug, PartialEq)]
struct Field {
    key: String,
    ty: String,
    optional: bool,
}

struct Class {
    name: String,
    /// The name it was meant to have.
    hint: String,
    fields: Vec<Field>,
}

struct Writer<'a> {
    o: &'a Options<'a>,
    imports: BTreeMap<&'static str, BTreeSet<&'static str>>,
    /// Names no new class may have.
    names: HashSet<String>,
    done: Vec<Class>,
    /// The classes' names, once all are known.
    done_names: HashSet<String>,
}

impl Writer<'_> {
    fn import(&mut self, module: &'static str, name: &'static str) -> &'static str {
        self.imports.entry(module).or_default().insert(name);
        name
    }

    fn free_name(&self, hint: &str, parent: &str) -> String {
        let free = |n: &str| !self.names.contains(n) && !USED.contains(&n);
        let long = format!("{parent}{hint}");
        let numbered = (2u32..).map(|i| format!("{long}{i}"));
        [hint.to_string(), long.clone()].into_iter().chain(numbered).find(|n| free(n)).unwrap_or_default()
    }

    /// The name of the class for these objects, written now unless an equal one was.
    fn class(&mut self, f: &Fields, hint: &str, parent: &str) -> String {
        let name = self.free_name(hint, parent);
        // Taken before the classes inside it look for theirs.
        self.names.insert(name.clone());
        let mut fields = Vec::new();
        for (key, shape) in &f.fields {
            let ty = self.ty(shape, &class_name(key), &name);
            fields.push(Field { key: key.clone(), ty, optional: shape.seen < f.count });
        }
        if let Some(same) = self.done.iter().find(|c| c.hint == hint && c.fields == fields) {
            self.names.remove(&name);
            return same.name.clone();
        }
        self.done.push(Class { name: name.clone(), hint: hint.to_string(), fields });
        name
    }

    fn ty(&mut self, s: &Shape, hint: &str, parent: &str) -> String {
        let mut any_of: Vec<String> = Vec::new();
        if s.boolean {
            any_of.push("bool".into());
        }
        if s.float || s.int {
            any_of.push(if s.float { "float" } else { "int" }.into());
        }
        if let Some(t) = s.text {
            // Only Pydantic turns the text into a date by itself.
            let name = match t {
                Text::Date if self.o.style == Style::Pydantic => "date",
                Text::DateTime if self.o.style == Style::Pydantic => "datetime",
                _ => "str",
            };
            any_of.push(match name {
                "str" => name.into(),
                _ if self.o.datetime_module => format!("datetime.{name}"),
                _ => self.import("datetime", name).into(),
            });
        }
        let modern = self.o.python >= (3, 9);
        if let Some(items) = &s.list {
            let item = if items.seen == 0 { self.import("typing", "Any").to_string() } else { self.ty(items, &singular(hint), parent) };
            any_of.push(format!("{}[{item}]", if modern { "list" } else { self.import("typing", "List") }));
        }
        if let Some(o) = &s.object {
            if o.fields.is_empty() {
                let any = self.import("typing", "Any");
                any_of.push(format!("{}[str, {any}]", if modern { "dict" } else { self.import("typing", "Dict") }));
            } else {
                any_of.push(self.class(o, hint, parent));
            }
        }
        let ty = match any_of.as_slice() {
            // Only ever null.
            [] => return self.import("typing", "Any").into(),
            [one] => one.clone(),
            _ if self.o.python >= (3, 10) => any_of.join(" | "),
            _ => format!("{}[{}]", self.import("typing", "Union"), any_of.join(", ")),
        };
        if s.null {
            self.or_none(&ty)
        } else {
            ty
        }
    }

    fn or_none(&mut self, ty: &str) -> String {
        if ty == "Any" || ty.ends_with(" | None") || ty.starts_with("Optional[") {
            ty.to_string()
        } else if self.o.python >= (3, 10) {
            format!("{ty} | None")
        } else {
            format!("{}[{ty}]", self.import("typing", "Optional"))
        }
    }

    fn write(&mut self, c: &Class) -> String {
        match self.o.style {
            Style::Pydantic => self.pydantic(c),
            Style::Dataclass => self.dataclass(c),
            Style::TypedDict => self.typed_dict(c),
        }
    }

    /// Whether `key` can be the attribute's name as it is.
    fn plain(&self, key: &str) -> bool {
        is_python_name(key) && !USED.contains(&key) && !self.done_names.contains(key)
    }

    /// The attribute for each field: its key where that can be one, else a name made from it.
    fn attributes(&self, c: &Class) -> Vec<String> {
        let pydantic = self.o.style == Style::Pydantic;
        let ok = |k: &str| self.plain(k) && !(pydantic && (k.starts_with('_') || MODEL_ATTRIBUTES.contains(&k)));
        let mut used: HashSet<String> = c.fields.iter().filter(|f| ok(&f.key)).map(|f| f.key.clone()).collect();
        let attribute = |f: &Field| {
            if ok(&f.key) {
                return f.key.clone();
            }
            let words: Vec<&str> = f.key.split(|c: char| !(c.is_ascii_alphanumeric() || c.is_alphabetic())).filter(|w| !w.is_empty()).collect();
            let mut name = words.join("_");
            if !name.starts_with(char::is_alphabetic) {
                name = if name.is_empty() { "field".into() } else { format!("field_{name}") };
            }
            if !ok(&name) {
                name.push('_');
            }
            let free = (1..).map(|i| if i == 1 { name.clone() } else { format!("{name}_{i}") }).find(|n| !used.contains(n)).unwrap_or(name.clone());
            used.insert(free.clone());
            free
        };
        c.fields.iter().map(attribute).collect()
    }

    fn pydantic(&mut self, c: &Class) -> String {
        let mut out = format!("class {}({}):\n", c.name, self.import("pydantic", "BaseModel"));
        for (f, name) in c.fields.iter().zip(self.attributes(c)) {
            let ty = if f.optional { self.or_none(&f.ty) } else { f.ty.clone() };
            let alias = (name != f.key).then(|| format!("alias={}", quoted(&f.key)));
            let value = match (f.optional, alias) {
                (false, None) => String::new(),
                (true, None) => " = None".into(),
                (false, Some(a)) => format!(" = {}({a})", self.import("pydantic", "Field")),
                (true, Some(a)) => format!(" = {}(default=None, {a})", self.import("pydantic", "Field")),
            };
            out.push_str(&format!("    {name}: {ty}{value}\n"));
        }
        or_pass(out, c)
    }

    fn dataclass(&mut self, c: &Class) -> String {
        let mut out = format!("@{}\nclass {}:\n", self.import("dataclasses", "dataclass"), c.name);
        let names = self.attributes(c);
        // A field without a default may not follow one that has it.
        for optional in [false, true] {
            for (f, name) in c.fields.iter().zip(&names).filter(|(f, _)| f.optional == optional) {
                let ty = if optional { self.or_none(&f.ty) } else { f.ty.clone() };
                let value = if optional { " = None" } else { "" };
                let note = if *name == f.key { String::new() } else { format!("  # {} in the JSON", quoted(&f.key)) };
                out.push_str(&format!("    {name}: {ty}{value}{note}\n"));
            }
        }
        or_pass(out, c)
    }

    fn typed_dict(&mut self, c: &Class) -> String {
        let base = self.import("typing", "TypedDict");
        if self.o.python >= (3, 11) || !c.fields.iter().any(|f| f.optional) {
            let mut fields = c.fields.clone();
            for f in fields.iter_mut().filter(|f| f.optional) {
                f.ty = format!("{}[{}]", self.import("typing", "NotRequired"), f.ty);
            }
            return self.typed_dict_part(&c.name, base, &fields, true);
        }
        // Before NotRequired the keys that are always there live in a class of their own.
        let (optional, required): (Vec<Field>, Vec<Field>) = c.fields.iter().cloned().partition(|f| f.optional);
        if required.is_empty() {
            return self.typed_dict_part(&c.name, base, &optional, false);
        }
        let first = format!("_{}Required", c.name);
        let mut out = self.typed_dict_part(&first, base, &required, true);
        out.push_str("\n\n");
        if optional.iter().all(|f| self.key_in_class(&f.key)) {
            out.push_str(&self.typed_dict_part(&c.name, &first, &optional, false));
        } else {
            let second = format!("_{}Optional", c.name);
            out.push_str(&self.typed_dict_part(&second, base, &optional, false));
            out.push_str(&format!("\n\nclass {}({first}, {second}):\n    pass\n", c.name));
        }
        out
    }

    /// Whether `key` can be written in the body of a TypedDict class (`__x` would be mangled).
    fn key_in_class(&self, key: &str) -> bool {
        self.plain(key) && !key.starts_with("__")
    }

    fn typed_dict_part(&self, name: &str, base: &str, fields: &[Field], total: bool) -> String {
        let total = if total { "" } else { ", total=False" };
        if fields.iter().all(|f| self.key_in_class(&f.key)) {
            let body: String = fields.iter().map(|f| format!("    {}: {}\n", f.key, f.ty)).collect();
            return format!("class {name}({base}{total}):\n{}", if body.is_empty() { "    pass\n" } else { &body });
        }
        // Keys that are no Python names: the form that takes a dict.
        let body: String = fields.iter().map(|f| format!("    {}: {},\n", quoted(&f.key), f.ty)).collect();
        format!("{name} = {base}({}, {{\n{body}}}{total})\n", quoted(name))
    }
}

fn or_pass(mut out: String, c: &Class) -> String {
    if c.fields.is_empty() {
        out.push_str("    pass\n");
    }
    out
}

/// A Python string literal: JSON's escapes mean the same there.
fn quoted(s: &str) -> String {
    Value::from(s).to_string()
}

/// A name Python accepts. Letters of other alphabets are fine, other digits and marks are not.
pub fn is_python_name(s: &str) -> bool {
    is_identifier(s) && s.chars().all(|c| c == '_' || c.is_ascii_alphanumeric() || c.is_alphabetic())
}

/// `shipping_address` → `ShippingAddress`.
fn class_name(key: &str) -> String {
    let mut out = String::new();
    for w in key.split(|c: char| !(c.is_ascii_alphanumeric() || c.is_alphabetic())) {
        let mut c = w.chars();
        out.extend(c.next().into_iter().flat_map(char::to_uppercase));
        out.push_str(c.as_str());
    }
    if out.starts_with(char::is_alphabetic) && is_identifier(&out) {
        out
    } else {
        format!("Item{out}")
    }
}

/// The class of one item of the list `Orders`.
fn singular(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    // An ending with more than a letter before it.
    let ends = |e: &str| name.len() > e.len() + 1 && lower.ends_with(e);
    let cut = |n: usize| name[..name.len() - n].to_string();
    if lower.ends_with("children") {
        cut(3)
    } else if lower.ends_with("people") {
        format!("{}rson", cut(4))
    } else if lower.ends_with("series") || ends("ss") || ends("us") || ends("is") || !ends("s") {
        format!("{name}Item")
    } else if lower.ends_with("movies") || lower.ends_with("cookies") {
        cut(1)
    } else if ends("ies") {
        format!("{}y", cut(3))
    } else if ["sses", "shes", "ches", "xes", "zes"].iter().any(|e| ends(e)) {
        cut(2)
    } else {
        cut(1)
    }
}

/// `import datetime` at the top of the file.
pub fn has_datetime_module(tree: &Tree, text: &str) -> bool {
    imports(tree, text).iter().any(|i| i.from.is_none() && i.names.iter().any(|(what, bound)| what == "datetime" && bound == "datetime"))
}

/// The edits (byte ranges) that put `c` into the module `text`: the classes at the top level
/// near `caret`, after its statement and after the imports, and the imports it lacks.
pub fn insertion(tree: &Tree, text: &str, caret: usize, c: &Classes) -> Vec<(Range<usize>, String)> {
    let line_start = |b: usize| text[..b].rfind('\n').map_or(0, |i| i + 1);
    let line_end = |b: usize| text[b..].find('\n').map_or(text.len(), |i| b + i + 1);
    let mut at = line_start(caret);
    let root = tree.root_node();
    let mut walk = root.walk();
    // The first line of the comment block the caret is in or right after.
    let mut block: Option<(usize, usize)> = None;
    for n in root.named_children(&mut walk) {
        if n.start_byte() > caret {
            break;
        }
        if n.kind() == "comment" {
            let row = n.start_position().row;
            let start = block.filter(|(_, last)| last + 1 == row).map_or(line_start(n.start_byte()), |(s, _)| s);
            block = Some((start, row));
            if caret <= n.end_byte() {
                at = start;
            }
        } else {
            block = None;
            if caret <= n.end_byte() {
                at = line_end(n.end_byte());
            }
        }
    }
    // `import_edit` also knows the `from __future__` imports.
    let at = at.max(import_row_byte(tree, text)).max(import_edit(tree, text, "").0.start);

    let have = imports(tree, text);
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let mut new = Vec::new();
    for (module, names) in &c.imports {
        let from: Vec<_> = have.iter().filter(|i| i.from.as_deref() == Some(module)).collect();
        let missing: Vec<&str> = names.iter().copied().filter(|n| !from.iter().any(|i| i.names.iter().any(|(what, bound)| what == n && bound == n))).collect();
        if missing.is_empty() {
            continue;
        }
        // A plain one-line import takes the new names; others are left alone.
        let plain = from.iter().map(|i| (i.range.start, text[i.range.clone()].trim_end())).find(|(_, t)| !t.contains(['(', '#', '\\', ';', '*', '\n']));
        match plain {
            Some((start, t)) => edits.push((start + t.len()..start + t.len(), format!(", {}", missing.join(", ")))),
            None => new.push((*module, missing)),
        }
    }
    let import = (!new.is_empty()).then(|| import_edit(tree, text, &import_lines(new)));
    // The new imports may go to the very place the classes do.
    let (mut code, before) = match import {
        Some((r, line)) if r.start == at => (line.clone(), format!("{}{line}", &text[..at])),
        Some(e) => {
            edits.push(e);
            (String::new(), text[..at].to_string())
        }
        None => (String::new(), text[..at].to_string()),
    };
    // Two blank lines around the classes.
    let newlines = |blank: &str| blank.matches('\n').count();
    if !before.trim().is_empty() {
        code.push_str(&"\n".repeat(3usize.saturating_sub(newlines(&before[before.trim_end().len()..]))));
    }
    code.push_str(&c.code);
    let rest = &text[at..];
    if !rest.trim().is_empty() {
        code.push_str(&"\n".repeat(2usize.saturating_sub(newlines(&rest[..rest.len() - rest.trim_start().len()]))));
    }
    edits.push((at..at, code));
    edits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(style: Style, python: (u32, u32)) -> Options<'static> {
        Options { style, root: "Root", python, taken: &[], datetime_module: false }
    }

    /// The generated module; run by a real Python when there is one.
    fn generate(json: &str, style: Style, python: (u32, u32)) -> String {
        let c = Model::read(json).unwrap().classes(&options(style, python));
        run_python(&c.preview());
        c.code
    }

    /// Compiles the code, and runs it unless it needs a package that is not installed.
    fn run_python(code: &str) {
        use std::io::Write;
        use std::process::{Command, Stdio};
        const CHECK: &str = "import sys\ncode = compile(sys.stdin.buffer.read().decode(), 'classes.py', 'exec')\ntry:\n    exec(code, {'__name__': 'classes'})\nexcept ModuleNotFoundError:\n    pass\n";
        let works = Command::new(platform::python::Layout::host().default_python()).args(["-I", "-c", "print(1)"]).output().is_ok_and(|o| o.status.success());
        if !works {
            return;
        }
        let mut p = Command::new(platform::python::Layout::host().default_python()).args(["-I", "-c", CHECK]).stdin(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        p.stdin.take().unwrap().write_all(code.as_bytes()).unwrap();
        let out = p.wait_with_output().unwrap();
        assert!(out.status.success(), "{code}\n{}", String::from_utf8_lossy(&out.stderr));
    }

    const ORDER: &str = r#"{"id": 1, "created_at": "2024-05-31T10:20:30Z", "day": "2024-02-29", "customer": {"name": "x", "address": {"city": "a"}},
        "items": [{"sku": "a", "price": 1, "tags": []}, {"sku": "b", "price": 1.5, "note": null, "tags": ["n"]}], "extra": {}, "gone": null, "mixed": [1, "a", null]}"#;

    #[test]
    fn pydantic_models() {
        assert_eq!(
            generate(ORDER, Style::Pydantic, (3, 12)),
            "class Address(BaseModel):\n    city: str\n\n\n\
             class Customer(BaseModel):\n    name: str\n    address: Address\n\n\n\
             class Item(BaseModel):\n    sku: str\n    price: float\n    tags: list[str]\n    note: Any = None\n\n\n\
             class Root(BaseModel):\n    id: int\n    created_at: datetime\n    day: date\n    customer: Customer\n    items: list[Item]\n    extra: dict[str, Any]\n    gone: Any\n    mixed: list[int | str | None]\n"
        );
        let c = Model::read(ORDER).unwrap().classes(&options(Style::Pydantic, (3, 12)));
        assert!(c.preview().starts_with("from datetime import date, datetime\nfrom typing import Any\n\nfrom pydantic import BaseModel\n\n\nclass Address"), "{}", c.preview());
    }

    #[test]
    fn older_pythons() {
        let code = generate(ORDER, Style::Dataclass, (3, 8));
        assert!(code.contains("mixed: List[Optional[Union[int, str]]]"), "{code}");
        assert!(code.contains("extra: Dict[str, Any]"), "{code}");
        assert!(code.contains("created_at: str"), "{code}");
        assert!(generate(ORDER, Style::Pydantic, (3, 9)).contains("mixed: list[Optional[Union[int, str]]]"));
    }

    #[test]
    fn missing_keys_are_optional() {
        let j = r#"[{"a": 1, "b": {"x": 1}}, {"b": null, "c": true}]"#;
        assert_eq!(generate(j, Style::Dataclass, (3, 13)), "@dataclass\nclass B:\n    x: int\n\n\n@dataclass\nclass Root:\n    b: B | None\n    a: int | None = None\n    c: bool | None = None\n");
        assert!(generate(j, Style::TypedDict, (3, 11)).ends_with("class Root(TypedDict):\n    a: NotRequired[int]\n    b: B | None\n    c: NotRequired[bool]\n"));
        assert!(generate(j, Style::TypedDict, (3, 10)).ends_with(
            "class _RootRequired(TypedDict):\n    b: B | None\n\n\nclass Root(_RootRequired, total=False):\n    a: int\n    c: bool\n"
        ));
        assert!(generate(r#"[{"a": 1}, {}]"#, Style::TypedDict, (3, 9)).starts_with("class Root(TypedDict, total=False):\n    a: int\n"));
    }

    #[test]
    fn keys_that_are_no_names() {
        let j = r#"[{"class": 1, "content-type": "x", "content type": "y", "2fa": true, "_id": "z", "json": 1, "date": "2024-01-01", "é": 1, "": 0, "q\"\n": 0}, {"class": 2, "json": 3}]"#;
        let code = generate(j, Style::Pydantic, (3, 12));
        for line in [
            "class_: int = Field(alias=\"class\")",
            "content_type: str | None = Field(default=None, alias=\"content-type\")",
            "content_type_2: str | None = Field(default=None, alias=\"content type\")",
            "field_2fa: bool | None = Field(default=None, alias=\"2fa\")",
            "id: str | None = Field(default=None, alias=\"_id\")",
            "json_: int = Field(alias=\"json\")",
            "date_: date | None = Field(default=None, alias=\"date\")",
            "é: int | None = None",
            "field: int | None = Field(default=None, alias=\"\")",
            "q: int | None = Field(default=None, alias=\"q\\\"\\n\")",
        ] {
            assert!(code.contains(&format!("    {line}\n")), "{line}\n{code}");
        }
        assert!(generate(j, Style::Dataclass, (3, 12)).contains("    class_: int  # \"class\" in the JSON\n"));
        assert!(generate(j, Style::TypedDict, (3, 12)).starts_with("Root = TypedDict(\"Root\", {\n    \"class\": int,\n    \"content-type\": NotRequired[str],\n"));
        let old = generate(j, Style::TypedDict, (3, 8));
        assert!(old.contains("_RootRequired = TypedDict(") && old.contains("}, total=False)") && old.ends_with("class Root(_RootRequired, _RootOptional):\n    pass\n"), "{old}");
    }

    #[test]
    fn class_names() {
        let j = r#"{"a": {"owner": {"x": 1}}, "b": {"owner": {"y": 1}}, "c": {"owner": {"x": 5}}, "root": {"z": 1}, "list": [{"k": 1}], "Any": {"n": 1}, "data": [[{"m": 1}]], "1st": {"o": 1}, "none": {"p": 1}}"#;
        let code = generate(j, Style::Dataclass, (3, 12));
        let names: Vec<&str> = code.lines().filter_map(|l| l.strip_prefix("class ")?.strip_suffix(':')).collect();
        assert_eq!(names, ["Owner", "A", "BOwner", "B", "C", "RootRoot", "ListItem", "RootAny", "DataItemItem", "Item1st", "ItemNone", "Root"]);
        assert!(code.contains("class C:\n    owner: Owner\n"), "{code}");
        for (many, one) in [("Orders", "Order"), ("Categories", "Category"), ("Addresses", "Address"), ("Boxes", "Box"), ("Status", "StatusItem"), ("Data", "DataItem"), ("Children", "Child"), ("Movies", "Movie"), ("People", "Person"), ("É", "ÉItem")] {
            assert_eq!(singular(many), one);
        }
    }

    #[test]
    fn dates_only_when_sure() {
        for d in ["2024-05-31T10:20:30", "2024-05-31 10:20:30.123456", "2024-05-31T10:20:30Z", "2024-05-31T23:59:59.5-03:30"] {
            assert_eq!(text_kind(d), Text::DateTime, "{d}");
        }
        for d in ["", "2024-05", "2024-02-30", "2023-02-29", "0000-01-01", "2024-13-01", "2024/05/31", "2024-05-31T10:20", "2024-05-31T24:00:00", "2024-05-31T10:20:30.", "2024-05-31T10:20:30+99:00", "2024-05-31T10:20:30 x", "20240531aa", "2024-05-3é"] {
            assert_eq!(text_kind(d), Text::Plain, "{d}");
        }
        assert!(generate(r#"[{"d": "2024-01-01"}, {"d": "soon"}]"#, Style::Pydantic, (3, 12)).contains("d: str"));
    }

    #[test]
    fn what_is_no_object() {
        for j in ["1", "[]", "[1, 2]", "\"x\"", "null", "[[\"a\"]]"] {
            assert_eq!(Model::read(j).unwrap_err(), ReadError::NoObject, "{j}");
        }
        assert!(matches!(Model::read("{'a': 1}"), Err(ReadError::NotJson(_))));
        assert_eq!(generate("{}", Style::Pydantic, (3, 12)), "class Root(BaseModel):\n    pass\n");
    }

    fn insert(text: &str, caret: usize, json: &str) -> String {
        let s = syntax::parse_full(syntax::Lang::Python, text, None).expect("a tree");
        let taken = syntax::signature::top_names(&s, text);
        let o = Options { taken: &taken, datetime_module: has_datetime_module(&s, text), ..options(Style::Pydantic, (3, 12)) };
        let mut edits = insertion(&s, text, caret, &Model::read(json).unwrap().classes(&o));
        // From the end, so that the ranges stay right.
        edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
        let mut out = text.to_string();
        for (r, t) in edits {
            out.replace_range(r, &t);
        }
        let s = syntax::parse_full(syntax::Lang::Python, &out, None).expect("a tree");
        assert!(!s.root_node().has_error(), "{out}");
        out
    }

    #[test]
    fn where_it_goes() {
        let j = r#"{"a": null}"#;
        let class = "class Root(BaseModel):\n    a: Any\n";
        assert_eq!(insert("", 0, j), format!("from typing import Any\n\nfrom pydantic import BaseModel\n\n\n{class}"));
        let t = "import os\nfrom typing import List\n\nX = 1\n\ndef f():\n    pass\n\n# about g\n# more\ndef g(): pass\n";
        let head = "import os\nfrom typing import List, Any\nfrom pydantic import BaseModel\n";
        // On an import, in a function, on a comment above one, at the end.
        assert_eq!(insert(t, 2, j), format!("{head}\n\n{class}\n\nX = 1\n\ndef f():\n    pass\n\n# about g\n# more\ndef g(): pass\n"));
        let f = t.find("pass").unwrap();
        assert_eq!(insert(t, f, j), format!("{head}\nX = 1\n\ndef f():\n    pass\n\n\n{class}\n\n# about g\n# more\ndef g(): pass\n"));
        assert_eq!(insert(t, t.find("more").unwrap(), j), insert(t, f + 5, j));
        assert!(insert(t, t.len(), j).ends_with(&format!("def g(): pass\n\n\n{class}")));
        assert!(insert("import datetime\nx = 1", 21, r#"{"d": "2024-01-01"}"#).ends_with("x = 1\n\n\nclass Root(BaseModel):\n    d: datetime.date\n"));
        assert!(insert("class Root: pass\n", 0, "{}").contains("class Root2(BaseModel)"));
    }
}
