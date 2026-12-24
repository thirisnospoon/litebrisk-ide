//! The likely cause of a traceback in plain words, from built-in rules.
//!
//! A rule speaks only of what the traceback and the source prove: no rule, or any doubt, is no
//! text. Sentences are English keys of the catalogs with placeholders; names and code in them
//! stand between backticks.

use crate::traceback::{self, TraceFrame, Traceback};
use i18n::mark;
use std::path::{Path, PathBuf};
use syntax::failing::{ExprKind, Failing, NoValue};

/// What is known besides the traceback.
pub struct Facts<'a> {
    pub root: &'a Path,
    /// The folder the program ran in.
    pub cwd: &'a Path,
    /// The project's files, relative, with `/`.
    pub files: &'a [String],
    /// The text of a source file; `None` for one that must not or cannot be read.
    pub read: &'a dyn Fn(&Path) -> Option<String>,
    pub is_stdlib: &'a dyn Fn(&str) -> bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sentence {
    english: &'static str,
    args: Vec<(&'static str, String)>,
}

impl Sentence {
    /// In the interface language.
    pub fn text(&self) -> String {
        // In one pass: a value may itself look like a placeholder.
        let mut rest = i18n::tr(self.english);
        let mut out = String::new();
        while let Some(open) = rest.find('{') {
            out.push_str(&rest[..open]);
            let found = self.args.iter().find_map(|(k, v)| Some((v, rest[open + 1..].strip_prefix(k)?.strip_prefix('}')?)));
            match found {
                Some((value, after)) => {
                    out.push_str(value);
                    rest = after;
                }
                None => {
                    out.push('{');
                    rest = &rest[open + 1..];
                }
            }
        }
        out.push_str(rest);
        out
    }
}

/// Characters of a value that are repeated in a sentence.
const MAX_VALUE: usize = 80;

pub(crate) fn say(english: &'static str, args: &[(&'static str, &str)]) -> Sentence {
    let clean = |v: &str| {
        let v = v.replace('`', "'").replace(['\n', '\r', '\t'], " ");
        match v.char_indices().nth(MAX_VALUE) {
            Some((i, _)) => format!("{}…", &v[..i]),
            None => v,
        }
    };
    Sentence { english, args: args.iter().map(|(k, v)| (*k, clean(v))).collect() }
}

fn between<'a>(text: &'a str, before: &str, after: &str) -> Option<&'a str> {
    let rest = &text[text.find(before)? + before.len()..];
    Some(&rest[..rest.find(after)?])
}

/// The value of a quoted name: `'x'`.
fn quoted(text: &str) -> Option<&str> {
    let q = text.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
    text[1..].find(q).map(|end| &text[1..end + 1])
}

struct Case<'a> {
    t: &'a Traceback,
    facts: &'a Facts<'a>,
    /// The frame that raised.
    raised: Option<&'a TraceFrame>,
    /// The deepest frame in the project.
    ours: Option<&'a TraceFrame>,
    /// The text of `ours`' file.
    source: Option<String>,
}

/// The likely cause, in one or two sentences; empty when no rule is certain.
pub fn explain(t: &Traceback, facts: &Facts) -> Vec<Sentence> {
    let ours = t.frames.iter().rev().find(|f| traceback::in_project(facts.root, &full(facts, f).to_string_lossy()));
    let case = Case { t, facts, raised: t.frames.last(), ours, source: ours.and_then(|f| (facts.read)(&full(facts, f))) };
    case.explain().unwrap_or_default()
}

fn full(facts: &Facts, f: &TraceFrame) -> PathBuf {
    traceback::full_path(facts.cwd, &f.file)
}

type Said = Option<Vec<Sentence>>;

