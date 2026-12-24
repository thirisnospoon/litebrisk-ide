//! A test for the function, method or class under the caret: its import, the object it needs, a
//! call with every required argument, and a place for the expected value. Writes a new module or
//! adds to one that exists, in pytest's or unittest's way.

use crate::generate::{class_named, Method};
use crate::signature::{imports, parse_params, top_definition, Edit, Param, ParamKind};
use crate::{parse_full, ClassInfo, Lang};
use std::ops::Range;
use tree_sitter::Tree;

/// What the test is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subject {
    pub class: Option<ClassInfo>,
    /// The function, or the methods to test (a whole class: its public ones).
    functions: Vec<Method>,
    /// The class takes its fields as arguments (`@dataclass`, a pydantic model).
    by_fields: bool,
}

/// How the project tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub unittest: bool,
    /// The pytest plugin that runs `async def` tests (`asyncio`, `anyio`); without one they
    /// call `asyncio.run`.
    pub async_mark: Option<&'static str>,
}

/// The test module's new text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Written {
    pub text: String,
    /// The expected value to type over, or the name of a test that was there already.
    pub select: Range<usize>,
}

/// Where the text to type over begins and ends while the module is put together.
const MARK: char = '\u{1}';
/// A class with more methods gets tests for the first of them.
const MAX_METHODS: usize = 20;

impl Subject {
    /// The function or class around `byte`. A function in a function cannot be imported: the
    /// outer one is meant.
    pub fn at(tree: &Tree, text: &str, byte: usize) -> Option<Subject> {
        // From the line's first character: the caret can be on the indentation or a decorator.
        let line = text[..byte].rfind('\n').map_or(0, |i| i + 1);
        let first = line + text[line..].find(|c: char| !matches!(c, ' ' | '\t')).unwrap_or(0);
        let node = tree.root_node().descendant_for_byte_range(first, first)?;
        let mut defs: Vec<_> = std::iter::successors(Some(node), |n| n.parent())
            .filter_map(|n| if n.kind() == "decorated_definition" { n.child_by_field_name("definition") } else { Some(n) })
            .filter(|n| matches!(n.kind(), "function_definition" | "class_definition"))
            .collect();
        defs.dedup();
        let outer = defs.pop()?;
        let name_of = |n: tree_sitter::Node| n.child_by_field_name("name").and_then(|n| text.get(n.byte_range())).map(str::to_string);
        let name = name_of(outer)?;
        if outer.kind() == "function_definition" {
            return Some(Subject { class: None, functions: vec![function(outer, text)?], by_fields: false });
        }
        let class = class_named(tree, text, &name, Some(outer.start_position().row))?;
        let method = defs.pop().filter(|d| d.kind() == "function_definition").and_then(name_of).filter(|n| n != "__init__");
        let functions = match method {
            Some(m) => class.methods.iter().find(|x| x.name == m && !again(x)).cloned().into_iter().collect(),
            None => class.methods.iter().filter(|m| !m.name.starts_with('_') && !again(m)).take(MAX_METHODS).cloned().collect(),
        };
        let decorators = outer.parent().filter(|p| p.kind() == "decorated_definition").and_then(|p| text.get(p.start_byte()..outer.start_byte())).unwrap_or_default();
        let by_fields = ["dataclass", "@define", "@frozen", "@attr.s"].iter().any(|d| decorators.contains(d))
            || class.bases.iter().any(|(b, _)| matches!(b.as_str(), "BaseModel" | "BaseSettings" | "NamedTuple" | "SQLModel" | "Struct"));
        Some(Subject { class: Some(class), functions, by_fields })
    }

    /// The name to import.
    pub fn name(&self) -> &str {
        match &self.class {
            Some(c) => &c.name,
            None => &self.functions[0].name,
        }
    }

    fn test_class(&self) -> String {
        format!("Test{}", if self.class.is_some() { self.name().to_string() } else { camel(self.name()) })
    }
}

