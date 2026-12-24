//! Code › Generate (Alt+Insert), Override Methods (Ctrl+O) and Implement Methods (Ctrl+I) for
//! Python classes: what a class has (fields, methods, bases) and the text of the new members.
//! Generated text has no indent; the caller indents it to the class body.

use tree_sitter::{Node, Tree};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub annotation: Option<String>,
    pub default: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Method {
    pub name: String,
    /// The text between the parentheses of the `def`.
    pub params: String,
    pub returns: Option<String>,
    pub decorators: Vec<String>,
    pub is_async: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassInfo {
    pub name: String,
    /// Base class names (last dotted part) and the byte of each, for ty's go to definition.
    pub bases: Vec<(String, usize)>,
    /// The body's indent.
    pub indent: String,
    /// New members go after this row; a lone `pass` body (`pass_row`) is replaced instead.
    pub insert_after: usize,
    pub pass_row: Option<usize>,
    /// Class-level annotated or assigned names, in order.
    pub class_fields: Vec<Field>,
    /// `self.x` assigned in `__init__`, in order.
    pub self_fields: Vec<String>,
    pub methods: Vec<Method>,
}

fn text_of(n: Node, text: &str) -> String {
    text.get(n.byte_range()).unwrap_or("").to_string()
}

fn kids<'t>(n: Node<'t>) -> Vec<Node<'t>> {
    (0..n.named_child_count()).filter_map(|i| n.named_child(i as _)).collect()
}

/// A `def` (possibly decorated) as a [`Method`].
fn method(n: Node, text: &str) -> Option<Method> {
    let (def, decorators) = if n.kind() == "decorated_definition" {
        let decs = kids(n).into_iter().filter(|c| c.kind() == "decorator").map(|d| text_of(d, text)).collect();
        (n.child_by_field_name("definition")?, decs)
    } else {
        (n, Vec::new())
    };
    if def.kind() != "function_definition" {
        return None;
    }
    let params = def.child_by_field_name("parameters").map(|p| text_of(p, text)).unwrap_or_default();
    let params = params.strip_prefix('(').and_then(|p| p.strip_suffix(')')).unwrap_or(&params).to_string();
    Some(Method {
        name: text_of(def.child_by_field_name("name")?, text),
        params,
        returns: def.child_by_field_name("return_type").map(|r| text_of(r, text)),
        decorators,
        is_async: text.get(def.start_byte()..).is_some_and(|t| t.starts_with("async")),
    })
}

fn info(class: Node, text: &str, caret_row: Option<usize>) -> Option<ClassInfo> {
    let body = class.child_by_field_name("body")?;
    let members = kids(body);
    let lines: Vec<&str> = text.split('\n').collect();
    let first = members.first()?;
    let indent = lines.get(first.start_position().row).map(|l| l[..l.len() - l.trim_start().len()].to_string()).unwrap_or_default();
    let bases = class
        .child_by_field_name("superclasses")
        .map(|s| {
            kids(s)
                .into_iter()
                .filter(|b| matches!(b.kind(), "identifier" | "attribute"))
                .map(|b| {
                    let last = if b.kind() == "attribute" { b.child_by_field_name("attribute").unwrap_or(b) } else { b };
                    (text_of(last, text), last.start_byte())
                })
                .collect()
        })
        .unwrap_or_default();
    let mut c = ClassInfo {
        name: text_of(class.child_by_field_name("name")?, text),
        bases,
        indent,
        insert_after: members.last()?.end_position().row,
        pass_row: (members.len() == 1 && first.kind() == "pass_statement").then(|| first.start_position().row),
        class_fields: Vec::new(),
        self_fields: Vec::new(),
        methods: Vec::new(),
    };
    for m in &members {
        // After the method under the caret (fields stay together: else at the end).
        let is_def = matches!(m.kind(), "function_definition" | "decorated_definition");
        if let Some(row) = caret_row.filter(|&r| is_def && r >= m.start_position().row && r <= m.end_position().row) {
            c.insert_after = m.end_position().row.max(row);
        }
        if let Some(def) = method(*m, text) {
            if def.name == "__init__" {
                let def_node = if m.kind() == "decorated_definition" { m.child_by_field_name("definition") } else { Some(*m) };
                if let Some(b) = def_node.and_then(|d| d.child_by_field_name("body")) {
                    self_assignments(b, text, &mut c.self_fields);
                }
            }
            c.methods.push(def);
            continue;
        }
        let Some(a) = (m.kind() == "expression_statement").then(|| m.named_child(0)).flatten().filter(|a| a.kind() == "assignment") else { continue };
        let Some(left) = a.child_by_field_name("left").filter(|l| l.kind() == "identifier") else { continue };
        let name = text_of(left, text);
        if name.starts_with("__") || c.class_fields.iter().any(|f| f.name == name) {
            continue;
        }
        c.class_fields.push(Field {
            name,
            annotation: a.child_by_field_name("type").map(|t| text_of(t, text)),
            default: a.child_by_field_name("right").map(|r| text_of(r, text)),
        });
    }
    Some(c)
}

