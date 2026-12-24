//! Annotations from the types a run saw (`run::seen_types`): what came into each function and
//! out of it is kept outside the project, by the names of the types, until the code of the
//! function changes.

use crate::cycles::is_plain_decorator;
use crate::facts::{Def, Facts, Kind, MODULE};
use crate::project::{is_test_path, Project};
use crate::rewrite::{apply, future_annotations, rewritten, typing_imports, Edit};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

/// How often each type was seen.
type Counts = BTreeMap<String, u64>;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Function {
    file: String,
    /// `Class.method`; in what Python before 3.11 writes, without the class.
    name: String,
    line: usize,
    calls: u64,
    /// `gen`, `asyncgen` or nothing.
    kind: String,
    params: Vec<(String, Counts)>,
    returns: Counts,
    yields: Counts,
    /// [`Def::code`] when it ran.
    #[serde(default)]
    code: u64,
}

/// What a run wrote.
#[derive(Default, Deserialize)]
struct Run {
    /// It had more calls than were looked at.
    stopped: bool,
    /// The project's files by the names their modules had.
    modules: HashMap<String, String>,
    functions: Vec<Function>,
}

/// The types of all runs, one entry per function.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Seen {
    modules: HashMap<String, String>,
    functions: Vec<Function>,
}

/// What a run gave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Added {
    pub functions: usize,
    pub stopped: bool,
}

const FILE: &str = "seen-types.json";
/// A larger file is not one this program wrote.
const MAX_FILE: u64 = 64 << 20;
/// More types than this for one place say that it takes anything.
const MAX_UNION: usize = 4;