fn function(def: tree_sitter::Node, text: &str) -> Option<Method> {
    let of = |field: &str| def.child_by_field_name(field).and_then(|n| text.get(n.byte_range()));
    Some(Method {
        name: of("name")?.to_string(),
        params: of("parameters").and_then(|p| p.strip_prefix('(')?.strip_suffix(')')).unwrap_or_default().to_string(),
        returns: of("return_type").map(str::to_string),
        decorators: Vec::new(),
        is_async: text.get(def.start_byte()..).is_some_and(|t| t.starts_with("async")),
    })
}

/// Another definition of a name that is there: a property's setter, a typing overload.
fn again(m: &Method) -> bool {
    m.decorators.iter().any(|d| d.ends_with(".setter") || d.ends_with(".deleter") || d.contains("overload"))
}

fn has(m: &Method, decorator: &str) -> bool {
    m.decorators.iter().any(|d| d.trim_start_matches('@').rsplit('.').next() == Some(decorator))
}

/// `area_total` → `AreaTotal`.
pub fn camel(s: &str) -> String {
    let part = |p: &str| p.chars().next().map(|c| c.to_uppercase().chain(p.chars().skip(1)).collect::<String>()).unwrap_or_default();
    s.split('_').map(part).collect()
}

/// `HTTPClient` → `http_client`.
pub fn snake(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::new();
    for (i, ch) in c.iter().enumerate() {
        let starts = ch.is_uppercase() && i > 0 && c[i - 1] != '_' && (!c[i - 1].is_uppercase() || c.get(i + 1).is_some_and(|n| n.is_lowercase()));
        if starts {
            out.push('_');
        }
        out.extend(ch.to_lowercase());
    }
    out
}

/// The name of a test for `name`.
pub fn test_name(name: &str) -> String {
    format!("test_{}", name.trim_matches('_'))
}

/// A value of the annotated type to start from; `...` when it is not a plain one.
fn sample(annotation: Option<&str>) -> &'static str {
    let Some(a) = annotation.map(|a| a.trim().trim_matches(['"', '\''])) else { return "..." };
    if a == "None" || a.starts_with("Optional[") || a.split('|').any(|p| p.trim() == "None") {
        return "None";
    }
    match a.split('[').next().unwrap_or(a).rsplit('.').next().unwrap_or(a).trim() {
        "int" => "0",
        "float" => "0.0",
        "bool" => "False",
        "str" => "\"\"",
        "bytes" => "b\"\"",
        "list" | "List" | "Sequence" | "Iterable" | "Collection" => "[]",
        "dict" | "Dict" | "Mapping" | "MutableMapping" => "{}",
        "set" | "Set" => "set()",
        "tuple" | "Tuple" => "()",
        _ => "...",
    }
}

/// The arguments of a call that gives every parameter without a default.
fn arguments(params: &[Param], bound: bool) -> String {
    // Before a bare `/` they go by position.
    let positional = params.iter().position(|p| p.kind == ParamKind::Separator && p.text == "/").unwrap_or(0);
    let needed = params.iter().enumerate().skip(usize::from(bound)).filter(|(_, p)| !p.default && matches!(p.kind, ParamKind::Plain | ParamKind::KeywordOnly));
    let args = needed.map(|(i, p)| {
        let value = sample(p.text.split_once(':').map(|(_, a)| a));
        if i < positional { value.to_string() } else { format!("{}={value}", p.name) }
    });
    args.collect::<Vec<_>>().join(", ")
}

/// `Shape(width=0, height=0)`: by `__init__`, or by the fields of a dataclass or a model.
fn construct(s: &Subject, c: &ClassInfo) -> String {
    let args = match c.methods.iter().find(|m| m.name == "__init__") {
        Some(init) => arguments(&parse_params(&init.params).unwrap_or_default(), true),
        None if s.by_fields => {
            let fields = c.class_fields.iter().filter(|f| f.default.is_none()).filter_map(|f| Some((f, f.annotation.as_deref()?)));
            fields.filter(|(_, a)| !a.contains("ClassVar")).map(|(f, a)| format!("{}={}", f.name, sample(Some(a)))).collect::<Vec<_>>().join(", ")
        }
        None => String::new(),
    };
    format!("{}({args})", c.name)
}