/// `self.x = ...` targets anywhere in `n` (not in nested functions or classes).
fn self_assignments(n: Node, text: &str, out: &mut Vec<String>) {
    for c in kids(n) {
        if matches!(c.kind(), "function_definition" | "class_definition" | "lambda") {
            continue;
        }
        if c.kind() == "assignment" || c.kind() == "augmented_assignment" {
            if let Some(l) = c.child_by_field_name("left").filter(|l| l.kind() == "attribute") {
                let obj = l.child_by_field_name("object").map(|o| text_of(o, text));
                if let (Some("self"), Some(attr)) = (obj.as_deref(), l.child_by_field_name("attribute")) {
                    let name = text_of(attr, text);
                    if !out.contains(&name) {
                        out.push(name);
                    }
                }
            }
        }
        self_assignments(c, text, out);
    }
}

/// The class around `byte`, with new members going after the member under the caret. A
/// caret at the end of the class's last line (just past its node) counts as inside.
pub fn class_at(tree: &Tree, text: &str, byte: usize) -> Option<ClassInfo> {
    let found = class_from(tree, text, byte);
    // One character back, not one byte: the line may end in `ñ`.
    found.or_else(|| class_from(tree, text, text.get(..byte.min(text.len()))?.char_indices().next_back()?.0))
}

fn class_from(tree: &Tree, text: &str, byte: usize) -> Option<ClassInfo> {
    let mut n = tree.root_node().descendant_for_byte_range(byte, byte);
    while let Some(c) = n {
        if c.kind() == "class_definition" {
            let line = text.as_bytes()[..byte.min(text.len())].iter().filter(|&&b| b == b'\n').count();
            return info(c, text, Some(line));
        }
        n = c.parent();
    }
    None
}

/// The class defined at `row` (its `class` line or a decorator line), or named `name`.
pub fn class_named(tree: &Tree, text: &str, name: &str, row: Option<usize>) -> Option<ClassInfo> {
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        if n.kind() == "class_definition" {
            let hit = match row {
                Some(r) => (n.start_position().row..=n.child_by_field_name("name").map(|x| x.start_position().row).unwrap_or(0)).contains(&r),
                None => n.child_by_field_name("name").is_some_and(|x| text_of(x, text) == name),
            };
            if hit {
                return info(n, text, None);
            }
        }
        if !matches!(n.kind(), "function_definition") {
            stack.extend(kids(n).into_iter().rev());
        }
    }
    None
}

/// Fields shown by `__repr__` / compared by `__eq__`: class fields, then `self.x` of `__init__`.
pub fn data_fields(c: &ClassInfo) -> Vec<String> {
    let mut v: Vec<String> = c.class_fields.iter().map(|f| f.name.clone()).collect();
    for f in &c.self_fields {
        if !v.contains(f) {
            v.push(f.clone());
        }
    }
    v
}

/// `__init__` taking the class fields (those without a default first).
pub fn gen_init(c: &ClassInfo) -> String {
    let mut fields: Vec<&Field> = c.class_fields.iter().collect();
    fields.sort_by_key(|f| f.default.is_some());
    let mut params = vec!["self".to_string()];
    for f in &fields {
        params.push(match (&f.annotation, &f.default) {
            (Some(a), Some(d)) => format!("{}: {a} = {d}", f.name),
            (Some(a), None) => format!("{}: {a}", f.name),
            (None, Some(d)) => format!("{}={d}", f.name),
            (None, None) => f.name.clone(),
        });
    }
    let body: Vec<String> = fields.iter().map(|f| format!("    self.{0} = {0}", f.name)).collect();
    let body = if body.is_empty() { "    pass".to_string() } else { body.join("\n") };
    format!("def __init__({}):\n{body}", params.join(", "))
}

pub fn gen_repr(c: &ClassInfo) -> String {
    let parts: Vec<String> = data_fields(c).iter().map(|f| format!("{f}={{self.{f}!r}}")).collect();
    format!("def __repr__(self):\n    return f\"{}({})\"", c.name, parts.join(", "))
}

