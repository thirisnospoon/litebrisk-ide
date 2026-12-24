//! What a type checker is shown of a test so that it knows the fixtures' types: it takes a
//! parameter `client` of a test for anything, but knows what the function `client` returns.
//! So the text it gets says, at the top of the test's body, `client = client()`, or
//! `next(client())` for a fixture that yields, or the same with `await`. The fixtures lose
//! their decorator there, for a decorated one is no function to call, and those of the
//! `conftest.py` files above come along at the end. One that gives a name another meaning than
//! the files before it stands in a function of its own; the others do not, for ty does not
//! tell what a function returns when the class of it is another function's.
//!
//! Lines are only added, so a place in the test's text and one here differ by a number of
//! lines. The file itself is never written.

use crate::fixtures::{fixture_decorator, fixture_of, src, takes_fixtures};
use std::collections::HashMap;
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// Names in the text for the type checker begin with this; they are not for people.
pub const PREFIX: &str = "_litebrisk_";

/// Fixtures of pytest and of common plugins: name, the module their type is in, the type.
const KNOWN: &[(&str, &str, &str)] = &[
    ("cache", "pytest", "Cache"),
    ("capfd", "pytest", "CaptureFixture[str]"),
    ("capfdbinary", "pytest", "CaptureFixture[bytes]"),
    ("caplog", "pytest", "LogCaptureFixture"),
    ("capsys", "pytest", "CaptureFixture[str]"),
    ("capsysbinary", "pytest", "CaptureFixture[bytes]"),
    ("monkeypatch", "pytest", "MonkeyPatch"),
    ("pytestconfig", "pytest", "Config"),
    ("recwarn", "pytest", "WarningsRecorder"),
    ("request", "pytest", "FixtureRequest"),
    ("tmp_path", "pathlib", "Path"),
    ("tmp_path_factory", "pytest", "TempPathFactory"),
    ("mocker", "pytest_mock", "MockerFixture"),
    ("client", "django.test", "Client"),
    ("admin_client", "django.test", "Client"),
    ("async_client", "django.test", "AsyncClient"),
    ("rf", "django.test", "RequestFactory"),
];

/// A `conftest.py` whose fixtures a test can ask for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub text: String,
    /// The package it is in (`tests.api`), for its relative imports; empty at the top.
    pub package: String,
}

/// A place in one of the files: 0 is the test's own, then the sources in their order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub file: usize,
    pub line: usize,
    pub col: usize,
}

/// A name given a fixture's value at the top of a function.
#[derive(Clone, Debug)]
struct Value {
    line: usize,
    cols: Range<usize>,
    /// The parameter it stands for, in the test's own text.
    parameter: Option<Place>,
    /// The fixture's name in its `def`; none for pytest's own.
    fixture: Option<Place>,
}

#[derive(Clone, Debug)]
pub struct Typed {
    pub text: String,
    /// The file and line each line comes from; none for an added one.
    lines: Vec<Option<(usize, usize)>>,
    /// The files that stand in a function, a level deeper.
    deeper: Vec<bool>,
    values: Vec<Value>,
}

impl Typed {
    /// Where a place of the test's file is in this text; a parameter is where it has its value.
    pub fn place(&self, line: usize, col: usize) -> Option<(usize, usize)> {
        let of = |v: &&Value| v.parameter.is_some_and(|p| p.line == line && (p.col..=p.col + v.cols.len()).contains(&col));
        if let Some(v) = self.values.iter().find(of) {
            return Some((v.line, v.cols.start + col - v.parameter?.col));
        }
        Some((self.lines.iter().position(|l| *l == Some((0, line)))?, col))
    }

    /// Where a place in this text comes from; none in what was only added.
    pub fn origin(&self, line: usize, col: usize) -> Option<Place> {
        match self.lines.get(line)? {
            Some((file, row)) => Some(Place { file: *file, line: *row, col: col.saturating_sub(if self.deeper[*file] { 4 } else { 0 }) }),
            None => self.values.iter().find(|v| v.line == line && v.cols.contains(&col))?.fixture,
        }
    }
}

struct Def<'t> {
    name: String,
    /// The function's own name.
    function: String,
    at: Place,
    node: Node<'t>,
    /// The class it is in.
    class: Option<usize>,
}

struct File<'t> {
    text: &'t str,
    tree: Tree,
}