/// How a test gets the object whose method it calls.
enum Object {
    /// A function, or a method of the class itself: nothing to make.
    None,
    /// A fixture or `self.…` of `setUp`.
    Ready(String),
    /// Made in the test.
    Inline(String),
}

struct Body {
    is_async: bool,
    lines: Vec<String>,
}

fn body(subject: &Subject, f: &Method, object: &Object, style: Style, async_test: bool) -> Body {
    let class = subject.class.as_ref();
    let on_class = class.is_some() && (has(f, "staticmethod") || has(f, "classmethod"));
    let property = class.is_some() && f.decorators.iter().any(|d| d.contains("property"));
    let mut lines = Vec::new();
    let receiver = match (class, object) {
        (None, _) => String::new(),
        (Some(c), _) if on_class => format!("{}.", c.name),
        (Some(_), Object::Ready(name)) => format!("{name}."),
        (Some(c), Object::Inline(name)) => {
            lines.push(format!("{name} = {}", construct(subject, c)));
            format!("{name}.")
        }
        (Some(c), Object::None) => format!("{}.", construct(subject, c)),
    };
    let params = parse_params(&f.params).unwrap_or_default();
    let bound = class.is_some() && !has(f, "staticmethod");
    let mut call = format!("{receiver}{}", f.name);
    if !property {
        call = format!("{call}({})", arguments(&params, bound));
    }
    if f.is_async {
        call = if async_test { format!("await {call}") } else { format!("asyncio.run({call})") };
    }
    if f.returns.as_deref() == Some("None") {
        lines.push(call);
        lines.push(if style.unittest { format!("{MARK}self.fail(){MARK}") } else { format!("assert {MARK}False{MARK}") });
    } else {
        lines.push(format!("result = {call}"));
        lines.push(if style.unittest { format!("self.assertEqual(result, {MARK}...{MARK})") } else { format!("assert result == {MARK}...{MARK}") });
    }
    Body { is_async: f.is_async && async_test, lines }
}

/// Adds an import to `text` unless its name is there.
fn add_import(text: &mut String, module: &str, name: Option<&str>, place: &dyn Fn(&str, &str) -> Edit) {
    add_import_as(text, module, name, name.unwrap_or(module), place);
}

fn add_import_as(text: &mut String, module: &str, name: Option<&str>, used: &str, place: &dyn Fn(&str, &str) -> Edit) {
    let have = parse_full(Lang::Python, text, None).map(|t| imports(&t, text)).unwrap_or_default();
    let there = |i: &crate::signature::Import| match name {
        Some(n) => i.from.as_deref() == Some(module) && i.names.iter().any(|(bound, what)| what == n && bound == used),
        None => i.from.is_none() && i.names.iter().any(|(bound, what)| what == module && bound == used),
    };
    if have.iter().any(there) {
        return;
    }
    let line = import_line(module, name, used);
    let named = line.rsplit_once(" import ").map(|(_, n)| n);
    if let Some(n) = named {
        // A plain one-line import of the module takes one more name.
        let plain = |i: &&crate::signature::Import| i.from.as_deref() == Some(module) && !i.text.trim_end().contains(['(', '#', '\\', ';', '*', '\n']);
        if let Some(i) = have.iter().find(plain) {
            let end = i.range.start + i.text.trim_end().len();
            return text.insert_str(end, &format!(", {n}"));
        }
    }
    let (range, new) = place(text, &line);
    let end = range.start + new.find(&line).unwrap_or(0) + line.len();
    text.replace_range(range, &new);
    // Two blank lines between the first import and the code.
    let rest = &text[end..];
    let code = end + rest.len() - rest.trim_start().len();
    if have.is_empty() && code < text.len() {
        text.replace_range(end..code, "\n\n\n");
    }
}

