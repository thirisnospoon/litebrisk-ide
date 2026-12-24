//! Where the start of a program goes: the tree of `python -X importtime`, what the project
//! imports for nothing, and imports that could wait until a function needs them.

use crate::facts::{Facts, Import, Kind, MODULE};
use crate::project::Project;
use i18n::mark;
use std::ops::Range;
use std::path::Path;
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Project,
    Package,
    Standard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Advice {
    /// Imported, and the file never uses it.
    Unused,
    /// Only functions use it.
    Lazy,
}

impl Advice {
    pub fn text(self) -> &'static str {
        match self {
            Advice::Unused => mark("not used in the file"),
            Advice::Lazy => mark("only functions use it: it can be imported there"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Module {
    pub name: String,
    pub depth: usize,
    /// Microseconds, without and with what it imports.
    pub own: u64,
    pub total: u64,
    pub origin: Origin,
    /// The import that loaded it: the project's file and its line, 0-based.
    pub at: Option<(String, usize)>,
    /// The name that import gives it there.
    pub bound: String,
    pub advice: Option<Advice>,
}

const RUN: &str = include_str!("slow_imports.py");
const START: &str = "-- litebrisk --";

/// `module`: `target` is a module's name, otherwise the path of a script.
pub fn command(python: &Path, target: &str, module: bool) -> Command {
    let mut c = platform::process::command(python);
    c.args(["-X", "importtime", "-X", "utf8", "-c", RUN, if module { "module" } else { "script" }, target]);
    c.env("PYTHONIOENCODING", "utf-8");
    c
}

/// The modules in tree order, the slowest first, and whatever else the program wrote.
/// Python prints a module after the ones it imports.
pub fn parse(stderr: &str) -> (Vec<Module>, String) {
    let stderr = stderr.rsplit_once(START).map_or(stderr, |(_, after)| after);
    let mut flat = Vec::new();
    let mut rest = String::new();
    for line in stderr.lines() {
        let row = line.strip_prefix("import time:").and_then(|r| {
            let mut cells = r.splitn(3, '|');
            let own = cells.next()?.trim().parse::<u64>().ok()?;
            let total = cells.next()?.trim().parse::<u64>().ok()?;
            let name = cells.next()?;
            let name = name.strip_prefix(' ').unwrap_or(name);
            let depth = (name.len() - name.trim_start().len()) / 2;
            Some(Module { name: name.trim().to_string(), depth, own, total, origin: Origin::Package, at: None, bound: String::new(), advice: None })
        });
        match row {
            Some(m) => flat.push(m),
            None if line.starts_with("import time:") || line.trim().is_empty() => {}
            None => {
                rest.push_str(line);
                rest.push('\n');
            }
        }
    }
    // Backwards a parent comes before its children.
    flat.reverse();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); flat.len()];
    let mut roots = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for i in 0..flat.len() {
        while stack.last().is_some_and(|&p| flat[p].depth >= flat[i].depth) {
            stack.pop();
        }
        match stack.last() {
            Some(&p) => children[p].push(i),
            None => roots.push(i),
        }
        stack.push(i);
    }
    let mut out = Vec::with_capacity(flat.len());
    let slowest_last = |v: &mut Vec<usize>| v.sort_by_key(|&i| flat[i].total);
    slowest_last(&mut roots);
    let mut stack: Vec<(usize, usize)> = roots.into_iter().map(|i| (i, 0)).collect();
    while let Some((i, depth)) = stack.pop() {
        out.push(Module { depth, ..flat[i].clone() });
        let mut inside = std::mem::take(&mut children[i]);
        slowest_last(&mut inside);
        stack.extend(inside.into_iter().map(|c| (c, depth + 1)));
    }
    (out, rest)
}

/// Finds the import that loaded each module and whether it is needed at the start. `entry`:
/// the file that was read. `slow`: from how many microseconds advice is worth it.
pub fn explain(modules: &mut [Module], p: &Project, entry: Option<usize>, texts: impl Fn(&str) -> Option<String>, slow: u64) {
    // The file of every module around the current one.
    let mut files: Vec<Option<usize>> = Vec::new();
    for m in modules.iter_mut() {
        files.truncate(m.depth);
        let from = match files.last() {
            Some(f) => *f,
            None => entry,
        };
        let own = p.module(from.or(entry).unwrap_or(0), &m.name).filter(|_| !p.files.is_empty());
        m.origin = match own {
            Some(_) => Origin::Project,
            None if index::imports::is_stdlib(&m.name) || m.name.starts_with('_') => Origin::Standard,
            None => Origin::Package,
        };
        files.push(own);
        let Some(from) = from else { continue };
        let file = &p.files[from];
        // `import a.b` loads `a` and then `a.b`.
        let loads = |im: &&Import| {
            let whole = if im.level > 0 {
                let base = p.target(from, im).map(|t| t.0);
                return own.is_some() && base == own;
            } else {
                match &im.name {
                    Some(n) if n != "*" => format!("{}.{n}", im.module),
                    _ => im.module.clone(),
                }
            };
            whole == m.name || whole.strip_prefix(m.name.as_str()).is_some_and(|r| r.starts_with('.'))
        };
        let found: Vec<&Import> = file.facts.imports.iter().filter(loads).collect();
        let Some(first) = found.first() else { continue };
        m.at = Some((file.rel.clone(), first.line));
        m.bound = first.bound.clone();
        if m.total < slow || found.len() > 1 {
            continue;
        }
        m.advice = advice(p, from, first, &texts);
    }
}

fn advice(p: &Project, file: usize, im: &Import, texts: &impl Fn(&str) -> Option<String>) -> Option<Advice> {
    let f = &p.files[file];
    if im.owner != MODULE || im.guarded || im.bound == "*" || f.rel.ends_with("__init__.py") || is_shared(p, file, im) {
        return None;
    }
    let used = f.facts.id(&im.bound).is_some_and(|id| f.facts.uses.iter().any(|u| u.name == id && !u.attr));
    if used {
        let text = texts(&f.rel)?;
        return lazy(&text, im.line, &im.bound).map(|_| Advice::Lazy);
    }
    let text = texts(&f.rel)?;
    let line = text.lines().nth(im.line).unwrap_or("");
    // `# noqa` and `as name` of itself say that it is meant.
    (!line.contains("noqa") && !line.contains(&format!("{0} as {0}", im.bound))).then_some(Advice::Unused)
}

/// Whether other code takes the name from this module: by an import, or by a path in a string.
pub(crate) fn is_shared(p: &Project, file: usize, im: &Import) -> bool {
    let f = &p.files[file];
    if f.facts.exports.as_ref().is_some_and(|e| e.contains(&im.bound)) || f.facts.namespace {
        return true;
    }
    p.files.iter().enumerate().any(|(i, g)| {
        let imported = g.facts.imports.iter().filter(|x| p.target(i, x).is_some_and(|t| t.0 == file)).any(|x| {
            let taken = p.target(i, x).and_then(|t| t.1);
            taken == Some("*") || taken == Some(im.bound.as_str()) || taken.is_none() && g.facts.id(&im.bound).is_some_and(|id| g.facts.uses.iter().any(|u| u.attr && u.name == id))
        });
        imported || g.facts.strings.iter().any(|(s, _)| s.contains('.') && p.dotted(s).is_some_and(|(t, n)| t == file && n == Some(im.bound.as_str())))
    })
}

/// The import of one name as a statement of its own.
pub(crate) fn statement(im: &Import) -> String {
    let bound = im.bound.as_str();
    match im.name.as_deref() {
        Some(n) if n == bound => format!("from {}{} import {n}", ".".repeat(im.level), im.module),
        Some(n) => format!("from {}{} import {n} as {bound}", ".".repeat(im.level), im.module),
        None if im.module.split('.').next() == Some(bound) => format!("import {}", im.module),
        None => format!("import {} as {bound}", im.module),
    }
}

/// The edit that takes the name of `im` out of its statement, or the statement out of the file.
/// None when a comment or another statement on the line would be lost.
pub(crate) fn without(text: &str, facts: &Facts, im: &Import) -> Option<(Range<usize>, String)> {
    let stated = text.get(im.range.clone())?;
    if im.shared {
        if stated.contains('#') {
            return None;
        }
        let left: Vec<String> = facts
            .imports
            .iter()
            .filter(|i| i.range == im.range && i.bound != im.bound)
            .map(|i| {
                let n = i.name.as_deref().unwrap_or(&i.module);
                if n == i.bound || i.name.is_none() && n.split('.').next() == Some(&i.bound) { n.to_string() } else { format!("{n} as {}", i.bound) }
            })
            .collect();
        let new = match im.name {
            Some(_) => format!("from {}{} import {}", ".".repeat(im.level), im.module, left.join(", ")),
            None => format!("import {}", left.join(", ")),
        };
        return Some((im.range.clone(), new));
    }
    // The whole line goes, unless something else is on it.
    let start = text[..im.range.start].rfind('\n').map_or(0, |i| i + 1);
    let end = text[im.range.end..].find('\n').map_or(text.len(), |i| im.range.end + i + 1);
    let alone = text[start..im.range.start].trim().is_empty() && text[im.range.end..end].trim().is_empty();
    // An import between blank lines leaves only those after it.
    let eol = if text[..start].ends_with("\r\n") { "\r\n" } else { "\n" };
    let blank = text[..start].strip_suffix(eol).is_some_and(|t| t.ends_with(eol)) && text[end..].starts_with(eol);
    alone.then(|| (start - if blank { eol.len() } else { 0 }..end, String::new()))
}

/// More functions than this, and the imports would be noise.
const MAX_FUNCTIONS: usize = 4;

/// Moves the module-level import of `bound` on `line` into the functions that use it, as
/// replacements in `text`. None when something outside function bodies needs the name, or a
/// function binds it.
pub fn lazy(text: &str, line: usize, bound: &str) -> Option<Vec<(Range<usize>, String)>> {
    let tree = syntax::parse_full(syntax::Lang::Python, text, None)?;
    if tree.root_node().has_error() {
        return None;
    }
    let facts = Facts::of(&tree, text);
    let im = facts.imports.iter().find(|i| i.line == line && i.bound == bound && i.owner == MODULE && !i.guarded)?;
    if facts.imports.iter().filter(|i| i.bound == bound).count() > 1 || facts.defs.iter().any(|d| d.parent == MODULE && d.name == bound) {
        return None;
    }
    let mut bodies: Vec<tree_sitter::Node> = Vec::new();
    let mut c = tree.walk();
    'walk: loop {
        let n = c.node();
        if n.kind() == "identifier" && text.get(n.byte_range()) == Some(bound) && !im.range.contains(&n.start_byte()) {
            let field = c.field_name();
            let parent = n.parent()?;
            let member = parent.kind() == "attribute" && field == Some("attribute") || parent.kind() == "keyword_argument" && field == Some("name");
            if !member {
                if matches!(parent.kind(), "global_statement" | "nonlocal_statement") {
                    return None;
                }
                // The outermost function whose body it is in.
                let mut body = None;
                let mut at = n;
                while let Some(p) = at.parent() {
                    if p.kind() == "function_definition" {
                        body = p.child_by_field_name("body").filter(|b| b.id() == at.id());
                    }
                    if p.kind() == "class_definition" && body.is_none() {
                        return None;
                    }
                    at = p;
                }
                let body = body?;
                if !bodies.iter().any(|b| b.id() == body.id()) {
                    bodies.push(body);
                }
            }
        }
        if c.goto_first_child() {
            continue;
        }
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                break 'walk;
            }
        }
    }
    // A function with a local of that name means something else by it.
    let local = facts.defs.iter().any(|d| matches!(d.kind, Kind::Function | Kind::Method) && d.params.iter().any(|p| p.name == bound));
    if bodies.is_empty() || bodies.len() > MAX_FUNCTIONS || local {
        return None;
    }
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let one = statement(im);
    let mut edits = vec![without(text, &facts, im)?];
    for b in bodies {
        let mut first = b.named_child(0)?;
        let doc = first.kind() == "expression_statement" && first.named_child(0).is_some_and(|s| s.kind() == "string");
        if doc {
            first = b.named_child(1)?;
        }
        let start = text[..first.start_byte()].rfind('\n').map_or(0, |i| i + 1);
        let indent = &text[start..first.start_byte()];
        if !indent.trim().is_empty() {
            // `def f(): return x`
            return None;
        }
        edits.push((first.start_byte()..first.start_byte(), format!("{one}{newline}{indent}")));
    }
    edits.sort_by_key(|e| e.0.start);
    Some(edits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::tests::project;

    const OUT: &str = "import time: self [us] | cumulative | imported package\nimport time:       100 |        100 | early\n-- litebrisk --\nimport time:        10 |         10 |     _json\nimport time:        50 |         60 |   json\nwarning: hi\nimport time:       900 |        900 |   pandas\nimport time:        40 |       1000 | app.core\nimport time:         5 |          5 | re\n";

    #[test]
    fn a_real_python_reads_a_script_without_running_it() {
        let Some(python) = crate::exec::python() else { return platform::skip_test("python", "a_real_python_reads_a_script_without_running_it") };
        let dir = std::env::temp_dir().join(format!("litebrisk-імпорти-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("helper_mod.py"), "X = 1\n").unwrap();
        std::fs::write(dir.join("main.py"), "import helper_mod\nif __name__ == '__main__':\n    raise SystemExit(3)\n").unwrap();
        let on = std::sync::atomic::AtomicBool::new(false);
        let limit = std::time::Duration::from_secs(60);
        for (target, module) in [(dir.join("main.py").to_string_lossy().into_owned(), false), ("main".into(), true)] {
            let mut c = command(&python, &target, module);
            c.current_dir(&dir);
            let out = crate::exec::run(c, None, limit, &on).unwrap();
            assert!(out.ok, "{}", out.stderr);
            let m = parse(&out.stderr).0;
            assert!(m.iter().any(|m| m.name == "helper_mod") && !m.iter().any(|m| m.name == "site"), "{m:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_tree_slowest_first() {
        let (m, rest) = parse(OUT);
        assert_eq!(m.iter().map(|m| (m.name.as_str(), m.depth, m.own, m.total)).collect::<Vec<_>>(), [
            ("app.core", 0, 40, 1000),
            ("pandas", 1, 900, 900),
            ("json", 1, 50, 60),
            ("_json", 2, 10, 10),
            ("re", 0, 5, 5)
        ]);
        assert_eq!(rest, "warning: hi\n");
        assert_eq!(parse(""), (vec![], String::new()));
    }

    #[test]
    fn who_imported_what_and_is_it_needed() {
        let core = "import json\nimport pandas as pd\n\ndef f():\n    return pd.DataFrame()\n";
        let main = "import re\nfrom app import core\ncore.f()\n";
        let p = project(&[("app/__init__.py", ""), ("app/core.py", core), ("main.py", main)]);
        let (mut m, _) = parse(OUT);
        let text = |rel: &str| Some(if rel == "main.py" { main } else { core }.to_string());
        explain(&mut m, &p, p.file("main.py"), text, 0);
        let got: Vec<_> = m.iter().map(|m| (m.name.as_str(), m.origin, m.at.as_ref().map(|a| (a.0.as_str(), a.1)), m.advice)).collect();
        assert_eq!(got, [
            ("app.core", Origin::Project, Some(("main.py", 1)), None),
            ("pandas", Origin::Package, Some(("app/core.py", 1)), Some(Advice::Lazy)),
            ("json", Origin::Standard, Some(("app/core.py", 0)), Some(Advice::Unused)),
            ("_json", Origin::Standard, None, None),
            ("re", Origin::Standard, Some(("main.py", 0)), Some(Advice::Unused)),
        ]);
    }

    fn moved(text: &str, line: usize, bound: &str) -> Option<String> {
        let mut s = text.to_string();
        for (r, t) in lazy(text, line, bound)?.into_iter().rev() {
            s.replace_range(r, &t);
        }
        Some(s)
    }

    #[test]
    fn moving_an_import_into_functions() {
        assert_eq!(
            moved("import os\r\nimport pandas as pd\r\n\r\ndef f():\r\n\t'''doc'''\r\n\treturn pd.x\r\n", 1, "pd").unwrap(),
            "import os\r\n\r\ndef f():\r\n\t'''doc'''\r\n\timport pandas as pd\r\n\treturn pd.x\r\n"
        );
        assert_eq!(
            moved("from a import b, c as d\nclass K:\n    def m(self):\n        return d\nb\n", 0, "d").unwrap(),
            "from a import b\nclass K:\n    def m(self):\n        from a import c as d\n        return d\nb\n"
        );
        for eol in ["\n", "\r\n"] {
            let lines = |s: &str| s.replace('\n', eol);
            assert_eq!(
                moved(&lines("import os\n\nimport x\n\n\ndef f():\n    return x\n"), 2, "x").unwrap(),
                lines("import os\n\n\ndef f():\n    import x\n    return x\n"),
                "between blank lines"
            );
        }
        for no in [
            "import x\ndef f(a=x.y):\n    pass\n",
            "import x\n@x.y\ndef f():\n    pass\n",
            "import x\ndef f(a: x.T):\n    return x\n",
            "import x\nclass A:\n    b = x.c\n",
            "import x\ndef f():\n    global x\n    x = 1\n",
            "import x\ndef f(): return x\n",
            "import x; y = 1\ndef f():\n    return x\n",
            "import x\ndef f():\n    pass\n",
        ] {
            assert_eq!(moved(no, 0, "x"), None, "{no}");
        }
    }
}