pub fn gen_eq(c: &ClassInfo) -> String {
    let f = data_fields(c);
    let cmp = match f.len() {
        0 => "True".to_string(),
        1 => format!("self.{0} == other.{0}", f[0]),
        _ => {
            let side = |o: &str| f.iter().map(|x| format!("{o}.{x}")).collect::<Vec<_>>().join(", ");
            format!("({}) == ({})", side("self"), side("other"))
        }
    };
    format!("def __eq__(self, other):\n    if not isinstance(other, {}):\n        return NotImplemented\n    return {cmp}", c.name)
}

/// A getter and setter for the private attribute `field` (`_x` -> `x`).
pub fn gen_property(field: &str) -> String {
    let p = field.trim_start_matches('_');
    format!("@property\ndef {p}(self):\n    return self.{field}\n\n@{p}.setter\ndef {p}(self, value):\n    self.{field} = value")
}

/// Private `self._x` attributes that have no property yet.
pub fn property_candidates(c: &ClassInfo) -> Vec<String> {
    c.self_fields
        .iter()
        .filter(|f| f.starts_with('_') && !f.starts_with("__") && !c.methods.iter().any(|m| m.name == f.trim_start_matches('_')))
        .cloned()
        .collect()
}

/// Split parameters at top-level commas.
fn split_params(params: &str) -> Vec<String> {
    let (mut out, mut cur, mut depth, mut quote) = (Vec::new(), String::new(), 0i32, None::<char>);
    for ch in params.chars() {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(ch),
            (None, '(' | '[' | '{') => depth += 1,
            (None, ')' | ']' | '}') => depth -= 1,
            (None, ',') if depth == 0 => {
                out.push(std::mem::take(&mut cur).trim().to_string());
                continue;
            }
            _ => {}
        }
        cur.push(ch);
    }
    out.push(cur.trim().to_string());
    out.retain(|p| !p.is_empty());
    out
}

/// An override of `m` from class `base` calling the base version.
pub fn gen_override(m: &Method, base: &str) -> String {
    let is_static = m.decorators.iter().any(|d| d.contains("staticmethod"));
    let mut args = Vec::new();
    let mut kw_only = false;
    for (i, p) in split_params(&m.params).into_iter().enumerate() {
        let name = p.split([':', '=']).next().unwrap_or("").trim().to_string();
        // `__new__` passes `cls` on: `super().__new__(cls, ...)`.
        if i == 0 && !is_static && (name == "self" || name == "cls") && m.name != "__new__" || name == "/" {
            continue;
        }
        if name == "*" {
            kw_only = true;
            continue;
        }
        if name.starts_with('*') {
            kw_only = true;
            args.push(name);
        } else if kw_only {
            args.push(format!("{name}={name}"));
        } else {
            args.push(name);
        }
    }
    let target = if is_static { base.to_string() } else { "super()".to_string() };
    let call = format!("{}{target}.{}({})", if m.is_async { "await " } else { "" }, m.name, args.join(", "));
    let abstract_ = m.decorators.iter().any(|d| d.contains("abstractmethod"));
    let body = if abstract_ {
        "pass".to_string()
    } else if m.name == "__init__" || m.returns.as_deref() == Some("None") {
        call
    } else {
        format!("return {call}")
    };
    let decorators: String = m.decorators.iter().filter(|d| !d.contains("abstractmethod")).map(|d| format!("{d}\n")).collect();
    let returns = m.returns.as_ref().map(|r| format!(" -> {r}")).unwrap_or_default();
    format!("{decorators}{}def {}({}){returns}:\n    {body}", if m.is_async { "async " } else { "" }, m.name, m.params)
}