fn import_line(module: &str, name: Option<&str>, used: &str) -> String {
    let alias = if name.unwrap_or(module) == used { String::new() } else { format!(" as {used}") };
    match name {
        Some(n) => format!("from {module} import {n}{alias}"),
        None => format!("import {module}{alias}"),
    }
}

/// `block` at the end of the module, after two blank lines.
fn append(text: &mut String, block: &str) {
    text.truncate(text.trim_end().len());
    if !text.is_empty() {
        text.push_str("\n\n\n");
    }
    text.push_str(block);
}

/// The test of `subject`, imported from `module`, in the test module `old` (empty: a new one).
/// `place(text, import)` says where an import goes. A test that exists already is not written
/// again; when all do, the text is unchanged and the first of them is selected.
pub fn write(subject: &Subject, module: &str, style: Style, old: &str, place: &dyn Fn(&str, &str) -> Edit) -> Option<Written> {
    let tree = parse_full(Lang::Python, old, None)?;
    let test_class = subject.test_class();
    let existing = class_named(&tree, old, &test_class, None).filter(|_| top_definition(&tree, old, &test_class).is_some());
    let in_class = style.unittest || subject.class.is_some();
    let there = |name: &str| if in_class { existing.as_ref().is_some_and(|c| c.methods.iter().any(|m| m.name == name)) } else { top_definition(&tree, old, name).is_some() };
    let new: Vec<&Method> = subject.functions.iter().filter(|f| !there(&test_name(&f.name))).collect();
    // A class with nothing to call still gets one test: of the object itself.
    let alone = subject.functions.is_empty();
    let alone_name = test_name(&snake(subject.name()));
    if (new.is_empty() && !alone) || (alone && there(&alone_name)) {
        let first = subject.functions.first().map_or(alone_name, |f| test_name(&f.name));
        let range = match &existing {
            Some(_) if in_class => top_definition(&tree, old, &test_class)?.range,
            _ => 0..old.len(),
        };
        let at = range.start + old[range].find(&format!("def {first}"))? + 4;
        return Some(Written { text: old.to_string(), select: at..at + first.len() });
    }

    let object = subject.class.as_ref().map(|c| snake(&c.name));
    let needs_object = |f: &&Method| !(has(f, "staticmethod") || has(f, "classmethod"));
    let wants_object = subject.class.is_some() && (alone || new.iter().any(needs_object));
    let class_text = existing.as_ref().and_then(|_| top_definition(&tree, old, &test_class)).map(|d| &old[d.range]).unwrap_or_default();
    let has_fixture = object.as_ref().is_some_and(|o| top_definition(&tree, old, o).is_some());
    let (made, get) = match &object {
        Some(o) if !wants_object => (None, Object::Ready(o.clone())),
        Some(o) if style.unittest && class_text.contains(&format!("self.{o} =")) => (None, Object::Ready(format!("self.{o}"))),
        Some(o) if style.unittest && existing.is_some() => (None, Object::Inline(o.clone())),
        Some(o) if style.unittest => (subject.class.as_ref().map(|c| format!("def setUp(self):\n    self.{o} = {}\n", construct(subject, c))), Object::Ready(format!("self.{o}"))),
        Some(o) if has_fixture => (None, Object::Ready(o.clone())),
        Some(o) => (subject.class.as_ref().map(|c| format!("@pytest.fixture\ndef {o}():\n    return {}\n", construct(subject, c))), Object::Ready(o.clone())),
        None => (None, Object::None),
    };
    // An `async def` test runs in a class made for it, or with a plugin.
    let any_async = new.iter().any(|f| f.is_async);
    let async_test = if style.unittest { existing.is_none() || class_text.contains("IsolatedAsyncioTestCase") } else { style.async_mark.is_some() };

    let mut tests: Vec<String> = Vec::new();
    for f in &new {
        let b = body(subject, f, &get, style, async_test);
        let uses_fixture = !style.unittest && needs_object(f);
        let params: Vec<&str> = in_class.then_some("self").into_iter().chain(object.as_deref().filter(|_| uses_fixture)).collect();
        let mark = style.async_mark.filter(|_| b.is_async && !style.unittest).map(|m| format!("@pytest.mark.{m}\n")).unwrap_or_default();
        let def = if b.is_async { "async def" } else { "def" };
        tests.push(format!("{mark}{def} {}({}):\n    {}\n", test_name(&f.name), params.join(", "), b.lines.join("\n    ")));
    }
    if let (true, Some(o)) = (alone, &object) {
        tests.push(match (&get, style.unittest) {
            (Object::Inline(_), _) => format!("def {alone_name}(self):\n    {o} = {}\n    self.assertEqual({o}, {MARK}...{MARK})\n", subject.class.as_ref().map(|c| construct(subject, c))?),
            (_, true) => format!("def {alone_name}(self):\n    self.assertEqual(self.{o}, {MARK}...{MARK})\n"),
            (_, false) => format!("def {alone_name}(self, {o}):\n    assert {o} == {MARK}...{MARK}\n"),
        });
    }

    let mut text = old.to_string();
    let mut members = Vec::new();
    let mut before = String::new();
    match made {
        Some(m) if style.unittest => members.push(m),
        Some(m) => before = format!("{m}\n\n"),
        None => {}
    }
    members.extend(tests);
    if !in_class {
        append(&mut text, &members.join("\n\n"));
    } else if let Some(c) = &existing {
        let block = indented(&members.join("\n"), &c.indent);
        let range = top_definition(&tree, old, &test_class)?.range;
        // Another fixture goes before the class, a lone `pass` makes room.
        if let Some(row) = c.pass_row {
            let start = old.split_inclusive('\n').take(row).map(str::len).sum::<usize>();
            let end = start + old[start..].find('\n').map_or(old.len() - start, |i| i + 1);
            text.replace_range(start..end, &block);
        } else {
            let nl = if old[..range.end].ends_with('\n') { "\n" } else { "\n\n" };
            text.insert_str(range.end, &format!("{nl}{block}"));
        }
        text.insert_str(range.start, &before);
    } else {
        let base = match (style.unittest, any_async) {
            (false, _) => "",
            (true, true) => "(IsolatedAsyncioTestCase)",
            (true, false) => "(TestCase)",
        };
        append(&mut text, &format!("{before}class {test_class}{base}:\n{}", indented(&members.join("\n"), "    ")));
    }

    // Before the imports: their text has no marks.
    if any_async && !async_test {
        add_import(&mut text, "asyncio", None, place);
    }
    if style.unittest && existing.is_none() {
        add_import(&mut text, "unittest", Some(if any_async { "IsolatedAsyncioTestCase" } else { "TestCase" }), place);
    } else if text.contains("@pytest.") {
        add_import(&mut text, "pytest", None, place);
    }
    add_import(&mut text, module, Some(subject.name()), place);

    let from = text.find(MARK)?;
    let len = text[from + 1..].find(MARK)?;
    Some(Written { text: text.replace(MARK, ""), select: from..from + len })
}