fn read_json<T: serde::de::DeserializeOwned>(file: &Path) -> Result<T, String> {
    let size = std::fs::metadata(file).map_err(|e| e.to_string())?.len();
    if size > MAX_FILE {
        return Err(format!("{size} bytes"));
    }
    serde_json::from_slice(&std::fs::read(file).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

/// The definition a run saw: by its name and the line its decorators or its `def` begin on.
fn def_at(facts: &Facts, text: &str, name: &str, line: usize) -> Option<usize> {
    facts.defs.iter().enumerate().position(|(i, d)| {
        let first = text.get(..d.range.start).map_or(0, |t| t.matches('\n').count()) + 1;
        matches!(d.kind, Kind::Function | Kind::Method) && (first == line || d.line + 1 == line) && (facts.qualified(i) == name || d.name == name)
    })
}

/// Functions in functions are left out, and `overload`s, which never run.
fn is_offered(facts: &Facts, d: &Def) -> bool {
    let outer = d.kind == Kind::Function && d.parent == MODULE || d.kind == Kind::Method && facts.defs[d.parent as usize].kind == Kind::Class;
    outer && !d.decorators.iter().any(|x| x.name.ends_with("overload"))
}

impl Seen {
    pub fn load(root: &Path) -> Seen {
        // Without it there are no types yet, and a broken one is not worth keeping.
        read_json(&project::state_file(root, FILE)).unwrap_or_default()
    }

    pub fn forget(root: &Path) -> std::io::Result<()> {
        match std::fs::remove_file(project::state_file(root, FILE)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.functions.is_empty()
    }

    /// Adds what a run wrote to `out` to the types of the runs before, and removes that file.
    pub fn collect(root: &Path, out: &Path) -> Result<Added, String> {
        let run: Run = read_json(out)?;
        // Read already; a leftover is replaced by the next run.
        let _ = std::fs::remove_file(out);
        let mut seen = Seen::load(root);
        let added = seen.add(run, |rel| std::fs::read_to_string(root.join(rel)).ok());
        crate::save_state(root, &project::state_file(root, FILE), &seen).map_err(|e| e.to_string())?;
        Ok(added)
    }

    fn add(&mut self, run: Run, texts: impl Fn(&str) -> Option<String>) -> Added {
        let mut by_file: BTreeMap<String, Vec<Function>> = BTreeMap::new();
        for f in run.functions {
            by_file.entry(f.file.clone()).or_default().push(f);
        }
        let mut old: BTreeMap<(String, String), Function> = std::mem::take(&mut self.functions).into_iter().map(|f| ((f.file.clone(), f.name.clone()), f)).collect();
        let mut functions = 0;
        for (file, list) in by_file {
            let Some(text) = texts(&file) else { continue };
            let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
            let Some(facts) = Facts::read(text) else { continue };
            for mut f in list {
                let Some(i) = def_at(&facts, text, &f.name, f.line).filter(|&i| is_offered(&facts, &facts.defs[i])) else { continue };
                (f.name, f.code) = (facts.qualified(i), facts.defs[i].code);
                functions += 1;
                let key = (file.clone(), f.name.clone());
                if let Some(o) = old.remove(&key).filter(|o| o.code == f.code) {
                    f.calls += o.calls;
                    let more = |a: &mut Counts, b: Counts| b.into_iter().for_each(|(t, n)| *a.entry(t).or_default() += n);
                    more(&mut f.returns, o.returns);
                    more(&mut f.yields, o.yields);
                    for ((_, a), (_, b)) in f.params.iter_mut().zip(o.params) {
                        more(a, b);
                    }
                }
                old.insert(key, f);
            }
        }
        self.functions = old.into_values().collect();
        self.modules.extend(run.modules);
        Added { functions, stopped: run.stopped }
    }
}

/// A type as the collector writes it: `int`, `decimal:Decimal`, `dict[str, int | None]`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Ty {
    /// It cannot be told.
    Unknown,
    /// The elements of an empty container.
    Nothing,
    Mock,
    Name(Option<String>, String),
    Of(String, Vec<Ty>),
    /// `...` in a tuple.
    Rest,
    Any(Vec<Ty>),
}

/// Reads one type of `s` at `at`. The collector nests three deep.
fn parse(s: &str, at: &mut usize, depth: usize) -> Option<Ty> {
    let mut all = Vec::new();
    loop {
        let rest = &s[*at..];
        let end = rest.find(['[', ']', ',', '|', ' ']).unwrap_or(rest.len());
        let word = &rest[..end];
        *at += end;
        let ty = if s[*at..].starts_with('[') && depth > 0 {
            *at += 1;
            let mut args = Vec::new();
            loop {
                args.push(parse(s, at, depth - 1)?);
                if s[*at..].starts_with(", ") {
                    *at += 2;
                } else if s[*at..].starts_with(']') {
                    *at += 1;
                    break;
                } else {
                    return None;
                }
            }
            Ty::Of(word.to_string(), args)
        } else {
            let ident = |s: &str| !s.is_empty() && s.chars().all(|c| c == '_' || c == '.' || c.is_alphanumeric());
            match (word, word.split_once(':')) {
                ("?", _) => Ty::Unknown,
                ("!", _) => Ty::Nothing,
                ("mock", _) => Ty::Mock,
                ("...", _) => Ty::Rest,
                (_, Some((m, n))) if ident(m) && ident(n) => Ty::Name(Some(m.to_string()), n.to_string()),
                (w, None) if ident(w) => Ty::Name(None, w.to_string()),
                _ => return None,
            }
        };
        all.push(ty);
        if !s[*at..].starts_with(" | ") {
            break;
        }
        *at += 3;
    }
    Some(if all.len() == 1 { all.remove(0) } else { Ty::Any(all) })
}

fn read_type(s: &str) -> Ty {
    let mut at = 0;
    parse(s, &mut at, 8).filter(|_| at == s.len()).unwrap_or(Ty::Unknown)
}

fn builtin(n: &str) -> Ty {
    Ty::Name(None, n.to_string())
}

/// One type for all of them; `Unknown` when one is, or when they are too many.
fn joined(all: Vec<Ty>) -> Ty {
    let mut flat: Vec<Ty> = Vec::new();
    for t in all {
        match t {
            Ty::Any(more) => flat.extend(more),
            Ty::Nothing | Ty::Mock => {}
            t => flat.push(t),
        }
    }
    if flat.is_empty() {
        return Ty::Nothing;
    }
    if flat.contains(&Ty::Unknown) {
        return Ty::Unknown;
    }
    // The lists together, the dicts together: `list[int]` and `list[str]` are `list[int | str]`.
    let mut of: BTreeMap<String, Vec<Vec<Ty>>> = BTreeMap::new();
    let mut out: BTreeSet<Ty> = BTreeSet::new();
    for t in flat {
        match t {
            Ty::Of(name, args) => of.entry(name).or_default().push(args),
            t => {
                out.insert(t);
            }
        }
    }
    for (name, uses) in of {
        let same = uses.windows(2).all(|w| w[0].len() == w[1].len() && (w[0].last() == Some(&Ty::Rest)) == (w[1].last() == Some(&Ty::Rest)));
        let args = if name == "tuple" && !same {
            // Of different lengths: a tuple of any length, when it holds one type.
            let elements = uses.into_iter().flatten().filter(|t| *t != Ty::Rest).collect();
            vec![joined(elements), Ty::Rest]
        } else {
            let n = uses.first().map_or(0, Vec::len);
            (0..n).map(|i| joined(uses.iter().filter_map(|u| u.get(i).cloned()).collect())).collect()
        };
        out.insert(Ty::Of(name, args));
    }
    // An int is fine where a float is expected, a bool where an int is.
    if out.contains(&builtin("int")) {
        out.remove(&builtin("bool"));
    }
    if out.contains(&builtin("float")) {
        out.remove(&builtin("int"));
    }
    match out.len() {
        1 => out.pop_first().unwrap_or(Ty::Unknown),
        n if n > MAX_UNION => Ty::Unknown,
        _ => Ty::Any(out.into_iter().collect()),
    }
}

/// How the names of types are written in one file.
struct Names<'a> {
    rel: &'a str,
    facts: &'a Facts,
    modules: &'a HashMap<String, String>,
    /// The minor version of Python 3 the project runs on.
    minor: u32,
    /// Import statements the annotations need: read when the file runs, and by type checkers.
    imports: BTreeSet<String>,
    typing: BTreeSet<String>,
}

/// What one annotation needs.
#[derive(Default)]
struct Needs {
    imports: BTreeSet<String>,
    typing: BTreeSet<String>,
    /// A name that is not there yet when the function is defined.
    late: bool,
}

impl Names<'_> {
    /// The annotation for a type; None when it cannot be written here.
    fn write(&self, t: &Ty, at: usize, needs: &mut Needs) -> Option<String> {
        Some(match t {
            Ty::Unknown | Ty::Nothing | Ty::Mock | Ty::Rest => return None,
            Ty::Name(None, n) => n.clone(),
            Ty::Name(Some(m), n) => self.name(m, n, at, needs)?,
            Ty::Of(name, args) => {
                if self.minor < 9 {
                    return None;
                }
                let mut parts = Vec::new();
                for a in args {
                    match a {
                        Ty::Rest => parts.push("...".to_string()),
                        // `list` alone is right, only less exact.
                        a => match self.write(a, at, needs) {
                            Some(p) => parts.push(p),
                            None => return Some(name.clone()),
                        },
                    }
                }
                format!("{name}[{}]", parts.join(", "))
            }
            Ty::Any(all) => {
                if self.minor < 10 {
                    return None;
                }
                let none = builtin("None");
                let mut parts = Vec::new();
                for t in all.iter().filter(|t| **t != none) {
                    parts.push(self.write(t, at, needs)?);
                }
                if all.contains(&none) {
                    parts.push("None".into());
                }
                parts.join(" | ")
            }
        })
    }

    fn name(&self, module: &str, name: &str, at: usize, needs: &mut Needs) -> Option<String> {
        let top = name.split('.').next().unwrap_or(name);
        let home = self.modules.get(module);
        if home.is_some_and(|h| h == self.rel) {
            let d = self.facts.defs.iter().find(|d| d.parent == MODULE && d.kind == Kind::Class && d.name == top)?;
            needs.late |= d.range.end > at;
            return Some(name.to_string());
        }
        // `from package import Name` of a Name that lives in `package.module`.
        let near = |m: &str| m == module || module.strip_prefix(m).is_some_and(|r| r.starts_with('.')) || module.ends_with(&format!(".{m}"));
        let mut taken = self.facts.defs.iter().any(|d| d.parent == MODULE && d.name == top);
        for im in self.facts.imports.iter().filter(|i| i.owner == MODULE) {
            match &im.name {
                Some(n) if n == top && (near(&im.module) || im.level > 0 && module.ends_with(&im.module)) => {
                    needs.late |= im.typing;
                    return Some(format!("{}{}", im.bound, &name[top.len()..]));
                }
                None if im.module == module => {
                    needs.late |= im.typing;
                    let to = if module.split('.').next() == Some(&im.bound) { module } else { &im.bound };
                    return Some(format!("{to}.{name}"));
                }
                _ => taken |= im.bound == top,
            }
        }
        // The name means something else here, or the module is the script that ran.
        if taken || module == "__main__" {
            return None;
        }
        let line = format!("from {module} import {top}");
        if home.is_none() && index::imports::is_stdlib(module) {
            needs.imports.insert(line);
        } else {
            needs.typing.insert(line);
            needs.late = true;
        }
        Some(name.to_string())
    }

    /// The annotation with its imports noted; in quotes where it has to be.
    fn annotation(&mut self, t: &Ty, at: usize, bare: bool) -> Option<String> {
        let mut needs = Needs::default();
        let s = self.write(t, at, &mut needs)?;
        self.imports.append(&mut needs.imports);
        self.typing.append(&mut needs.typing);
        Some(if needs.late && !bare { format!("\"{s}\"") } else { s })
    }
}