/// Methods Python calls by name that `object` does not have: name, parameters, what it
/// returns, the first lines of the body.
const SPECIAL: &[(&str, &str, &str, &str)] = &[
    ("__len__", "self", "int", "raise NotImplementedError"),
    ("__iter__", "self", "", "raise NotImplementedError"),
    ("__next__", "self", "", "raise StopIteration"),
    ("__contains__", "self, item", "bool", "raise NotImplementedError"),
    ("__getitem__", "self, key", "", "raise KeyError(key)"),
    ("__setitem__", "self, key, value", "None", "raise NotImplementedError"),
    ("__delitem__", "self, key", "None", "raise NotImplementedError"),
    ("__getattr__", "self, name", "", "raise AttributeError(name)"),
    ("__call__", "self, *args, **kwargs", "", "raise NotImplementedError"),
    ("__bool__", "self", "bool", "raise NotImplementedError"),
    ("__int__", "self", "int", "raise NotImplementedError"),
    ("__float__", "self", "float", "raise NotImplementedError"),
    ("__bytes__", "self", "bytes", "raise NotImplementedError"),
    ("__enter__", "self", "", "return self"),
    ("__exit__", "self, exc_type, exc, traceback", "None", "pass"),
    ("__aenter__", "self", "", "return self"),
    ("__aexit__", "self, exc_type, exc, traceback", "None", "pass"),
    ("__lt__", "self, other", "bool", "return NotImplemented"),
    ("__le__", "self, other", "bool", "return NotImplemented"),
    ("__gt__", "self, other", "bool", "return NotImplemented"),
    ("__ge__", "self, other", "bool", "return NotImplemented"),
    ("__add__", "self, other", "", "return NotImplemented"),
    ("__sub__", "self, other", "", "return NotImplemented"),
    ("__mul__", "self, other", "", "return NotImplemented"),
    ("__post_init__", "self", "None", "pass"),
];

/// What completes `def ` in a class: the rest of the method, and what goes before the `def`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefItem {
    pub name: String,
    /// The class the method is from; empty for one Python calls by name.
    pub base: String,
    /// `name(self, x) -> int:` and the body, indented for the class.
    pub insert: String,
    /// Decorators, without their indent.
    pub above: Vec<String>,
    /// The method is `async`, and the word is not there yet.
    pub make_async: bool,
}

/// The class whose body has `def na` being typed on line `row`, without that line.
pub fn class_for_def(text: &str, row: usize) -> Option<ClassInfo> {
    let start: usize = text.split('\n').take(row).map(|l| l.len() + 1).sum();
    let line = text.get(start..)?.split('\n').next()?;
    let indent = &line[..line.len() - line.trim_start().len()];
    // `def na` breaks the tree; `pass` does not.
    let above = format!("{}{indent}pass", &text[..start]);
    let below = &text[start + line.trim_end_matches('\r').len()..];
    // What follows may be broken too: then the class is what stands above.
    [format!("{above}{below}"), format!("{above}\n")].iter().find_map(|whole| {
        let tree = crate::parse_full(crate::Lang::Python, whole, None)?;
        class_at(&tree, whole, start + indent.len()).filter(|c| c.indent == indent && !indent.is_empty())
    })
}

/// Whether every name of a type can be used in `text`.
fn names_known(of_type: &str, text: &str) -> bool {
    const BUILTIN: &[&str] =
        &["None", "bool", "bytes", "bytearray", "complex", "dict", "float", "frozenset", "int", "list", "object", "set", "str", "tuple", "type", "Exception", "BaseException"];
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut rest = of_type;
    while let Some(at) = rest.find(word) {
        let end = rest[at..].find(|c| !word(c)).map_or(rest.len(), |e| at + e);
        let name = &rest[at..end];
        let known = rest[..at].ends_with('.') || name.starts_with(|c: char| c.is_ascii_digit()) || BUILTIN.contains(&name);
        if !known && !text.split(|c| !word(c)).any(|w| w == name) {
            return false;
        }
        rest = &rest[end..];
    }
    true
}

/// `m` without the types whose names `text` does not have.
fn with_known_types(m: &Method, text: &str) -> Method {
    let param = |p: String| {
        let Some((name, rest)) = p.split_once(':').filter(|(n, _)| !n.contains(['=', '('])) else { return p };
        // A default after a type that may itself hold `=` only in quotes or brackets.
        let mut depth = 0i32;
        let eq = rest.char_indices().find(|(_, c)| {
            depth += i32::from(matches!(c, '(' | '[' | '{')) - i32::from(matches!(c, ')' | ']' | '}'));
            *c == '=' && depth == 0
        });
        let (of_type, default) = eq.map_or((rest, None), |(i, _)| (&rest[..i], Some(rest[i + 1..].trim())));
        if names_known(of_type, text) {
            return p;
        }
        default.map_or(name.trim().to_string(), |d| format!("{}={d}", name.trim()))
    };
    let params: Vec<String> = split_params(&m.params).into_iter().map(param).collect();
    Method { params: params.join(", "), returns: m.returns.clone().filter(|r| names_known(r, text)), ..m.clone() }
}