impl Case<'_> {
    fn explain(&self) -> Said {
        let m = self.t.first_line();
        match self.t.class() {
            "AttributeError" => self.attribute(m),
            "TypeError" => self.type_error(m),
            "KeyError" => self.key(m),
            "IndexError" => self.index(m),
            "ModuleNotFoundError" => self.module(m),
            "ImportError" => self.import(m),
            "UnboundLocalError" => self.unbound(m),
            "NameError" => self.name(m),
            "RuntimeError" => self.runtime(m),
            "RecursionError" => self.recursion(),
            "ZeroDivisionError" => self.zero(),
            "UnicodeDecodeError" => self.decode(m),
            "UnicodeEncodeError" => self.encode(m),
            "JSONDecodeError" => self.json(m),
            "ValueError" => self.value(m),
            "FileNotFoundError" => self.not_found(m),
            "PermissionError" => self.permission(m),
            "IsADirectoryError" => Some(vec![say(mark("`{path}` is a folder, and the program opens it as a file."), &[("path", os_path(m)?)])]),
            "TabError" => Some(vec![say(mark("The indentation of this file mixes tabs and spaces. Use only one of them."), &[])]),
            _ => self.connection(),
        }
        .or_else(|| self.connection())
    }

    /// The failing line, when it is the project's own code that raised and its source is known.
    fn line(&self) -> Option<Failing<'_>> {
        let ours = self.ours.filter(|o| self.raised.is_some_and(|r| std::ptr::eq(r, *o)))?;
        Failing::new(self.source.as_deref()?, ours.line.checked_sub(1)?, &ours.code)
    }

    /// `line` (0-based) of the failing file, for a sentence.
    fn number(line: usize) -> String {
        (line + 1).to_string()
    }

    // --- None ---------------------------------------------------------------------------

    /// Why `e` is `None`. `need`: what it was used for.
    fn none(&self, line: &Failing, e: &syntax::failing::Expr) -> Said {
        match e.kind {
            ExprKind::Call | ExprKind::Await => {
                let mut said = vec![say(mark("`{call}()` returned None here."), &[("call", &e.text)])];
                said.extend(self.why_none(line, e));
                Some(said)
            }
            ExprKind::Name => {
                let Some((at, value)) = line.only_value(&e.text).filter(|(_, v)| matches!(v.kind, ExprKind::Call | ExprKind::Await)) else {
                    return Some(vec![say(mark("`{name}` is None on this line."), &[("name", &e.text)])]);
                };
                let args = [("name", e.text.as_str()), ("call", &value.text), ("line", &Self::number(at))];
                let mut said = vec![say(mark("`{name}` is None: it is what `{call}()` returned on line {line}."), &args)];
                said.extend(self.why_none(line, &value));
                Some(said)
            }
            ExprKind::Other => Some(vec![say(mark("`{name}` is None on this line."), &[("name", &e.text)])]),
        }
    }

    /// Why the call `e` gave `None`.
    fn why_none(&self, line: &Failing, e: &syntax::failing::Expr) -> Option<Sentence> {
        let called = e.text.as_str();
        if e.kind == ExprKind::Call && called.chars().all(|c| c.is_alphanumeric() || c == '_') {
            return match line.no_value(called)? {
                NoValue::Never(def) => Some(say(mark("`{name}()` (line {line}) has no `return` with a value, so it always gives None."), &[("name", called), ("line", &Self::number(def))])),
                NoValue::Sometimes(def) => {
                    Some(say(mark("`{name}()` (line {line}) can end without a `return`, and then it gives None."), &[("name", called), ("line", &Self::number(def))]))
                }
            };
        }
        let (owner, method) = called.rsplit_once('.')?;
        match (owner, method) {
            ("re", "match" | "search" | "fullmatch") => Some(say(mark("`{call}()` gives None when nothing matches."), &[("call", called)])),
            ("random", "shuffle") => Some(say(mark("`random.shuffle()` changes the list itself and returns nothing."), &[])),
            (_, "sort" | "append" | "extend" | "insert" | "reverse") => {
                Some(say(mark("Methods such as `{method}()` change the object itself and return nothing."), &[("method", method)]))
            }
            _ => None,
        }
    }

    // --- AttributeError -----------------------------------------------------------------

    fn attribute(&self, m: &str) -> Said {
        let attribute = between(m, "has no attribute '", "'")?;
        if m.starts_with("'NoneType' object") {
            let line = self.line()?;
            return self.none(&line, &line.owner_of(attribute)?);
        }
        if m.starts_with("'coroutine' object") {
            let line = self.line()?;
            return self.coroutine(line.owner_of(attribute));
        }
        if let Some(module) = m.strip_prefix("partially initialized module ").or_else(|| m.strip_prefix("module ")).and_then(quoted) {
            if let Some(said) = self.shadowed(module) {
                return Some(said);
            }
            if m.contains("partially initialized") {
                return self.circular(module, attribute);
            }
        }
        None
    }

    fn coroutine(&self, e: Option<syntax::failing::Expr>) -> Said {
        let not_awaited = mark("An `async` function was called without `await`: this is a coroutine, not its result.");
        Some(vec![match e.filter(|e| e.kind == ExprKind::Call) {
            Some(e) => say(mark("`{call}()` is asynchronous and gives a coroutine until it is awaited: `await {call}()`."), &[("call", &e.text)]),
            None => say(not_awaited, &[]),
        }])
    }

    /// The project has a file named as the standard module `module`, next to the program or
    /// in the folder it runs in, and Python took that one.
    fn shadowed(&self, module: &str) -> Said {
        let top = module.split('.').next()?;
        if !(self.facts.is_stdlib)(top) {
            return None;
        }
        // `sys.path` begins with the folder of the script.
        let script = full(self.facts, self.t.frames.first()?);
        let file = script.parent()?.join(format!("{top}.py"));
        let relative = crate::relativize(self.facts.root, &file);
        self.facts.files.iter().any(|f| f.eq_ignore_ascii_case(&relative)).then(|| {
            vec![say(mark("Python imports your file `{file}` instead of its own module `{module}`. Rename the file."), &[("file", &relative), ("module", top)])]
        })
    }

    /// A circular import, with the files that import one another.
    fn circular(&self, module: &str, name: &str) -> Said {
        // The frames that import, by file: `a.py → b.py → a.py`.
        let mut files: Vec<String> = Vec::new();
        for f in self.t.frames.iter().filter(|f| f.function == "<module>" && !f.file.starts_with('<')) {
            let shown = crate::relativize(self.facts.root, &full(self.facts, f));
            if files.last() != Some(&shown) {
                files.push(shown);
            }
        }
        let own = format!("{}.py", module.replace('.', "/"));
        let init = format!("{}/__init__.py", module.replace('.', "/"));
        let of_module = |f: &String| [&own, &init].iter().any(|m| f == *m || f.ends_with(&format!("/{m}")));
        let start = files.iter().position(of_module)?;
        let mut circle = files[start..].to_vec();
        if circle.len() < 2 {
            return None;
        }
        if circle.last() != circle.first() {
            circle.push(circle[0].clone());
        }
        let args = [("files", circle.join(" → ")), ("name", name.to_string()), ("module", module.to_string())];
        let args: Vec<(&'static str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
        Some(vec![
            say(mark("These files import one another: {files}. `{module}` has not reached the line that defines `{name}` yet."), &args),
            say(mark("Move what both need to a third file, or import it inside the function that uses it."), &[]),
        ])
    }

    // --- TypeError ----------------------------------------------------------------------

    fn type_error(&self, m: &str) -> Said {
        if let Some(said) = self.none_type(m) {
            return Some(said);
        }
        if m.starts_with("'coroutine' object is not") {
            let line = self.line();
            let e = line.as_ref().and_then(|l| if m.ends_with("subscriptable") { l.subscript().map(|s| s.0) } else { l.iterated() });
            return self.coroutine(e);
        }
        if let Some(kind) = between(m, "object ", " can't be used in 'await' expression") {
            return Some(vec![say(mark("`await` works only with asynchronous calls, and this one gave `{type}`: the function is not `async`."), &[("type", kind)])]);
        }
        self.arguments(m).or_else(|| self.operands(m)).or_else(|| self.other_types(m))
    }

    fn none_type(&self, m: &str) -> Said {
        if m == "'NoneType' object is not subscriptable" || m == "'NoneType' object does not support item assignment" {
            let line = self.line()?;
            return self.none(&line, &line.subscript()?.0);
        }
        if m == "'NoneType' object is not iterable" || m == "cannot unpack non-iterable NoneType object" {
            let line = self.line()?;
            return self.none(&line, &line.iterated()?);
        }
        let types = m.strip_prefix("unsupported operand type(s) for ")?;
        let (operator, types) = types.split_once(": ")?;
        let (left, right) = types.split_once(" and ")?;
        let line = self.line()?;
        let (l, r) = line.operands(operator)?;
        match (left, right) {
            ("'NoneType'", "'NoneType'") => None,
            ("'NoneType'", _) => self.none(&line, &l),
            (_, "'NoneType'") => self.none(&line, &r),
            _ => None,
        }
    }

    fn arguments(&self, m: &str) -> Said {
        let (called, rest) = m.split_once("() ")?;
        let short = called.rsplit('.').next()?;
        if rest == "missing 1 required positional argument: 'self'" {
            // `Cart.total` or, before Python 3.10, only `total`.
            return Some(vec![match called.rsplit_once('.') {
                Some((class, _)) => say(
                    mark("`{method}()` was called on the class `{class}` itself. Create an object first: `{class}().{method}()`."),
                    &[("method", short), ("class", class.rsplit('.').next()?)],
                ),
                None => say(mark("`{method}()` was called on the class itself, without an object. Create an object first."), &[("method", short)]),
            }]);
        }
        if let Some(name) = rest.strip_prefix("got an unexpected keyword argument ").and_then(quoted) {
            return Some(vec![say(mark("`{function}()` has no parameter named `{name}`."), &[("function", short), ("name", name)])]);
        }
        // `takes 1 positional argument but 2 were given`
        let taken: usize = between(rest, "takes ", " positional argument")?.parse().ok()?;
        let given: usize = between(rest, " but ", " w")?.parse().ok()?;
        if given != taken + 1 {
            return None;
        }
        let class = called.rsplit_once('.').and_then(|(c, _)| c.rsplit('.').next()).unwrap_or_default();
        let line = self.line()?;
        let def = line.method_without_self(class, short)?;
        Some(vec![say(
            mark("The method `{method}()` (line {line}) has no `self`. Python passes the object as the first argument: `def {method}(self, …)`."),
            &[("method", short), ("line", &Self::number(def))],
        )])
    }

    fn operands(&self, m: &str) -> Said {
        let text_and_number = |a: &str, b: &str| a == "str" && matches!(b, "int" | "float") || b == "str" && matches!(a, "int" | "float");
        // `can only concatenate str (not "int") to str`
        let joined = between(m, "can only concatenate str (not \"", "\") to str").map(|other| ("+", "str", other));
        let types = joined.or_else(|| {
            let (operator, types) = m.strip_prefix("unsupported operand type(s) for ")?.split_once(": ")?;
            let (a, b) = types.split_once(" and ")?;
            Some((operator, quoted(a)?, quoted(b)?))
        });
        let types = types.or_else(|| {
            // `'<' not supported between instances of 'str' and 'int'`
            let operator = quoted(m)?;
            let (a, b) = m.split_once("not supported between instances of ")?.1.split_once(" and ")?;
            Some((operator, quoted(a)?, quoted(b)?))
        });
        let (operator, a, b) = types?;
        if !text_and_number(a, b) {
            return None;
        }
        Some(vec![say(
            mark("`{operator}` got a text and a number. Turn the text into a number with `int()` or `float()`, or the number into text with `str()`."),
            &[("operator", operator)],
        )])
    }

    fn other_types(&self, m: &str) -> Said {
        if let Some(kind) = between(m, "Object of type ", " is not JSON serializable") {
            return Some(vec![say(mark("JSON has no way to write a `{type}`. Turn it into text, a number, a list or a dictionary first."), &[("type", kind)])]);
        }
        if let Some(kind) = m.strip_prefix("unhashable type: ").and_then(quoted).filter(|k| matches!(*k, "list" | "dict" | "set")) {
            return Some(vec![say(mark("A `{type}` can change, so it cannot be a dictionary key or an element of a set. A `tuple` can."), &[("type", kind)])]);
        }
        let kind = quoted(m).filter(|_| m.ends_with("object is not callable"))?;
        let line = self.line()?;
        let e = line.called().filter(|e| e.kind == ExprKind::Name)?;
        Some(vec![match kind {
            "module" => say(mark("`{name}` is a module, and a module cannot be called. Call something in it."), &[("name", &e.text)]),
            _ => say(mark("`{name}` is a `{type}` here, not a function, so it cannot be called."), &[("name", &e.text), ("type", kind)]),
        }])
    }

    // --- Keys and indexes ---------------------------------------------------------------

    fn key(&self, m: &str) -> Said {
        // `os.environ["X"]` raises in os.py.
        if self.raised.is_some_and(|r| matches!(name(&r.file), "os.py" | "<frozen os>")) {
            let variable = quoted(m)?;
            return Some(vec![say(mark("The environment variable `{name}` is not set for this run."), &[("name", variable)])]);
        }
        let line = self.line()?;
        let (object, _) = line.subscript()?;
        let args = [("name", object.text.as_str()), ("key", m)];
        let said = match object.kind {
            ExprKind::Name | ExprKind::Other => say(mark("`{name}` has no key `{key}`. `{name}.get({key})` gives None for a missing key instead."), &args),
            ExprKind::Call | ExprKind::Await => say(mark("What `{name}()` returned has no key `{key}`."), &args),
        };
        Some(vec![said])
    }

    fn index(&self, m: &str) -> Said {
        if m == "pop from empty list" {
            return Some(vec![say(mark("`pop()` was called on a list that is empty."), &[])]);
        }
        if !matches!(m, "list index out of range" | "string index out of range" | "tuple index out of range" | "list assignment index out of range") {
            return None;
        }
        let line = self.line()?;
        let (object, index) = line.subscript()?;
        if matches!(object.kind, ExprKind::Call | ExprKind::Await) {
            return None;
        }
        let name = object.text.as_str();
        if let Ok(n) = index.parse::<usize>() {
            if name == "sys.argv" {
                return Some(vec![say(mark("The program was started with fewer than {n} parameters. Add them to the run configuration."), &[("n", &n.to_string())])]);
            }
            let needed = n.saturating_add(1).to_string();
            return Some(vec![match n {
                0 => say(mark("`{name}` is empty, so it has no first element."), &[("name", name)]),
                _ => say(mark("`{name}[{index}]` is element number {needed}, and `{name}` has fewer."), &[("name", name), ("index", &index), ("needed", &needed)]),
            }]);
        }
        if index.replace(' ', "") == format!("len({name})") {
            return Some(vec![say(mark("Counting starts at 0, so the last element of `{name}` is `{name}[-1]`, one before `len({name})`."), &[("name", name)])]);
        }
        Some(vec![say(mark("`{index}` is past the end of `{name}` here. Counting starts at 0."), &[("name", name), ("index", &index)])])
    }

    // --- Imports ------------------------------------------------------------------------

    fn module(&self, m: &str) -> Said {
        let module = m.strip_prefix("No module named ").and_then(quoted)?;
        let top = module.split('.').next()?;
        // "No module named 'app.db'; 'app' is not a package"
        if m.contains("is not a package") {
            return self.shadowed(top).or_else(|| Some(vec![say(mark("`{name}` is a single file, not a package, so nothing can be imported from inside it."), &[("name", top)])]));
        }
        if module != top {
            return None;
        }
        if REMOVED.contains(&top) {
            return Some(vec![say(mark("`{module}` is no longer a part of Python: newer versions come without it."), &[("module", top)])]);
        }
        if (self.facts.is_stdlib)(top) || top.starts_with('_') {
            return None;
        }
        if crate::failure::in_project(self.facts.files, top) {
            return Some(vec![say(
                mark("`{module}` is in the project, but not in a folder Python looks in. Mark its folder as a source root, or start the program from there."),
                &[("module", top)],
            )]);
        }
        let package = crate::env::installed::dist_for_module(top);
        Some(vec![if package.eq_ignore_ascii_case(&top.replace('_', "-")) {
            say(mark("`{module}` is not installed for the Python that ran this."), &[("module", top)])
        } else {
            say(mark("`{module}` is not installed for the Python that ran this. Its package is called `{package}`."), &[("module", top), ("package", &package)])
        }])
    }

    fn import(&self, m: &str) -> Said {
        let name = m.strip_prefix("cannot import name ").and_then(quoted)?;
        let module = m.split_once("from partially initialized module ").and_then(|(_, r)| quoted(r));
        match module {
            Some(module) => self.shadowed(module).or_else(|| self.circular(module, name)),
            None => self.shadowed(m.split_once("' from ").and_then(|(_, r)| quoted(r))?),
        }
    }

    // --- Names --------------------------------------------------------------------------

    fn unbound(&self, m: &str) -> Said {
        let name = between(m, "local variable '", "'")?;
        let line = self.line()?;
        let at = line.assigned_in_function(name)?;
        let args = [("name", name), ("line", &Self::number(at))];
        Some(vec![if line.module_has(name) {
            say(
                mark("Line {line} gives `{name}` a value inside this function, which makes it a local variable here, separate from the one of the module. Write `global {name}` to change that one."),
                &args,
            )
        } else {
            say(mark("`{name}` gets its value on line {line}, and this line ran without that one."), &args)
        }])
    }

    fn name(&self, m: &str) -> Said {
        let name = quoted(m.strip_prefix("name ")?).filter(|_| m.contains("is not defined"))?;
        let python = match name {
            "true" => "True",
            "false" => "False",
            "null" | "nil" | "undefined" => "None",
            _ if (self.facts.is_stdlib)(name) => {
                let line = self.line()?;
                return (!line.module_has(name)).then(|| vec![say(mark("`{name}` is a module of Python that is not imported here: `import {name}`."), &[("name", name)])]);
            }
            _ => return None,
        };
        Some(vec![say(mark("Python writes `{name}` as `{python}`."), &[("name", name), ("python", python)])])
    }

    // --- While running ------------------------------------------------------------------

    fn runtime(&self, m: &str) -> Said {
        let what = match m {
            "dictionary changed size during iteration" | "dictionary keys changed during iteration" => {
                mark("The loop goes over a dictionary, and keys were added or removed meanwhile. Go over a copy: `for key in list(…)`.")
            }
            "Set changed size during iteration" => mark("The loop goes over a set, and elements were added or removed meanwhile. Go over a copy: `for item in list(…)`."),
            "deque mutated during iteration" => mark("The loop goes over a deque that was changed meanwhile. Go over a copy: `for item in list(…)`."),
            "asyncio.run() cannot be called from a running event loop" => mark("An event loop is running here already. Write `await` instead of `asyncio.run()`."),
            "no running event loop" => mark("This needs a running event loop: call it from an `async` function started with `asyncio.run()`."),
            _ => return None,
        };
        Some(vec![say(what, &[])])
    }

    fn recursion(&self) -> Said {
        let last = self.raised?;
        let calls = self.t.frames.iter().rev().take_while(|f| f.file == last.file && f.function == last.function).count();
        // Fewer in a row: several functions call one another, or it fails in what they call.
        (calls >= 3 && !last.function.is_empty() && !last.function.starts_with('<'))
            .then(|| vec![say(mark("`{function}()` calls itself again and again and never stops. It needs a case in which it returns without that call."), &[("function", &last.function)])])
    }

    fn zero(&self) -> Said {
        let line = self.line()?;
        let divisor = ["/", "//", "%", "/=", "//=", "%="].iter().find_map(|o| line.operands(o))?.1;
        Some(vec![match divisor.kind {
            ExprKind::Call | ExprKind::Await => say(mark("`{call}()` returned 0, and nothing can be divided by it."), &[("call", &divisor.text)]),
            _ => say(mark("`{name}` is 0 here, and nothing can be divided by it."), &[("name", &divisor.text)]),
        }])
    }

    fn value(&self, m: &str) -> Said {
        if let Some(text) = m.strip_prefix("invalid literal for int() with base 10: ") {
            let inner = quoted(text)?;
            return Some(vec![if inner.trim().is_empty() {
                say(mark("`int()` got an empty text."), &[])
            } else if inner.trim().parse::<f64>().is_ok() {
                say(mark("`int()` takes only whole numbers, and {text} is not one. Use `float()`."), &[("text", text)])
            } else {
                say(mark("`int()` got {text}, which is not a number."), &[("text", text)])
            }]);
        }
        if let Some(text) = m.strip_prefix("could not convert string to float: ") {
            let comma = quoted(text).is_some_and(|t| t.matches(',').count() == 1 && t.replace(',', ".").trim().parse::<f64>().is_ok());
            return Some(vec![if comma {
                say(mark("`float()` got {text}: Python writes decimals with a point, not with a comma."), &[("text", text)])
            } else {
                say(mark("`float()` got {text}, which is not a number."), &[("text", text)])
            }]);
        }
        if let Some((expected, got)) = m.strip_prefix("not enough values to unpack (expected ").and_then(|r| r.trim_end_matches(')').split_once(", got ")) {
            let expected = expected.trim_start_matches("at least ");
            return Some(vec![say(mark("There are {expected} names on the left for only {got} values."), &[("expected", expected), ("got", got)])]);
        }
        let expected = between(m, "too many values to unpack (expected ", ")")?;
        // Python 3.14 adds how many came: "(expected 2, got 3)".
        let expected = expected.split(',').next()?;
        Some(vec![say(mark("There are only {expected} names on the left, and more values than that."), &[("expected", expected)])])
    }

    // --- Text and data ------------------------------------------------------------------

    fn decode(&self, m: &str) -> Said {
        let codec = quoted(m)?;
        // A codec of one byte per character is Python's `charmap`; its real name is its file's.
        let named = self.codec();
        let shown = if codec == "charmap" { named.as_deref()? } else { codec };
        let mut said = vec![say(mark("The data is not text in the encoding `{codec}` it is read with."), &[("codec", shown)])];
        if self.opens_without_encoding() && !codec.starts_with("utf") {
            said.push(say(mark("No encoding is given on this line, so Python takes the system's. Most files are `encoding=\"utf-8\"`."), &[]));
        }
        Some(said)
    }

    fn encode(&self, m: &str) -> Said {
        let codec = quoted(m)?;
        let named = self.codec();
        let shown = if codec == "charmap" { named.as_deref()? } else { codec };
        if m.contains("surrogates not allowed") {
            return None;
        }
        let escaped = between(m, "can't encode character '", "'").and_then(character);
        let mut said = vec![match escaped {
            Some(c) => say(mark("The encoding `{codec}` has no character “{character}”."), &[("codec", shown), ("character", &c.to_string())]),
            None => say(mark("The encoding `{codec}` does not have some of these characters."), &[("codec", shown)]),
        }];
        said.push(if self.ours.is_some_and(|f| f.code.starts_with("print(")) {
            say(mark("The output uses that encoding. Set the environment variable `PYTHONUTF8=1` for the run."), &[])
        } else if self.opens_without_encoding() {
            say(mark("Write the file with `encoding=\"utf-8\"`."), &[])
        } else {
            return Some(said);
        });
        Some(said)
    }

    /// The codec whose table failed: `…/encodings/cp1252.py`.
    fn codec(&self) -> Option<String> {
        let file = self.raised?.file.replace('\\', "/");
        let (folder, name) = file.rsplit_once('/')?;
        folder.ends_with("encodings").then(|| name.trim_end_matches(".py").to_string())
    }

    fn opens_without_encoding(&self) -> bool {
        let (Some(ours), Some(text)) = (self.ours, self.source.as_deref()) else { return false };
        let Some(line) = Failing::new(text, ours.line.saturating_sub(1), &ours.code) else { return false };
        ["open", "read_text", "write_text"].iter().any(|f| line.call_has_keyword(f, "encoding") == Some(false))
    }

    fn json(&self, m: &str) -> Said {
        let what = if m == "Expecting value: line 1 column 1 (char 0)" {
            mark("This is not JSON: it is empty, or begins with something else, such as an HTML page.")
        } else if m.starts_with("Expecting property name enclosed in double quotes") {
            mark("In JSON, names stand in double quotes, and there is no comma after the last one (line {line}, column {column}).")
        } else if m.starts_with("Extra data") {
            mark("The JSON ends, and more text follows (line {line}, column {column}). Files with one JSON value on each line are read line by line.")
        } else if m.starts_with("Unexpected UTF-8 BOM") {
            mark("The text begins with a byte order mark. Read it with `encoding=\"utf-8-sig\"`.")
        } else {
            mark("The JSON is broken (line {line}, column {column}).")
        };
        if !what.contains("{line}") {
            return Some(vec![say(what, &[])]);
        }
        let (line, rest) = m.split_once(": line ")?.1.split_once(" column ")?;
        let column = rest.split(' ').next()?;
        Some(vec![say(what, &[("line", line), ("column", column)])])
    }

    // --- Files and the network ----------------------------------------------------------

    fn not_found(&self, m: &str) -> Said {
        let path = os_path(m)?;
        let shown = path.replace("\\\\", "\\");
        let slashed = shown.replace('\\', "/");
        let relative = !slashed.starts_with('/') && !slashed.contains(':');
        // Raised by a missing program too, whose name is not looked up in the folder.
        if !relative || slashed.is_empty() || self.t.frames.iter().any(|f| name(&f.file) == "subprocess.py") {
            return None;
        }
        let cwd = crate::relativize(self.facts.root, self.facts.cwd);
        let cwd = if cwd.is_empty() { ".".to_string() } else { cwd };
        let mut said = vec![say(mark("There is no `{path}` in the folder the program runs in (`{folder}`)."), &[("path", &shown), ("folder", &cwd)])];
        let wanted = slashed.trim_start_matches("./");
        let mut same = self.facts.files.iter().filter(|f| f.strip_suffix(wanted).is_some_and(|rest| rest.is_empty() || rest.ends_with('/')));
        if let (Some(one), None) = (same.next(), same.next()) {
            said.push(say(mark("The project has it in another place: `{file}`."), &[("file", one)]));
        }
        Some(said)
    }

    fn permission(&self, m: &str) -> Said {
        let path = os_path(m)?.replace("\\\\", "\\");
        if m.contains("[WinError 32]") {
            return Some(vec![say(mark("Another program has `{path}` open."), &[("path", &path)])]);
        }
        let relative = crate::relativize(self.facts.root, &self.facts.cwd.join(&path)).replace('\\', "/");
        let folder = format!("{}/", relative.trim_end_matches('/'));
        if !relative.is_empty() && self.facts.files.iter().any(|f| f.starts_with(&folder)) {
            return Some(vec![say(mark("`{path}` is a folder, and the program opens it as a file."), &[("path", &path)])]);
        }
        Some(vec![say(mark("The system does not let this program use `{path}`: the rights are missing, or another program holds it."), &[("path", &path)])])
    }

    fn connection(&self) -> Said {
        let all = self.t.message.as_str();
        let refused = self.t.class() == "ConnectionRefusedError"
            || all.contains("Connection refused")
            || ["[WinError 10061]", "[Errno 111]", "[Errno 10061]", "WinError 10061"].iter().any(|s| all.contains(s));
        if refused {
            let Some((host, port)) = address(all) else {
                return Some(vec![say(mark("No program accepts connections at that address. Is the server started?"), &[])]);
            };
            let args = [("host", host), ("port", port), ("server", usual(port).unwrap_or_default())];
            return Some(vec![match usual(port) {
                Some(_) => say(mark("No program accepts connections at `{host}:{port}`, the usual port of {server}. Is it started?"), &args),
                None => say(mark("No program accepts connections at `{host}:{port}`. Is the server started?"), &args),
            }]);
        }
        let unknown = ["getaddrinfo failed", "Name or service not known", "nodename nor servname provided", "Temporary failure in name resolution", "NameResolutionError"];
        unknown.iter().any(|s| all.contains(s)).then(|| vec![say(mark("The name of the server was not found: it is misspelled, or there is no network."), &[])])
    }
}