/// Annotations for one function.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub file: String,
    /// `Class.method`.
    pub name: String,
    pub line: usize,
    pub col: usize,
    /// How many calls were looked at.
    pub calls: u64,
    /// `(a: int, b: str) -> None`: only what is added.
    pub signature: String,
    /// A decorator that may read the annotations and do something else then.
    pub decorator: Option<String>,
}

/// The annotations a function lacks, as text and as edits.
fn missing(f: &Function, i: usize, text: &str, tree: &tree_sitter::Tree, names: &mut Names, bare: bool) -> Option<(String, Vec<Edit>)> {
    let facts = names.facts;
    let d = &facts.defs[i];
    let at = d.range.start;
    let own = usize::from(d.kind == Kind::Method && !d.decorators.iter().any(|x| x.name == "staticmethod"));
    let (mut shown, mut edits) = (Vec::new(), Vec::new());
    for p in d.params.iter().skip(own).filter(|p| !p.typed) {
        let Some((_, counts)) = f.params.iter().find(|x| x.0 == p.name) else { continue };
        let mut types: Vec<Ty> = counts.keys().map(|t| read_type(t)).collect();
        let seen = joined(types.clone());
        // None alone says nothing about what else may come.
        if matches!(seen, Ty::Unknown | Ty::Nothing) || seen == builtin("None") {
            continue;
        }
        if let Some(r) = &p.default {
            let value = tree.root_node().descendant_for_byte_range(r.start, r.end);
            types.extend(value.and_then(|n| crate::typed::literal(n, text)).map(builtin));
        }
        let Some(t) = names.annotation(&joined(types), at, bare) else { continue };
        let stars = if p.star { if text[..p.end].trim_end_matches(p.name.as_str()).ends_with("**") { "**" } else { "*" } } else { "" };
        shown.push(format!("{stars}{}: {t}", p.name));
        edits.push(match &p.default {
            Some(r) => (p.end..r.start, format!(": {t} = ")),
            None => (p.end..p.end, format!(": {t}")),
        });
    }
    let mut result = String::new();
    if !d.returns && d.name != "__init__" {
        let counts = if f.kind.is_empty() { &f.returns } else { &f.yields };
        let all = joined(counts.keys().map(|t| read_type(t)).collect());
        let base = match f.kind.as_str() {
            "gen" => Some("Iterator"),
            "asyncgen" => Some("AsyncIterator"),
            _ => None,
        };
        let written = names.annotation(&all, at, bare).and_then(|t| match base {
            None => Some(t),
            Some(b) => {
                let outer = names.annotation(&Ty::Name(Some("collections.abc".into()), b.into()), at, bare)?;
                let (inner, quotes) = t.strip_prefix('"').and_then(|t| t.strip_suffix('"')).map_or((t.as_str(), ""), |t| (t, "\""));
                (names.minor >= 9).then(|| format!("{quotes}{outer}[{inner}]{quotes}"))
            }
        });
        if let (Some(t), Some(colon)) = (written, colon_of(tree, d, text)) {
            result = format!(" -> {t}");
            edits.push((colon..colon, result.clone()));
        }
    }
    (!edits.is_empty()).then(|| (format!("({}){result}", shown.join(", ")), edits))
}