/// What can follow `def ` in `c`: the methods of its bases (`found`, with the class each is
/// from), then those Python calls by name. `is_async`: after `async def `.
pub fn def_items(c: &ClassInfo, found: &[(Method, String)], text: &str, is_async: bool) -> Vec<DefItem> {
    let unit = if c.indent.starts_with('\t') { "\t" } else { "    " };
    let mut out: Vec<DefItem> = Vec::new();
    let mut add = |name: &str, base: &str, asyncs: bool, code: String| {
        if c.methods.iter().any(|m| m.name == name) || out.iter().any(|i| i.name == name) || is_async && !asyncs {
            return;
        }
        let mut lines = code.lines();
        let above: Vec<String> = lines.by_ref().take_while(|l| !l.starts_with("def ") && !l.starts_with("async def ")).map(str::to_string).collect();
        let Some(def) = code.lines().nth(above.len()).and_then(|l| l.strip_prefix("async ").unwrap_or(l).strip_prefix("def ")) else { return };
        let body = lines.map(|l| {
            let deeper = (l.len() - l.trim_start().len()) / 4;
            format!("\n{}{}{}", c.indent, unit.repeat(deeper), l.trim_start())
        });
        let insert = std::iter::once(def.to_string()).chain(body).collect();
        out.push(DefItem { name: name.into(), base: base.into(), insert, above, make_async: asyncs && !is_async });
    };
    for (m, base) in found {
        if !m.name.starts_with("__") || m.name.ends_with("__") {
            add(&m.name, base, m.is_async, gen_override(&with_known_types(m, text), base));
        }
    }
    for m in object_methods() {
        let code = match m.name.as_str() {
            // `object` takes nothing and does nothing.
            "__init__" => "def __init__(self):\n    pass".to_string(),
            "__repr__" if !data_fields(c).is_empty() => gen_repr(c),
            "__eq__" if !data_fields(c).is_empty() => gen_eq(c),
            _ => gen_override(&m, "object"),
        };
        add(&m.name, "object", false, code);
    }
    for (name, params, returns, body) in SPECIAL {
        let asyncs = matches!(*name, "__aenter__" | "__aexit__");
        let returns = if returns.is_empty() { String::new() } else { format!(" -> {returns}") };
        add(name, "", asyncs, format!("def {name}({params}){returns}:\n    {body}"));
    }
    out
}