/// `from module import name as used`; without a name the module itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub module: String,
    pub name: Option<String>,
    pub used: String,
}

/// A test called `name` with the lines of code `body`, at the end of the test module `old`
/// (empty: a new one). `select` is the text of the body to type over; without one the test's
/// name is selected. A test with the same body is not written again.
pub fn write_body(name: &str, body: &[String], select: Option<&str>, needs: &[Named], unittest: bool, old: &str, place: &dyn Fn(&str, &str) -> Edit) -> Option<Written> {
    let tree = parse_full(Lang::Python, old, None)?;
    let bound = imports(&tree, old);
    let indent = if unittest { "        " } else { "    " };
    // The lines after the first of a call have the indentation of a function already.
    let lines: String = body.iter().map(|l| if unittest { indented(&format!("    {l}\n"), "    ") } else { format!("    {l}\n") }).collect();
    if let Some(at) = old.find(&lines) {
        let def = old[..at].rfind("def ")? + 4;
        let len = old[def..].find('(')?;
        return Some(Written { text: old.to_string(), select: def..def + len });
    }
    // A name that means something else in this module is imported in the test alone.
    let taken = |n: &Named| {
        let other = |i: &crate::signature::Import| {
            let same_module = i.from.as_deref() == n.name.as_ref().map(|_| n.module.as_str());
            let what = n.name.as_deref().unwrap_or(&n.module);
            i.names.iter().any(|(b, w)| *b == n.used && !(same_module && w == what))
        };
        bound.iter().any(other) || top_definition(&tree, old, &n.used).is_some()
    };
    let (inside, above): (Vec<&Named>, Vec<&Named>) = needs.iter().partition(|n| taken(n));
    let class = |test: &str| camel(test);
    let free = |test: &str| top_definition(&tree, old, &if unittest { class(test) } else { test.to_string() }).is_none();
    let test = std::iter::once(name.to_string()).chain((2..).map(|i| format!("{name}_{i}"))).find(|t| free(t))?;
    let mut block = String::new();
    for n in inside {
        block.push_str(&format!("{indent}{}\n", import_line(&n.module, n.name.as_deref(), &n.used)));
    }
    block.push_str(&lines);
    let mut text = old.to_string();
    append(&mut text, &match unittest {
        true => format!("class {}(TestCase):\n    def {MARK}{test}{MARK}(self):\n{block}", class(&test)),
        false => format!("def {MARK}{test}{MARK}():\n{block}"),
    });
    if unittest {
        add_import(&mut text, "unittest", Some("TestCase"), place);
    }
    for n in above {
        add_import_as(&mut text, &n.module, n.name.as_deref(), &n.used, place);
    }
    let from = text.find(MARK)?;
    let len = text[from + 1..].find(MARK)?;
    let text = text.replace(MARK, "");
    let place = select.and_then(|s| Some((from + text[from..].rfind(s)?, s.len())));
    let (from, len) = place.unwrap_or((from, len));
    Some(Written { text, select: from..from + len })
}