/// The functions of a file that take or are fixtures, wherever they are but in functions.
fn functions<'t>(tree: &'t Tree) -> Vec<(Node<'t>, Option<usize>)> {
    let mut out = Vec::new();
    let mut stack = vec![(tree.root_node(), None)];
    while let Some((n, class)) = stack.pop() {
        let mut c = n.walk();
        for k in n.named_children(&mut c) {
            match k.kind() {
                "function_definition" => out.push((k, class)),
                "class_definition" => stack.push((k, Some(k.id()))),
                "decorated_definition" | "block" | "if_statement" | "try_statement" | "else_clause" | "ERROR" => stack.push((k, class)),
                _ => {}
            }
        }
    }
    out.sort_by_key(|(n, _)| n.start_byte());
    out
}

fn chars_before(text: &str, byte: usize) -> usize {
    text[text[..byte].rfind('\n').map_or(0, |i| i + 1)..byte].chars().count()
}

/// Whether `def` itself yields, not a function in it.
fn yields(def: Node) -> bool {
    let mut stack: Vec<Node> = def.child_by_field_name("body").into_iter().collect();
    while let Some(n) = stack.pop() {
        if n.kind() == "yield" {
            return true;
        }
        let mut c = n.walk();
        stack.extend(n.named_children(&mut c).filter(|k| !matches!(k.kind(), "function_definition" | "class_definition" | "lambda")));
    }
    false
}

/// The parameters of `def` that nothing says the type of: name, byte.
fn untyped(def: Node, text: &str) -> Vec<(String, usize)> {
    let Some(ps) = def.child_by_field_name("parameters") else { return Vec::new() };
    let decorators: String = def.parent().filter(|p| p.kind() == "decorated_definition").map(|p| text[p.start_byte()..def.start_byte()].to_string()).unwrap_or_default();
    let given = |name: &str| decorators.contains("parametrize") && decorators.split(|c: char| !c.is_alphanumeric() && c != '_').any(|w| w == name);
    let mut c = ps.walk();
    ps.named_children(&mut c).filter(|p| p.kind() == "identifier").map(|p| (src(p, text).to_string(), p.start_byte())).filter(|(n, _)| !given(n)).collect()
}

/// The names a file has at its top, each with the statement that makes it.
fn names<'t>(tree: &Tree, text: &'t str) -> HashMap<&'t str, &'t str> {
    let mut out = HashMap::new();
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        let mut c = n.walk();
        for st in n.named_children(&mut c) {
            let mut cc = st.walk();
            match st.kind() {
                "function_definition" | "class_definition" => out.extend(st.child_by_field_name("name").map(|n| (src(n, text), src(st, text)))),
                "import_statement" | "import_from_statement" => {
                    out.extend(st.children_by_field_name("name", &mut cc).map(|n| (src(n.child_by_field_name("alias").unwrap_or(n), text), src(st, text))));
                }
                "assignment" => out.extend(st.child_by_field_name("left").map(|n| (src(n, text), src(st, text)))),
                "decorated_definition" | "expression_statement" | "if_statement" | "try_statement" | "else_clause" | "except_clause" | "block" => stack.push(st),
                _ => {}
            }
        }
    }
    out
}

/// `..models` in a file of the package `tests.api`: `tests.models`.
fn absolute(relative: &str, package: &str) -> Option<String> {
    let name = relative.trim_start_matches('.');
    let up = (relative.len() - name.len()).checked_sub(1)?;
    let mut parts: Vec<&str> = package.split('.').filter(|p| !p.is_empty()).collect();
    parts.truncate(parts.len().checked_sub(up)?);
    parts.extend((!name.is_empty()).then_some(name));
    (!parts.is_empty()).then(|| parts.join("."))
}

/// The relative imports of a tree: row, columns in bytes, the module in full.
fn relative_imports(tree: &Tree, text: &str, package: &str) -> Vec<(usize, Range<usize>, String)> {
    let mut out = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        if n.kind() == "relative_import" {
            let (from, to) = (n.start_position(), n.end_position());
            if let Some(m) = absolute(src(n, text), package).filter(|_| from.row == to.row) {
                out.push((from.row, from.column..to.column, m));
            }
            continue;
        }
        let mut c = n.walk();
        stack.extend(n.named_children(&mut c).filter(|k| !k.kind().ends_with("expression") && k.kind() != "string"));
    }
    out
}