/// Where the return annotation of a function goes: after its parameters.
fn colon_of(tree: &tree_sitter::Tree, d: &Def, text: &str) -> Option<usize> {
    let line = text.split_inclusive('\n').take(d.line).map(str::len).sum::<usize>();
    let name = line + text[line..].char_indices().nth(d.col)?.0;
    let mut n = tree.root_node().descendant_for_byte_range(name, name)?;
    while n.kind() != "function_definition" {
        n = n.parent()?;
    }
    Some(n.child_by_field_name("parameters")?.end_byte())
}

/// The annotations the types seen give to the functions of the project that lack them, as they
/// are now. Tests are left out: nobody reads their annotations. `minor`: Python 3.`minor`.
pub fn offers(seen: &Seen, p: &Project, texts: impl Fn(&str) -> Option<String>, minor: u32) -> Vec<Offer> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < seen.functions.len() {
        let file = &seen.functions[at].file;
        let n = seen.functions[at..].iter().take_while(|f| f.file == *file).count();
        let functions = &seen.functions[at..at + n];
        at += n;
        if is_test_path(file) || p.file(file).is_none() {
            continue;
        }
        let Some(text) = texts(file) else { continue };
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        for f in functions {
            each(seen, file, text, minor, |g| g.name == f.name, |f, facts, i, (signature, _)| {
                let d = &facts.defs[i];
                let decorator = d.decorators.iter().find(|x| !is_plain_decorator(&x.name)).map(|x| x.name.clone());
                out.push(Offer { file: file.clone(), name: f.name.clone(), line: d.line, col: d.col, calls: f.calls, signature, decorator });
            });
        }
    }
    out.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    out
}