/// Modules that left the standard library.
const REMOVED: &[&str] = &["distutils", "imp", "asynchat", "asyncore", "smtpd", "cgi", "cgitb", "crypt", "imghdr", "telnetlib", "pipes", "audioop", "sndhdr", "nntplib"];

fn name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The path at the end of an OSError: `[Errno 2] No such file or directory: 'a.txt'`.
fn os_path(m: &str) -> Option<&str> {
    let rest = m.split_once("] ")?.1;
    let at = rest.find(": '").or_else(|| rest.find(": \""))?;
    // Two of them (a rename) leave open which one it is.
    (!rest.contains(" -> ")).then(|| quoted(&rest[at + 2..])).flatten()
}

/// `\u2713`, `\xe9` or the character itself.
fn character(text: &str) -> Option<char> {
    let hex = ["\\u", "\\x", "\\U"].iter().find_map(|p| text.strip_prefix(p));
    match hex {
        Some(h) => char::from_u32(u32::from_str_radix(h, 16).ok()?),
        None => text.chars().next(),
    }
}

/// The server a message is about: `host='localhost', port=8000`, `"localhost" (::1), port 5432`,
/// `localhost:6379`, `('localhost', 27017)`.
fn address(all: &str) -> Option<(&str, &str)> {
    let digits = |s: &'_ str| s.bytes().take_while(u8::is_ascii_digit).count();
    let port = |s: &'static str| all.find(s).map(|i| &all[i + s.len()..]).map(|r| &r[..digits(r)]).filter(|p| !p.is_empty());
    let host = |before: &str, end: char| all.find(before).and_then(|i| all[i + before.len()..].split(end).next());
    if let (Some(h), Some(p)) = (host("host='", '\''), port("port=")) {
        return Some((h, p));
    }
    if let (Some(h), Some(p)) = (host("connection to server at \"", '"'), port("port ")) {
        return Some((h, p));
    }
    all.split(|c: char| c.is_whitespace() || matches!(c, ',' | '(' | ')' | '\'' | '"' | '/')).find_map(|word| {
        let (h, p) = word.trim_end_matches(['.', ':']).rsplit_once(':')?;
        let host = !h.is_empty() && h.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')) && h.contains(|c: char| c.is_ascii_alphabetic() || c == '.');
        (host && digits(p) == p.len() && p.parse::<u16>().is_ok_and(|p| p > 0)).then_some((h, p))
    })
}

/// The server that usually listens on a port.
fn usual(port: &str) -> Option<&'static str> {
    Some(match port {
        "5432" => "PostgreSQL",
        "3306" => "MySQL",
        "6379" => "Redis",
        "27017" => "MongoDB",
        "5672" => "RabbitMQ",
        "9092" => "Kafka",
        "9200" => "Elasticsearch",
        "11211" => "Memcached",
        _ => return None,
    })
}

#[cfg(test)]
#[path = "explain_tests.rs"]
mod tests;