/// The text of a test's file with the types of its fixtures, for the caret at `caret`
/// (bytes). None when the caret is in no function that asks for a fixture known here.
/// `sources`: the `conftest.py` files, nearest first.
pub fn typed(text: &str, caret: usize, sources: &[Source]) -> Option<Typed> {
    let before = text.get(..caret)?;
    // `client.` breaks the tree; with a name after the dot it is whole.
    let whole = (before.ends_with('.') && !text[caret..].starts_with(|c: char| c.is_alphanumeric() || c == '_')).then(|| format!("{before}_{}", &text[caret..]));
    let parse = |t: &str| crate::parse_full(crate::Lang::Python, t, None);
    let own = whole.as_deref().unwrap_or(text);
    let mut files = vec![File { text: own, tree: parse(own)? }];
    for s in sources {
        files.push(File { text: &s.text, tree: parse(&s.text)? });
    }

    let functions: Vec<_> = files.iter().map(|f| functions(&f.tree)).collect();
    let mut defs: Vec<Vec<Def>> = Vec::new();
    for (i, f) in files.iter().enumerate() {
        let of = |&(node, class): &(Node<'_>, Option<usize>)| {
            let fx = fixture_of(node, f.text)?;
            let p = node.child_by_field_name("name")?.start_position();
            let at = Place { file: i, line: p.row, col: chars_before(f.text, fx.at.start) };
            Some((fx.name, f.text[fx.at].to_string(), at, class))
        };
        defs.push(functions[i].iter().filter_map(|n| of(n).map(|(name, function, at, class)| Def { name, function, at, node: n.0, class })).collect());
    }

    // The test or fixture the caret is in: its header is all that has to be there.
    let row = before.matches('\n').count();
    let here = functions[0].iter().rfind(|(n, _)| n.start_position().row <= row && row <= n.end_position().row && takes_fixtures(*n, own))?;

    let mut used: Vec<&(&str, &str, &str)> = Vec::new();
    // The call that gives the fixture `name` to a function of `file` in `class`.
    let mut value_of = |name: &str, asking: Node, file: usize, class: Option<usize>| -> Option<(String, Option<Place>)> {
        for (i, all) in defs.iter().enumerate().skip(file) {
            // The last one of a name counts; not the one that asks for the one it replaces.
            let fits = |d: &Def| d.name == name && d.node.id() != asking.id() && (d.class.is_none() || i == file && d.class == class);
            let Some(k) = all.iter().rposition(fits) else { continue };
            let d = &all[k];
            let call = match d.class {
                Some(_) => format!("self.{}()", d.function),
                None => format!("{PREFIX}{i}[{k}]()"),
            };
            let is_async = src(d.node, files[i].text).starts_with("async");
            let value = match (is_async, yields(d.node)) {
                (false, false) => call,
                (false, true) => format!("next({call})"),
                (true, false) => format!("await {call}"),
                (true, true) => format!("await anext({call})"),
            };
            return Some((value, Some(d.at)));
        }
        let known = KNOWN.iter().find(|k| k.0 == name)?;
        if !used.contains(&known) {
            used.push(known);
        }
        Some((format!("{PREFIX}{name}()"), None))
    };

    // For each file: what goes above a row.
    type Added = HashMap<usize, (String, Vec<Value>)>;
    let mut added: Vec<Added> = Vec::new();
    let mut found = false;
    for (i, f) in files.iter().enumerate() {
        let mut of_file = Added::new();
        for &(node, class) in &functions[i] {
            let caret_here = i == 0 && node.id() == here.0.id();
            if !caret_here && !defs[i].iter().any(|d| d.node.id() == node.id()) {
                continue;
            }
            let Some(first) = node.child_by_field_name("body").and_then(|b| b.named_child(0)) else { continue };
            let row = first.start_position().row;
            let line = f.text.split('\n').nth(row).unwrap_or_default();
            // A body on the line of the header has no room.
            let indent = &line[..first.start_position().column.min(line.len())];
            if !indent.trim().is_empty() {
                continue;
            }
            let (mut said, mut values) = (indent.to_string(), Vec::new());
            for (name, byte) in untyped(node, f.text) {
                let Some((value, fixture)) = value_of(&name, node, i, class) else { continue };
                let col = said.chars().count();
                let parameter = caret_here.then(|| Place { file: 0, line: f.text[..byte].matches('\n').count(), col: chars_before(f.text, byte) });
                values.push(Value { line: 0, cols: col..col + name.chars().count(), parameter, fixture });
                said += &format!("{name} = {value}; ");
            }
            if !values.is_empty() {
                found |= caret_here;
                of_file.insert(row, (said.trim_end().to_string(), values));
            }
        }
        added.push(of_file);
    }
    if !found {
        return None;
    }

    let mut taken = names(&files[0].tree, files[0].text);
    let mut apart = vec![false];
    for f in &files[1..] {
        let own = names(&f.tree, f.text);
        apart.push(own.iter().any(|(name, st)| taken.get(name).is_some_and(|t| t != st)));
        if !apart[apart.len() - 1] {
            taken.extend(own);
        }
    }
    let mut out = Typed { text: String::with_capacity(text.len() * 2), lines: Vec::new(), deeper: apart, values: Vec::new() };
    let push = |out: &mut Typed, line: &str, from: Option<(usize, usize)>| {
        out.text.push_str(line);
        out.text.push('\n');
        out.lines.push(from);
    };
    for (i, f) in files.iter().enumerate() {
        let mut bare: HashMap<usize, ()> = HashMap::new();
        for d in &defs[i] {
            let outer = d.node.parent().filter(|p| p.kind() == "decorated_definition");
            let mut c = d.node.walk();
            for deco in outer.iter().flat_map(|o| o.named_children(&mut c).collect::<Vec<_>>()).filter(|n| n.kind() == "decorator" && fixture_decorator(*n, f.text).is_some()) {
                bare.extend((deco.start_position().row..=deco.end_position().row).map(|r| (r, ())));
            }
        }
        let imports = if i == 0 { Vec::new() } else { relative_imports(&f.tree, f.text, &sources[i - 1].package) };
        let apart = out.deeper[i];
        let deeper = if apart { "    " } else { "" };
        if apart {
            push(&mut out, &format!("def {PREFIX}of_{i}():"), None);
        }
        let shown = if i == 0 { text } else { f.text };
        for (row, line) in shown.split('\n').enumerate() {
            if let Some((said, values)) = added[i].get(&row) {
                let at = out.lines.len();
                out.values.extend(values.iter().map(|v| Value { line: at, cols: v.cols.start + deeper.len()..v.cols.end + deeper.len(), ..v.clone() }));
                push(&mut out, &format!("{deeper}{said}"), None);
            }
            let mut line = line.trim_end_matches('\r').to_string();
            if bare.contains_key(&row) {
                // As long as it was.
                let mut chars = line.chars();
                let first = chars.next();
                line = first.map(|_| format!("#{}", chars.as_str())).unwrap_or_default();
            }
            for (_, cols, module) in imports.iter().filter(|m| m.0 == row) {
                line.replace_range(cols.clone(), module);
            }
            push(&mut out, &format!("{deeper}{line}"), Some((i, row)));
        }
        // A call cannot go through the function's name, which a parameter may hide.
        let functions = defs[i].iter().map(|d| if d.class.is_none() { d.function.as_str() } else { "None" }).collect::<Vec<_>>().join(", ");
        if !apart {
            push(&mut out, &format!("{PREFIX}{i} = ({functions},)").replace("(,)", "()"), None);
        } else {
            push(&mut out, &format!("    return ({functions},)").replace("(,)", "()"), None);
            push(&mut out, &format!("{PREFIX}{i} = {PREFIX}of_{i}()"), None);
        }
    }
    for (name, module, of_type) in used {
        let import = format!("{PREFIX}{}", module.replace('.', "_"));
        push(&mut out, &format!("import {module} as {import}"), None);
        push(&mut out, &format!("def {PREFIX}{name}() -> {import}.{of_type}: ..."), None);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST: &str = "import pytest\n\n\n@pytest.fixture(\n    name=\"local\",\n)\ndef make(db):\n    \"\"\"Doc.\"\"\"\n    yield db\n\n\nclass TestA:\n    @pytest.fixture\n    def inner(self):\n        return {}\n\n    @pytest.mark.parametrize(\"n, text\", [])\n    def test_one(self, клієнт, local, inner, n, tmp_path, typed: int, other):\n        # first\n        клієнт.get()\n\n\ndef test_two(db):\n    db.\n";

    fn conftest() -> Vec<Source> {
        let near = "from .models import Client\nfrom .. import x\n@pytest.fixture\nasync def клієнт(db):\n    yield Client(db)\n@pytest.fixture\ndef db(db):\n    return db\n";
        let far = "@pytest.fixture\ndef db():\n    def it():\n        yield 1\n    return Session()\n";
        vec![Source { text: near.into(), package: "tests.api".into() }, Source { text: far.into(), package: String::new() }]
    }

    #[test]
    fn values_at_the_top_of_a_test() {
        let caret = TEST.find(".get()").unwrap() + 1;
        let t = typed(TEST, caret, &conftest()).unwrap();
        let has = |line: &str| assert!(t.text.lines().any(|l| l == line), "{line:?} not in\n{}", t.text);
        has("        клієнт = await anext(_litebrisk_1[0]()); local = next(_litebrisk_0[0]()); inner = self.inner(); tmp_path = _litebrisk_tmp_path();");
        has("    db = _litebrisk_1[1]();");
        has("#pytest.fixture(");
        has("#   name=\"local\",");
        has("#");
        has("#   @pytest.fixture");
        has("_litebrisk_0 = (make, None,)");
        // The nearer `db` asks for the farther one.
        has("    db = _litebrisk_2[0]();");
        has("from tests.api.models import Client");
        has("from tests import x");
        has("_litebrisk_1 = (клієнт, db,)");
        // Its `db` is another one: it stands apart.
        has("    def db():");
        has("    return (db,)");
        has("import pathlib as _litebrisk_pathlib");
        has("def _litebrisk_tmp_path() -> _litebrisk_pathlib.Path: ...");
        // The other test is as it was, and so is a conftest that is in no use.
        assert!(!t.text.contains("    db = _litebrisk_1[1]();\n    db."));

        // There and back.
        let line = TEST[..caret].matches('\n').count();
        let (l, c) = t.place(line, 15).unwrap();
        assert_eq!(t.text.lines().nth(l).unwrap(), "        клієнт.get()");
        assert_eq!(t.origin(l, c), Some(Place { file: 0, line, col: 15 }));
        // A parameter is where it has its value, and that comes from the fixture.
        let header = line - 2;
        let (l, c) = t.place(header, 25).unwrap();
        assert!(t.text.lines().nth(l).unwrap().chars().skip(c - 2).collect::<String>().starts_with("клієнт = "), "{l}:{c}");
        assert_eq!(t.origin(l, c), Some(Place { file: 1, line: 3, col: 10 }));
        assert_eq!(t.origin(l, 0), None);
        // A place in a conftest's text.
        let row = t.text.lines().position(|l| l == "    yield Client(db)").unwrap();
        assert_eq!(t.origin(row, 10), Some(Place { file: 1, line: 4, col: 10 }));
        let row = t.text.lines().position(|l| l == "        return Session()").unwrap();
        assert_eq!(t.origin(row, 15), Some(Place { file: 2, line: 4, col: 11 }));
    }

    #[test]
    fn half_typed_and_elsewhere() {
        let caret = TEST.find("    db.\n").unwrap() + 7;
        let t = typed(TEST, caret, &conftest()).unwrap();
        assert!(t.text.contains("\n    db = _litebrisk_1[1]();\n    db.\n"), "{}", t.text);
        // No fixture known: nothing to add.
        assert!(typed(TEST, caret, &[]).is_none());
        for (text, at) in [("", 0), ("def test_a(x):\n    x.", 21), ("def helper(tmp_path):\n    tmp_path.\n", 35), ("def test_a(tmp_path): tmp_path.\n", 31), ("def test_a(tmp_path", 19), ("x = 'тест", 5)] {
            assert!(typed(text, at.min(text.len()), &conftest()).is_none(), "{text:?}");
        }
        assert!(typed("def test_a(tmp_path):\r\n    tmp_path.", 36, &[]).is_some());
        // A caret that is in the middle of a character.
        assert!(typed("def test_a(tmp_path):\n    'я'", 28, &[]).is_none());
    }

    #[test]
    fn modules_in_full() {
        assert_eq!(absolute(".", "a.b").as_deref(), Some("a.b"));
        assert_eq!(absolute("...x.y", "a.b.c").as_deref(), Some("a.x.y"));
        assert_eq!((absolute("..x", ""), absolute(".x", "").as_deref(), absolute(".", "")), (None, Some("x"), None));
    }
}