/// `object`'s methods, offered by Override Methods for every class (after the bases' own).
pub fn object_methods() -> Vec<Method> {
    [
        ("__init__", "self", None),
        ("__new__", "cls, *args, **kwargs", None),
        ("__repr__", "self", Some("str")),
        ("__str__", "self", Some("str")),
        ("__eq__", "self, other", Some("bool")),
        ("__ne__", "self, other", Some("bool")),
        ("__hash__", "self", Some("int")),
        ("__format__", "self, format_spec", Some("str")),
        ("__getattribute__", "self, name", None),
        ("__setattr__", "self, name, value", Some("None")),
        ("__delattr__", "self, name", Some("None")),
        ("__dir__", "self", None),
        ("__sizeof__", "self", Some("int")),
        ("__reduce__", "self", None),
    ]
    .into_iter()
    .map(|(name, params, returns)| Method {
        name: name.into(),
        params: params.into(),
        returns: returns.map(Into::into),
        decorators: Vec::new(),
        is_async: false,
    })
    .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn caret_after_a_non_ascii_last_line() {
        for src in ["class C:\n    x = \u{f1}", "class C:\n    x = 1  # \u{43f}\u{440}\u{438}\u{432}\u{435}\u{442}"] {
            let t = crate::parse_full(crate::Lang::Python, src, None).unwrap();
            assert_eq!(class_at(&t, src, src.len()).map(|c| c.name), Some("C".to_string()), "{src:?}");
        }
    }

    use super::*;

    const SRC: &str = "class Point(Base, mod.Mixin):\n    x: int\n    y: int = 0\n    label = \"p\"\n\n    def __init__(self, x, y):\n        self.x = x\n        self._hidden = 1\n\n    def area(self) -> float:\n        return 0\n";

    fn class() -> ClassInfo {
        let t = crate::parse_full(crate::Lang::Python, SRC, None).unwrap();
        class_at(&t, SRC, SRC.find("return 0").unwrap()).unwrap()
    }

    #[test]
    fn reads_a_class() {
        let c = class();
        assert_eq!(c.name, "Point");
        assert_eq!(c.bases.iter().map(|b| b.0.as_str()).collect::<Vec<_>>(), ["Base", "Mixin"]);
        assert_eq!((c.indent.as_str(), c.insert_after, c.pass_row), ("    ", 10, None));
        assert_eq!(c.class_fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["x", "y", "label"]);
        assert_eq!(c.self_fields, ["x", "_hidden"]);
        assert_eq!(c.methods.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["__init__", "area"]);
        assert_eq!(property_candidates(&c), ["_hidden"]);
    }

    #[test]
    fn generated_members() {
        let c = class();
        assert_eq!(gen_init(&c), "def __init__(self, x: int, y: int = 0, label=\"p\"):\n    self.x = x\n    self.y = y\n    self.label = label");
        assert_eq!(gen_repr(&c), "def __repr__(self):\n    return f\"Point(x={self.x!r}, y={self.y!r}, label={self.label!r}, _hidden={self._hidden!r})\"");
        assert!(gen_eq(&c).ends_with("return (self.x, self.y, self.label, self._hidden) == (other.x, other.y, other.label, other._hidden)"));
        let m = Method {
            name: "run".into(),
            params: "self, a: int, *args, key=None, **kw".into(),
            returns: Some("str".into()),
            decorators: vec![],
            is_async: false,
        };
        assert_eq!(gen_override(&m, "Base"), "def run(self, a: int, *args, key=None, **kw) -> str:\n    return super().run(a, *args, key=key, **kw)");
        let m = Method { name: "step".into(), params: "self, x".into(), returns: None, decorators: vec!["@abstractmethod".into()], is_async: true };
        assert_eq!(gen_override(&m, "Base"), "async def step(self, x):\n    pass");
        let new = object_methods().into_iter().find(|m| m.name == "__new__").unwrap();
        assert_eq!(gen_override(&new, "object"), "def __new__(cls, *args, **kwargs):\n    return super().__new__(cls, *args, **kwargs)");
    }

    #[test]
    fn completing_a_def() {
        let src = "import typing\n\nclass A(Base):\n    name: str\n\n    def one(self): ...\n\n    def \n\n    def two(self\n";
        let c = class_for_def(src, 7).unwrap();
        assert_eq!((c.name.as_str(), c.bases[0].0.as_str(), c.methods.iter().any(|m| m.name == "one")), ("A", "Base", true));
        let m = |name: &str, params: &str, returns: Option<&str>, decorators: &[&str], is_async| {
            (Method { name: name.into(), params: params.into(), returns: returns.map(Into::into), decorators: decorators.iter().map(|d| d.to_string()).collect(), is_async }, "Base".to_string())
        };
        let found = [
            m("save", "self, a: int, b: Foreign[int] = 2, *, c: typing.Any = None", Some("Foreign"), &[], false),
            m("one", "self", None, &[], false),
            m("size", "self", Some("int"), &["@property"], false),
            m("load", "self", None, &[], true),
            m("__hidden", "self", None, &[], false),
            m("__init__", "self, x", None, &[], false),
        ];
        let items = def_items(&c, &found, src, false);
        let of = |name: &str| items.iter().find(|i| i.name == name).unwrap_or_else(|| panic!("{name}"));
        assert_eq!(of("save").insert, "save(self, a: int, b=2, *, c: typing.Any = None):\n        return super().save(a, b, c=c)");
        assert_eq!(of("__init__").insert, "__init__(self, x):\n        super().__init__(x)");
        assert_eq!((of("size").above.as_slice(), of("load").make_async, of("load").insert.as_str()), (["@property".to_string()].as_slice(), true, "load(self):\n        return await super().load()"));
        assert_eq!(of("__repr__").insert, "__repr__(self):\n        return f\"A(name={self.name!r})\"");
        assert!(of("__eq__").insert.contains("\n            return NotImplemented\n"), "{}", of("__eq__").insert);
        assert_eq!(of("__len__").insert, "__len__(self) -> int:\n        raise NotImplementedError");
        assert!(!items.iter().any(|i| i.name == "one" || i.name == "__hidden"));
        assert_eq!(def_items(&c, &found, src, true).iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["load", "__aenter__", "__aexit__"]);

        // Nowhere else: a function's body, the module, a row that is not there.
        assert!(class_for_def("class A:\n    def f(self):\n        def \n", 2).is_none());
        assert!(class_for_def("def \n", 0).is_none() && class_for_def("", 3).is_none());
        // The only line of a class, with tabs, at the end of the file.
        let c = class_for_def("class Б:\n\tdef ", 1).unwrap();
        assert!(def_items(&c, &[], "", false).iter().any(|i| i.insert == "__init__(self):\n\t\tpass"));
    }
}