/// Calls `take` for the functions of one file that `wanted` picks, that are as they ran and
/// that lack something. Returns the imports they need: when the file runs, and for checkers.
fn each(seen: &Seen, rel: &str, text: &str, minor: u32, wanted: impl Fn(&Function) -> bool, mut take: impl FnMut(&Function, &Facts, usize, (String, Vec<Edit>))) -> Option<(BTreeSet<String>, BTreeSet<String>)> {
    let tree = syntax::parse_full(syntax::Lang::Python, text, None)?;
    if tree.root_node().has_error() {
        return None;
    }
    let facts = Facts::of(&tree, text);
    let bare = future_annotations(text);
    let minor = if bare { minor.max(10) } else { minor };
    let mut names = Names { rel, facts: &facts, modules: &seen.modules, minor, imports: BTreeSet::new(), typing: BTreeSet::new() };
    for f in seen.functions.iter().filter(|f| f.file == rel && wanted(f)) {
        let mut of_name = (0..facts.defs.len()).filter(|&i| facts.defs[i].code == f.code && facts.qualified(i) == f.name);
        let Some(i) = of_name.next().filter(|&i| is_offered(&facts, &facts.defs[i])) else { continue };
        if let Some(m) = missing(f, i, text, &tree, &mut names, bare) {
            take(f, &facts, i, m);
        }
    }
    Some((names.imports, names.typing))
}