fn indented(block: &str, indent: &str) -> String {
    block.split_inclusive('\n').map(|l| if l.trim().is_empty() { l.to_string() } else { format!("{indent}{l}") }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(text: &str, line: &str) -> Edit {
        let at = if text.starts_with("import") || text.starts_with("from") { text.find('\n').map_or(text.len(), |i| i + 1) } else { 0 };
        (at..at, format!("{line}\n"))
    }

    /// The test of the code at `|`; `|` marks the selection in the result.
    fn write_with(code: &str, style: Style, old: &str) -> String {
        let byte = code.find('|').unwrap();
        let code = code.replacen('|', "", 1);
        let tree = parse_full(Lang::Python, &code, None).unwrap();
        let s = Subject::at(&tree, &code, byte).unwrap();
        let w = write(&s, "pkg.shapes", style, old, &place).unwrap();
        assert!(!parse_full(Lang::Python, &w.text, None).unwrap().root_node().has_error(), "{}", w.text);
        format!("{}|{}|{}", &w.text[..w.select.start], &w.text[w.select.clone()], &w.text[w.select.end..])
    }

    #[test]
    fn a_test_of_given_lines() {
        let need = |module: &str, name: &str, used: &str| Named { module: module.into(), name: (!name.is_empty()).then(|| name.into()), used: used.into() };
        let body = ["# why".to_string(), "total(\n        items=TODO_1,\n    )".to_string()];
        let needs = [need("shop", "total", "total"), need("datetime", "date", "date_2")];
        let write = |unittest: bool, old: &str| {
            let w = write_body("test_total_type_error", &body, Some("TODO_1"), &needs, unittest, old, &place).unwrap();
            assert!(!parse_full(Lang::Python, &w.text, None).unwrap().root_node().has_error(), "{}", w.text);
            w
        };
        let new = write(false, "");
        assert_eq!(new.text, "from shop import total\nfrom datetime import date as date_2\n\n\ndef test_total_type_error():\n    # why\n    total(\n        items=TODO_1,\n    )\n");
        assert_eq!(&new.text[new.select.clone()], "TODO_1");
        // The same again is only shown.
        let again = write(false, &new.text);
        assert_eq!((&again.text, &again.text[again.select.clone()]), (&new.text, "test_total_type_error"));
        // `total` is another thing in this module, and the test's name is taken.
        let other = write(false, "def total():\n    pass\n\n\ndef test_total_type_error():\n    pass\n").text;
        assert!(other.contains("def test_total_type_error_2():\n    from shop import total\n    # why\n"), "{other}");
        let class = write(true, "");
        assert!(class.text.contains("class TestTotalTypeError(TestCase):\n    def test_total_type_error(self):\n        # why\n        total(\n            items=TODO_1,\n        )\n"), "{}", class.text);
        assert_eq!(write(true, &class.text).text, class.text);
    }

    fn pytest(code: &str, old: &str) -> String {
        write_with(code, Style::default(), old)
    }

    const UNITTEST: Style = Style { unittest: true, async_mark: None };

    #[test]
    fn functions() {
        assert_eq!(
            pytest("def ar|ea(w: int, h: float, *, name: str = 'x', tag, **kw):\n    return w\n", ""),
            "from pkg.shapes import area\n\n\ndef test_area():\n    result = area(w=0, h=0.0, tag=...)\n    assert result == |...|\n"
        );
        assert_eq!(pytest("def _s|ave(a, b, /, c) -> None: ...\n", ""), "from pkg.shapes import _save\n\n\ndef test_save():\n    _save(..., ..., c=...)\n    assert |False|\n");
        assert_eq!(pytest("def out(x):\n    def inn|er(): pass\n", "").lines().last(), Some("    assert result == |...|"));
        assert!(pytest("def out(x):\n    def inn|er(): pass\n", "").contains("out(x=...)"));
        assert_eq!(
            write_with("def ar|ea(w): ...\n", UNITTEST, ""),
            "from unittest import TestCase\nfrom pkg.shapes import area\n\n\nclass TestArea(TestCase):\n    def test_area(self):\n        result = area(w=...)\n        self.assertEqual(result, |...|)\n"
        );
    }

    #[test]
    fn async_functions() {
        let code = "async def lo|ad(url: str) -> dict: ...\n";
        assert_eq!(pytest(code, ""), "from pkg.shapes import load\nimport asyncio\n\n\ndef test_load():\n    result = asyncio.run(load(url=\"\"))\n    assert result == |...|\n".replace("from pkg.shapes import load\nimport asyncio\n", "import asyncio\nfrom pkg.shapes import load\n"));
        let marked = write_with(code, Style { unittest: false, async_mark: Some("asyncio") }, "");
        assert!(marked.contains("import pytest\n") && marked.contains("@pytest.mark.asyncio\nasync def test_load():\n    result = await load(url=\"\")\n"), "{marked}");
        assert!(write_with(code, UNITTEST, "").contains("class TestLoad(IsolatedAsyncioTestCase):\n    async def test_load(self):\n        result = await load("));
        // A class that is there and cannot await.
        let old = "from unittest import TestCase\n\n\nclass TestLoad(TestCase):\n    pass\n";
        assert!(write_with(code, UNITTEST, old).contains("class TestLoad(TestCase):\n    def test_load(self):\n        result = asyncio.run(load(url=\"\"))"));
    }

    const SHAPE: &str = "class Shape:\n    def __init__(self, w: int, h=1):\n        self.w = w\n\n    def area(self, unit: Optional[str]): ...\n\n    @staticmethod\n    def unit(n): ...\n\n    @classmethod\n    def make(cls, n): ...\n\n    @property\n    def name(self) -> str: ...\n\n    def _hidden(self): ...\n";

    fn shape_at(needle: &str) -> String {
        SHAPE.replacen(needle, &format!("|{needle}"), 1)
    }

    #[test]
    fn methods_and_classes() {
        assert_eq!(
            pytest(&shape_at("area"), ""),
            "import pytest\nfrom pkg.shapes import Shape\n\n\n@pytest.fixture\ndef shape():\n    return Shape(w=0)\n\n\nclass TestShape:\n    def test_area(self, shape):\n        result = shape.area(unit=None)\n        assert result == |...|\n"
        );
        assert!(pytest(&shape_at("@staticmethod"), "").ends_with("class TestShape:\n    def test_unit(self):\n        result = Shape.unit(n=...)\n        assert result == |...|\n"));
        assert!(pytest(&shape_at("make"), "").contains("Shape.make(n=...)"));
        assert!(pytest(&shape_at("name(self)"), "").contains("result = shape.name\n"));
        let whole = pytest(&shape_at("Shape"), "");
        for t in ["test_area(self, shape)", "test_unit(self)", "test_make(self)", "test_name(self, shape)"] {
            assert!(whole.contains(t), "{whole}");
        }
        assert!(!whole.contains("hidden") && whole.find('|') < whole.find("test_unit"));
        assert_eq!(
            write_with(&shape_at("area"), UNITTEST, "").split("class ").nth(1),
            Some("TestShape(TestCase):\n    def setUp(self):\n        self.shape = Shape(w=0)\n\n    def test_area(self):\n        result = self.shape.area(unit=None)\n        self.assertEqual(result, |...|)\n")
        );
    }

    #[test]
    fn data_classes() {
        assert!(pytest("@dataclass\nclass |Point:\n    x: int\n    y: int = 0\n", "").contains("return Point(x=0)"));
        assert!(pytest("class |User(BaseModel):\n    name: str\n    tags: list[str]\n", "").contains("return User(name=\"\", tags=[])\n\n\nclass TestUser:\n    def test_user(self, user):\n        assert user == |...|"));
        assert!(pytest("class |HTTPClient:\n    x = 1\n", "").contains("def http_client():\n    return HTTPClient()"));
    }

    #[test]
    fn adds_to_a_module() {
        let one = pytest(&shape_at("area"), "").replace('|', "");
        let two = pytest(&shape_at("make"), &one);
        assert!(two.starts_with(one.trim_end()) && two.ends_with("\n\n    def test_make(self):\n        result = Shape.make(n=...)\n        assert result == |...|\n"), "{two}");
        assert_eq!(two.matches("import").count(), 2);
        // A second function: its name joins the import.
        let old = "from pkg.shapes import area\n\n\ndef test_area():\n    assert area(1) == 1";
        assert_eq!(pytest("def |scale(): ...\n", old), format!("{}\n\n\ndef test_scale():\n    result = scale()\n    assert result == |...|\n", old.replace("import area", "import area, scale")));
        // Nothing is written twice.
        assert_eq!(pytest("def |area(w): ...\n", old), old.replace("def test_area", "def |test_area|"));
        assert!(pytest(&shape_at("area"), &one).contains("def |test_area|(self"));
        // The class exists without the fixture.
        let bare = pytest(&shape_at("area"), "class TestShape:\n    pass\n");
        assert!(bare.contains("return Shape(w=0)\n\n\nclass TestShape:\n    def test_area(self, shape):"), "{bare}");
        let set_up = write_with(&shape_at("area"), UNITTEST, "class TestShape(TestCase):\n    x = 1\n");
        assert!(set_up.contains("    x = 1\n\n    def test_area(self):\n        shape = Shape(w=0)\n        result = shape.area("), "{set_up}");
    }

    #[test]
    fn nothing_to_test() {
        let code = "x = 1\n\n";
        let tree = parse_full(Lang::Python, code, None).unwrap();
        assert_eq!(Subject::at(&tree, code, 2), None);
        assert_eq!(Subject::at(&tree, code, code.len()), None);
    }
}