/// The text of the file `rel` with the annotations of the functions `chosen`, and the imports
/// they need. None when there is nothing to add. `project`: whether a top module is the project's.
pub fn annotate(seen: &Seen, rel: &str, text: &str, chosen: &BTreeSet<String>, minor: u32, project: &dyn Fn(&str) -> bool) -> Option<String> {
    rewritten(text, |text| {
        let mut edits = Vec::new();
        let (imports, typing) = each(seen, rel, text, minor, |f| chosen.contains(&f.name), |_, _, _, m| edits.extend(m.1))?;
        let mut new = apply(text, edits);
        for line in imports {
            let edit = index::imports::place(&new, &line, project);
            new = apply(&new, vec![edit]);
        }
        typing_imports(&new, &typing.into_iter().collect::<Vec<_>>(), project)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::File;

    const TEXT: &str = "import os\nfrom shop.money import Money\n\n\nclass Own:\n    def me(self, other):\n        return other\n\n\ndef f(a, b=None, *c, d=1, **kw):\n    return [a]\n\n\n@app.get(\"/\")\ndef g(n):\n    for i in range(n):\n        yield str(i)\n\n\ndef typed(a: int) -> int:\n    return a\n";

    fn run(functions: &str) -> Run {
        let modules = r#"{"shop.money": "shop/money.py", "__main__": "app/main.py", "shop.cart": "shop/cart.py"}"#;
        serde_json::from_str(&format!(r#"{{"limit": 200, "stopped": false, "modules": {modules}, "functions": [{functions}]}}"#)).unwrap()
    }

    fn function(name: &str, line: usize, kind: &str, params: &str, returns: &str, yields: &str) -> String {
        format!(r#"{{"file": "app/main.py", "name": "{name}", "line": {line}, "calls": 3, "kind": "{kind}", "params": [{params}], "returns": {{{returns}}}, "yields": {{{yields}}}}}"#)
    }

    fn seen(functions: &[String], text: &str) -> Seen {
        let mut s = Seen::default();
        s.add(run(&functions.join(",")), |_| Some(text.to_string()));
        s
    }

    fn all(s: &Seen, text: &str, minor: u32) -> Option<String> {
        let names = s.functions.iter().map(|f| f.name.clone()).collect();
        annotate(s, "app/main.py", text, &names, minor, &|m| m == "shop")
    }

    #[test]
    fn annotations_from_a_run() {
        let list = [
            function("Own.me", 6, "", r#"["self", {"__main__:Own": 3}], ["other", {"__main__:Own": 2, "None": 1}]"#, r#""__main__:Own": 3"#, ""),
            function(
                "f",
                10,
                "",
                r#"["a", {"int": 1, "float": 2}], ["b", {"shop.money:Money": 2}], ["d", {"int": 3}], ["c", {"decimal:Decimal": 1}], ["kw", {"shop.cart:Cart": 1, "str": 1}]"#,
                r#""list[int]": 1, "list[!]": 1, "list[float]": 1"#,
                "",
            ),
            function("g", 14, "gen", r#"["n", {"int": 1}]"#, "", r#""str": 3"#),
            function("typed", 20, "", r#"["a", {"int": 1}]"#, r#""int": 1"#, ""),
        ];
        let s = seen(&list, TEXT);
        assert_eq!(s.functions.len(), 4);
        let new = all(&s, TEXT, 12).unwrap();
        for want in [
            "    def me(self, other: \"Own | None\") -> \"Own\":",
            "def f(a: float, b: Money | None = None, *c: Decimal, d: int = 1, **kw: \"str | Cart\") -> list[float]:",
            "def g(n: int) -> Iterator[str]:",
            "from decimal import Decimal\n",
            "from collections.abc import Iterator\n",
            "if TYPE_CHECKING:\n    from shop.cart import Cart\n",
            "def typed(a: int) -> int:",
        ] {
            assert!(new.contains(want), "{want}\n---\n{new}");
        }
        let p = Project::new(vec![File { rel: "app/main.py".into(), facts: Facts::read(TEXT).unwrap() }], &[]);
        let offers = offers(&s, &p, |_| Some(TEXT.to_string()), 12);
        let shown: Vec<_> = offers.iter().map(|o| (o.name.as_str(), o.line, o.signature.as_str(), o.decorator.as_deref())).collect();
        assert_eq!(shown[0], ("Own.me", 5, "(other: \"Own | None\") -> \"Own\"", None));
        assert_eq!(shown[2], ("g", 14, "(n: int) -> Iterator[str]", Some("app.get")));
        assert_eq!(shown.len(), 3);
        // Python 3.9 has no `|`.
        assert!(all(&s, TEXT, 9).unwrap().contains("def f(a: float, b=None, *c: Decimal, d: int = 1, **kw) -> list[float]:"));
        assert!(all(&s, &format!("from __future__ import annotations\n{TEXT}"), 9).unwrap().contains("other: Own | None) -> Own:"));
    }

    #[test]
    fn a_changed_function_waits_for_a_new_run() {
        let list = [function("f", 1, "", r#"["a", {"int": 1}]"#, r#""None": 1"#, "")];
        let s = seen(&list, "def f(a):\n    pass\n");
        assert_eq!(all(&s, "x = 1\n\n\ndef f(a):  # moved\n    pass\n", 12).unwrap(), "x = 1\n\n\ndef f(a: int) -> None:  # moved\n    pass\n");
        assert_eq!(all(&s, "def f(a):\n    return a\n", 12), None);
        assert_eq!(all(&s, "def f(a):\n    pass\ndef (\n", 12), None);
    }

    #[test]
    fn runs_add_up_while_the_code_stays() {
        let text = "def f(a):\n    pass\n";
        let mut s = seen(&[function("f", 1, "", r#"["a", {"int": 1}]"#, r#""None": 1"#, "")], text);
        s.add(run(&function("f", 1, "", r#"["a", {"str": 2}]"#, r#""None": 2"#, "")), |_| Some(text.into()));
        assert_eq!((s.functions[0].calls, s.functions[0].params[0].1.len()), (6, 2));
        s.add(run(&function("f", 1, "", r#"["a", {"str": 2}]"#, r#""None": 2"#, "")), |_| Some("def f(a):\n    return 1\n".into()));
        assert_eq!((s.functions[0].calls, s.functions[0].params[0].1.len()), (3, 1));
    }

    #[test]
    fn what_says_nothing_is_not_annotated() {
        let join = |all: &[&str]| joined(all.iter().map(|t| read_type(t)).collect());
        assert_eq!(join(&["int", "?"]), Ty::Unknown);
        assert_eq!(join(&["mock", "int"]), builtin("int"));
        assert_eq!(join(&["mock"]), Ty::Nothing);
        assert_eq!(join(&["int", "str", "bytes", "None", "list[int]"]), Ty::Unknown);
        assert_eq!(join(&["tuple[int, str]", "tuple[int]"]), read_type("tuple[int | str, ...]"));
        assert_eq!(join(&["dict[!, !]", "dict[str, int]"]), read_type("dict[str, int]"));
        for broken in ["", "list[", "list[int", "a b", "[[[[[[[[[[[[", "int |", "a:b:c d"] {
            assert_eq!(read_type(broken), Ty::Unknown, "{broken}");
        }
        let list = [function("f", 1, "", r#"["a", {"None": 9}], ["b", {"other:main": 1}]"#, r#""?": 1"#, "")];
        let text = "main = 1\ndef f(a, b):\n    pass\n";
        assert_eq!(all(&seen(&list, text), text, 12), None);
    }
}
