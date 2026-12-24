//! The command line a Python script takes, read from its source: `argparse` parsers, `click`
//! commands and `typer` applications. Nothing is run, so what is put together at run time
//! (arguments added in a loop, options from a decorator of another module) is not known; every
//! such place is listed in [`Program::unread`].

use crate::Lang;
use std::collections::{HashMap, HashSet};
use tree_sitter::{Node, Tree};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Argparse,
    Click,
    Typer,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Text,
    Integer,
    Float,
    Choice(Vec<String>),
    /// It is there or it is not. `off`: the flag that switches it off (`--no-color`).
    Flag { off: Option<String> },
    /// Written once more for one more (`-vvv`).
    Count,
    File,
    Folder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Many {
    One,
    /// Exactly this many values after one flag.
    Exactly(usize),
    /// Any number of values after one flag.
    Several,
    /// The flag once for each value.
    Repeat,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Arg {
    /// `--output`, `-o`; empty for a value that is known by its place.
    pub flags: Vec<String>,
    /// What the program calls it: `output`, `file`.
    pub name: String,
    pub kind: Kind,
    pub many: Many,
    pub required: bool,
    /// What it is when it is not given, as the source writes it.
    pub default: Option<String>,
    pub help: String,
    /// 0-based.
    pub line: usize,
}

impl Arg {
    /// The flag to write: the long one when there is one.
    pub fn flag(&self) -> Option<&str> {
        self.flags.iter().find(|f| f.starts_with("--")).or(self.flags.first()).map(String::as_str)
    }

    /// The name a form shows: `--output` or `file`.
    pub fn label(&self) -> &str {
        self.flag().unwrap_or(&self.name)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Command {
    /// `migrate`, `db migrate`; empty for a program without commands.
    pub name: String,
    pub help: String,
    pub args: Vec<Arg>,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Unread {
    pub line: usize,
    pub what: Missed,
}

/// Why something in the source is not in the form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missed {
    /// The name or the options of an argument are worked out at run time.
    Computed,
    /// A decorator of the project adds options.
    Decorator,
    /// Options of a group inside another one.
    InnerGroup,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub tool: Tool,
    pub about: String,
    /// Given before the command.
    pub common: Vec<Arg>,
    /// At least one; the one without a name stands for running the program without a command.
    pub commands: Vec<Command>,
    pub unread: Vec<Unread>,
}

impl Program {
    pub fn is_empty(&self) -> bool {
        self.common.is_empty() && self.commands.iter().all(|c| c.args.is_empty()) && self.commands.len() <= 1
    }
}

/// The command line of the script `text`, when it is made with one of the three libraries.
pub fn program(text: &str) -> Option<Program> {
    // Most files have none of the words: no need to parse them.
    if !["argparse", "click", "typer"].iter().any(|w| text.contains(w)) {
        return None;
    }
    let tree = crate::parse_full(Lang::Python, text, None)?;
    program_of(&tree, text)
}

pub fn program_of(tree: &Tree, text: &str) -> Option<Program> {
    let r = Reader::new(tree.root_node(), text);
    let found = [r.typer(), r.click(), r.argparse()].into_iter().flatten().find(|p| !p.is_empty());
    found.map(|mut p| {
        p.unread.sort_by_key(|u| u.line);
        p.unread.dedup();
        for a in p.common.iter_mut().chain(p.commands.iter_mut().flat_map(|c| &mut c.args)) {
            // `help="folder with the pictures"` of an argument whose name says nothing
            let first = a.help.split_whitespace().next().unwrap_or_default().to_lowercase();
            if a.kind == Kind::Text && matches!(first.as_str(), "folder" | "directory") {
                a.kind = Kind::Folder;
            }
        }
        p
    })
}

/// Values nested deeper than this are taken as code.
const DEPTH: usize = 8;

#[derive(Clone, Debug, PartialEq)]
enum Val {
    Str(String),
    Num(String),
    Bool(bool),
    None,
    Ellipsis,
    List(Vec<Val>),
    /// Anything else, as written.
    Code(String),
}

impl Val {
    fn str(&self) -> Option<&str> {
        match self {
            Val::Str(s) => Some(s),
            _ => None,
        }
    }

    /// As it would be written on a command line, or as code.
    fn shown(&self) -> Option<String> {
        match self {
            Val::Str(s) | Val::Num(s) | Val::Code(s) => Some(s.clone()),
            Val::Bool(b) => Some(if *b { "True" } else { "False" }.into()),
            Val::None | Val::Ellipsis => None,
            Val::List(v) => Some(v.iter().filter_map(Val::shown).collect::<Vec<_>>().join(" ")).filter(|s| !s.is_empty()),
        }
    }
}

struct Call<'t> {
    /// `argparse.ArgumentParser`
    func: String,
    node: Node<'t>,
    pos: Vec<Node<'t>>,
    named: Vec<(&'t str, Node<'t>)>,
    /// `*args` or `**kwargs` among them.
    splat: bool,
}

impl<'t> Call<'t> {
    fn arg(&self, name: &str) -> Option<Node<'t>> {
        self.named.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
    }
}

struct Func<'t> {
    name: &'t str,
    node: Node<'t>,
    decorators: Vec<Node<'t>>,
}

struct Reader<'t> {
    text: &'t str,
    /// Every call and assignment in the order of the source.
    nodes: Vec<Node<'t>>,
    funcs: Vec<Func<'t>>,
    /// Module-level `NAME = value`.
    constants: HashMap<&'t str, Node<'t>>,
    /// `class Color(Enum)`: the members' names and values.
    enums: HashMap<&'t str, Vec<(String, Val)>>,
    /// Classes made from `ArgumentParser`.
    parsers: HashSet<&'t str>,
    /// Modules named in imports.
    imported: HashSet<&'t str>,
}

/// The part after the last dot.
fn last(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

/// The part before the last dot.
fn owner(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(o, _)| o)
}

/// The text of a Python string literal without `{…}` in it.
fn unquoted(s: &str) -> Option<String> {
    let start = s.find(['"', '\''])?;
    let prefix = s[..start].to_ascii_lowercase();
    if prefix.contains('f') || prefix.contains('t') {
        return None;
    }
    let body = &s[start..];
    let q = if body.starts_with("\"\"\"") || body.starts_with("'''") { 3 } else { 1 };
    let inner = body.get(q..body.len().checked_sub(q)?)?;
    if prefix.contains('r') || !inner.contains('\\') {
        return Some(inner.to_string());
    }
    let mut out = String::with_capacity(inner.len());
    let mut it = inner.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('\n') | None => {}
            Some(c @ ('\\' | '\'' | '"')) => out.push(c),
            Some(c) => {
                out.push('\\');
                out.push(c);
            }
        }
    }
    Some(out)
}

/// One paragraph of a docstring or a help text, on one line.
fn first_paragraph(s: &str) -> String {
    let lines = s.trim().lines().map(str::trim).take_while(|l| !l.is_empty() && *l != "\u{8}");
    lines.collect::<Vec<_>>().join(" ")
}

fn is_folder_name(name: &str) -> bool {
    name.split(['-', '_']).any(|w| matches!(w, "dir" | "dirs" | "directory" | "directories" | "folder" | "folders" | "outdir")) || name.ends_with("dir")
}

fn is_file_name(name: &str) -> bool {
    name.split(['-', '_']).any(|w| matches!(w, "file" | "files" | "path" | "paths" | "filename" | "filepath" | "csv" | "logfile"))
}

/// A text argument whose name says that it is a file or a folder.
fn path_by_name(kind: Kind, name: &str) -> Kind {
    match kind {
        Kind::Text if is_folder_name(name) => Kind::Folder,
        Kind::Text if is_file_name(name) => Kind::File,
        Kind::File if is_folder_name(name) => Kind::Folder,
        k => k,
    }
}

fn kind_of_default(v: &Val) -> Option<Kind> {
    match v {
        Val::Num(n) if n.contains(['.', 'e', 'E']) && !n.starts_with("0x") => Some(Kind::Float),
        Val::Num(_) => Some(Kind::Integer),
        _ => None,
    }
}

impl<'t> Reader<'t> {
    fn new(root: Node<'t>, text: &'t str) -> Self {
        let mut r = Reader {
            text,
            nodes: Vec::new(),
            funcs: Vec::new(),
            constants: HashMap::new(),
            enums: HashMap::new(),
            parsers: HashSet::new(),
            imported: HashSet::new(),
        };
        let mut c = root.walk();
        'all: loop {
            r.visit(c.node());
            if c.goto_first_child() {
                continue;
            }
            loop {
                if c.goto_next_sibling() {
                    break;
                }
                if !c.goto_parent() {
                    break 'all;
                }
            }
        }
        r
    }

    fn visit(&mut self, n: Node<'t>) {
        match n.kind() {
            "call" => self.nodes.push(n),
            "assignment" => {
                self.nodes.push(n);
                let top = n.parent().and_then(|p| p.parent()).is_some_and(|p| p.kind() == "module");
                let left = n.child_by_field_name("left").filter(|l| l.kind() == "identifier");
                if let (true, Some(l), Some(right)) = (top, left, n.child_by_field_name("right")) {
                    self.constants.insert(self.src(l), right);
                }
            }
            "function_definition" => {
                let Some(name) = n.child_by_field_name("name") else { return };
                let mut decorators = Vec::new();
                if let Some(d) = n.parent().filter(|p| p.kind() == "decorated_definition") {
                    let mut c = d.walk();
                    decorators.extend(d.named_children(&mut c).filter(|k| k.kind() == "decorator").filter_map(|k| k.named_child(0)));
                }
                self.funcs.push(Func { name: self.src(name), node: n, decorators });
            }
            "class_definition" => self.class(n),
            "import_statement" | "import_from_statement" => {
                let mut c = n.walk();
                for part in n.named_children(&mut c) {
                    let name = if part.kind() == "aliased_import" { part.child_by_field_name("name") } else { Some(part) };
                    if let Some(name) = name {
                        self.imported.insert(self.src(name).split('.').next().unwrap_or_default());
                    }
                    if n.kind() == "import_from_statement" {
                        break;
                    }
                }
            }
            _ => {}
        }
    }

    fn class(&mut self, n: Node<'t>) {
        let (Some(name), Some(bases), Some(body)) = (n.child_by_field_name("name"), n.child_by_field_name("superclasses"), n.child_by_field_name("body")) else {
            return;
        };
        let name = self.src(name);
        let mut c = bases.walk();
        let bases: Vec<&str> = bases.named_children(&mut c).map(|b| last(self.src(b))).collect();
        if bases.iter().any(|b| *b == "ArgumentParser" || self.parsers.contains(b)) {
            self.parsers.insert(name);
        }
        if !bases.iter().any(|b| b.ends_with("Enum")) {
            return;
        }
        let mut members = Vec::new();
        let mut c = body.walk();
        for s in body.named_children(&mut c).filter(|s| s.kind() == "expression_statement") {
            let Some(a) = s.named_child(0).filter(|a| a.kind() == "assignment") else { continue };
            if let (Some(l), Some(v)) = (a.child_by_field_name("left"), a.child_by_field_name("right")) {
                let (member, mut v) = (self.src(l).to_string(), self.value(v));
                // `StrEnum`: `auto()` is the name in small letters.
                if matches!(&v, Val::Code(c) if c.ends_with("auto()")) && bases.contains(&"StrEnum") {
                    v = Val::Str(member.to_lowercase());
                }
                members.push((member, v));
            }
        }
        self.enums.insert(name, members);
    }

    fn src(&self, n: Node<'t>) -> &'t str {
        self.text.get(n.byte_range()).unwrap_or_default()
    }

    fn call(&self, n: Node<'t>) -> Option<Call<'t>> {
        if n.kind() != "call" {
            return None;
        }
        let func = self.src(n.child_by_field_name("function")?).split_whitespace().collect::<String>();
        let args = n.child_by_field_name("arguments")?;
        let mut out = Call { func, node: n, pos: Vec::new(), named: Vec::new(), splat: false };
        let mut c = args.walk();
        for a in args.named_children(&mut c) {
            match a.kind() {
                "keyword_argument" => {
                    if let (Some(k), Some(v)) = (a.child_by_field_name("name"), a.child_by_field_name("value")) {
                        out.named.push((self.src(k), v));
                    }
                }
                "list_splat" | "dictionary_splat" => out.splat = true,
                "comment" => {}
                _ => out.pos.push(a),
            }
        }
        Some(out)
    }

    fn value(&self, n: Node<'t>) -> Val {
        self.value_in(n, DEPTH)
    }

    fn value_in(&self, n: Node<'t>, depth: usize) -> Val {
        let code = || Val::Code(self.src(n).split_whitespace().collect::<Vec<_>>().join(" "));
        let Some(depth) = depth.checked_sub(1) else { return code() };
        match n.kind() {
            "string" => unquoted(self.src(n)).map_or_else(code, Val::Str),
            "concatenated_string" => {
                let mut c = n.walk();
                let parts: Option<String> = n.named_children(&mut c).filter(|p| p.kind() == "string").map(|p| unquoted(self.src(p))).collect();
                parts.map_or_else(code, Val::Str)
            }
            "integer" | "float" => Val::Num(self.src(n).to_string()),
            "unary_operator" if self.src(n).starts_with('-') => match n.child_by_field_name("argument").map(|a| self.value_in(a, depth)) {
                Some(Val::Num(x)) => Val::Num(format!("-{x}")),
                _ => code(),
            },
            "true" => Val::Bool(true),
            "false" => Val::Bool(false),
            "none" => Val::None,
            "ellipsis" => Val::Ellipsis,
            "parenthesized_expression" => n.named_child(0).map_or_else(code, |i| self.value_in(i, depth)),
            "list" | "tuple" | "set" => {
                let mut c = n.walk();
                Val::List(n.named_children(&mut c).filter(|k| k.kind() != "comment").map(|k| self.value_in(k, depth)).collect())
            }
            "identifier" => match self.constants.get(self.src(n)) {
                Some(v) if v.id() != n.id() => match self.value_in(*v, depth) {
                    // The name says more than the code behind it.
                    Val::Code(_) => code(),
                    v => v,
                },
                _ => code(),
            },
            "attribute" => {
                // `Color.RED`, `Color.RED.value`
                let path = self.src(n);
                let path = path.strip_suffix(".value").unwrap_or(path);
                let member = self.enums.get(owner(path)).and_then(|m| m.iter().find(|(name, _)| name == last(path)));
                member.map_or_else(code, |(_, v)| v.clone())
            }
            "call" => match self.call(n) {
                // `Path("out")`
                Some(c) if last(&c.func) == "Path" && c.pos.len() == 1 => match self.value_in(c.pos[0], depth) {
                    Val::Str(s) => Val::Str(s),
                    _ => code(),
                },
                _ => code(),
            },
            _ => code(),
        }
    }

    /// The values of `choices=`: a list, the keys of a dictionary, an enumeration.
    fn choices(&self, n: Node<'t>) -> Option<Vec<String>> {
        self.choices_in(n, DEPTH)
    }

    fn choices_in(&self, n: Node<'t>, depth: usize) -> Option<Vec<String>> {
        let depth = depth.checked_sub(1)?;
        match n.kind() {
            "list" | "tuple" | "set" => match self.value(n) {
                Val::List(v) => v.into_iter().map(|v| if matches!(v, Val::Code(_)) { None } else { v.shown() }).collect(),
                _ => None,
            },
            "dictionary" => {
                let mut c = n.walk();
                n.named_children(&mut c).filter(|p| p.kind() == "pair").map(|p| p.child_by_field_name("key").and_then(|k| self.value(k).shown())).collect()
            }
            "identifier" => match self.enums.get(self.src(n)) {
                Some(m) => m.iter().map(|(_, v)| v.shown()).collect(),
                None => self.choices_in(*self.constants.get(self.src(n))?, depth),
            },
            "call" => {
                let c = self.call(n)?;
                match (last(&c.func), c.pos.as_slice()) {
                    ("list" | "tuple" | "sorted" | "set", [one]) => self.choices_in(*one, depth),
                    ("keys", []) => self.choices_in(n.child_by_field_name("function")?.child_by_field_name("object")?, depth),
                    ("range", ends) => {
                        let ends: Option<Vec<i64>> = ends.iter().map(|e| self.value(*e).shown()?.parse().ok()).collect();
                        let (a, b, step) = match ends?.as_slice() {
                            [b] => (0, *b, 1),
                            [a, b] => (*a, *b, 1),
                            [a, b, s] if *s > 0 => (*a, *b, *s),
                            _ => return None,
                        };
                        // More are no choice to pick from.
                        (b.checked_sub(a)? / step <= 40).then(|| (a..b).step_by(step as usize).map(|i| i.to_string()).collect())
                    }
                    _ => None,
                }
            }
            // `[c.value for c in Color]`
            "list_comprehension" | "generator_expression" => {
                let mut c = n.walk();
                let clause = n.named_children(&mut c).find(|k| k.kind() == "for_in_clause")?;
                let (var, of) = (self.src(clause.child_by_field_name("left")?), self.src(clause.child_by_field_name("right")?));
                let members = self.enums.get(of)?;
                match self.src(n.child_by_field_name("body")?).strip_prefix(var)? {
                    ".value" => members.iter().map(|(_, v)| v.shown()).collect(),
                    ".name" => Some(members.iter().map(|(n, _)| n.clone()).collect()),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn text_arg(&self, c: &Call<'t>, name: &str) -> Option<String> {
        self.value(c.arg(name)?).str().map(str::to_string)
    }

    fn is_true(&self, c: &Call<'t>, name: &str) -> bool {
        c.arg(name).is_some_and(|n| self.value(n) == Val::Bool(true))
    }

    /// The first paragraph of a function's docstring.
    fn doc(&self, f: Node<'t>) -> String {
        let first = f.child_by_field_name("body").and_then(|b| b.named_child(0)).filter(|s| s.kind() == "expression_statement");
        let s = first.and_then(|s| s.named_child(0)).filter(|s| matches!(s.kind(), "string" | "concatenated_string"));
        s.and_then(|s| self.value(s).str().map(first_paragraph)).unwrap_or_default()
    }

    /// The function around a node.
    fn scope(&self, n: Node<'t>) -> Option<Node<'t>> {
        let mut p = n.parent();
        while let Some(n) = p {
            if n.kind() == "function_definition" {
                return Some(n);
            }
            p = n.parent();
        }
        None
    }

    /// Whether `name()` is called without arguments outside of functions: how a script starts.
    fn started(&self, name: &str) -> bool {
        self.nodes.iter().filter(|n| n.kind() == "call" && self.scope(**n).is_none()).filter_map(|n| self.call(*n)).any(|c| c.func == name)
    }

    // --- argparse -----------------------------------------------------------------------

    fn argparse(&self) -> Option<Program> {
        Argparse::new(self).read()
    }

    // --- click --------------------------------------------------------------------------

    fn click_kind(&self, n: Node<'t>) -> Kind {
        let call = self.call(n);
        let name = call.as_ref().map_or_else(|| self.src(n).to_string(), |c| c.func.clone());
        match last(&name) {
            "int" | "INT" | "IntRange" => Kind::Integer,
            "float" | "FLOAT" | "FloatRange" => Kind::Float,
            "File" => Kind::File,
            "Path" => match &call {
                Some(c) if c.arg("file_okay").is_some_and(|v| self.value(v) == Val::Bool(false)) => Kind::Folder,
                _ => Kind::File,
            },
            "Choice" => call.and_then(|c| self.choices(*c.pos.first()?)).map_or(Kind::Text, Kind::Choice),
            _ => Kind::Text,
        }
    }

    /// `@click.option(…)` or `@click.argument(…)`.
    fn click_arg(&self, c: &Call<'t>, positional: bool) -> Option<Arg> {
        let names: Vec<String> = c.pos.iter().filter_map(|n| self.value(*n).str().map(str::to_string)).collect();
        if names.is_empty() {
            return None;
        }
        let default = c.arg("default").map(|n| self.value(n));
        let (mut flags, mut off) = (Vec::new(), None);
        for n in names.iter().filter(|n| n.starts_with('-') && !positional) {
            let (on, no) = n.split_once('/').map_or((n.as_str(), None), |(a, b)| (a, Some(b)));
            flags.push(on.trim().to_string());
            off = off.or_else(|| no.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()));
        }
        let given = names.iter().find(|n| !n.starts_with('-')).cloned();
        if !positional && flags.is_empty() {
            return None;
        }
        let long = flags.iter().find(|f| f.starts_with("--")).or(flags.first());
        let name = given.or_else(|| long.map(|f| f.trim_start_matches('-').replace('-', "_"))).unwrap_or_default();
        let kind = if self.is_true(c, "is_flag") || off.is_some() || c.arg("flag_value").is_some() {
            Kind::Flag { off }
        } else if self.is_true(c, "count") {
            Kind::Count
        } else {
            let kind = c.arg("type").map(|t| self.click_kind(t)).or_else(|| default.as_ref().and_then(kind_of_default));
            path_by_name(kind.unwrap_or(Kind::Text), &name)
        };
        let nargs = c.arg("nargs").and_then(|n| self.value(n).shown()).and_then(|n| n.parse::<i64>().ok());
        let many = match nargs {
            Some(n) if n < 0 => Many::Several,
            Some(n) if n > 1 => Many::Exactly(n as usize),
            _ if self.is_true(c, "multiple") => Many::Repeat,
            _ => Many::One,
        };
        let default = default.as_ref().and_then(Val::shown);
        // An argument is required unless something says otherwise.
        let required = match c.arg("required").map(|r| self.value(r)) {
            Some(Val::Bool(b)) => b,
            _ => positional && default.is_none() && many != Many::Several,
        };
        let help = self.text_arg(c, "help").map(|h| first_paragraph(&h)).unwrap_or_default();
        Some(Arg { flags, name, kind, many, required, default, help, line: c.node.start_position().row })
    }

    fn click(&self) -> Option<Program> {
        if !self.imported.iter().any(|m| m.ends_with("click")) {
            return None;
        }
        let mut unread = Vec::new();
        let mut found: Vec<Clicked> = Vec::new();
        for f in &self.funcs {
            let mut made = None;
            for d in &f.decorators {
                let call = self.call(*d);
                let path = call.as_ref().map_or_else(|| self.src(*d).to_string(), |c| c.func.clone());
                let group = match last(&path) {
                    "command" => false,
                    "group" => true,
                    _ => continue,
                };
                let parent = found.iter().position(|c| c.group && c.func == owner(&path));
                if parent.is_none() && !(owner(&path).is_empty() || owner(&path).ends_with("click")) {
                    continue;
                }
                let name = call.as_ref().and_then(|c| c.pos.first().and_then(|n| self.value(*n).str().map(str::to_string)).or_else(|| self.text_arg(c, "name")));
                let help = call.as_ref().and_then(|c| self.text_arg(c, "help").or_else(|| self.text_arg(c, "short_help")));
                let alone = call.as_ref().is_some_and(|c| self.is_true(c, "invoke_without_command"));
                made = Some(Clicked {
                    func: f.name,
                    group,
                    parent,
                    alone,
                    command: Command {
                        name: name.unwrap_or_else(|| f.name.to_lowercase().replace('_', "-")),
                        help: help.map(|h| first_paragraph(&h)).filter(|h| !h.is_empty()).unwrap_or_else(|| self.doc(f.node)),
                        args: Vec::new(),
                        line: f.node.start_position().row,
                    },
                });
            }
            let Some(mut made) = made else { continue };
            for d in &f.decorators {
                let Some(c) = self.call(*d) else {
                    self.click_other(self.src(*d), *d, &mut unread);
                    continue;
                };
                let arg = match last(&c.func) {
                    "option" => self.click_arg(&c, false),
                    "argument" => self.click_arg(&c, true),
                    "confirmation_option" => Some(Arg {
                        flags: vec!["--yes".into()],
                        name: "yes".into(),
                        kind: Kind::Flag { off: None },
                        many: Many::One,
                        required: false,
                        default: None,
                        help: String::new(),
                        line: c.node.start_position().row,
                    }),
                    "command" | "group" => continue,
                    _ => {
                        self.click_other(&c.func, *d, &mut unread);
                        continue;
                    }
                };
                match arg {
                    Some(_) if self.is_true(&c, "hidden") => {}
                    Some(a) => made.command.args.push(a),
                    None => unread.push(Unread { line: d.start_position().row, what: Missed::Computed }),
                }
            }
            found.push(made);
        }
        // `cli.add_command(serve, "run")`
        for c in self.nodes.iter().filter_map(|n| self.call(*n)).filter(|c| last(&c.func) == "add_command") {
            let Some(group) = found.iter().position(|f| f.group && f.func == owner(&c.func)) else { continue };
            let member = c.pos.first().map(|n| self.src(*n)).and_then(|n| found.iter().position(|f| f.func == n));
            if let Some(m) = member.filter(|m| *m != group && !within(&found, group, *m)) {
                found[m].parent = Some(group);
                if let Some(name) = c.pos.get(1).copied().or_else(|| c.arg("name")).and_then(|n| self.value(n).str().map(str::to_string)) {
                    found[m].command.name = name;
                }
            }
        }
        let roots = || found.iter().enumerate().filter(|(_, f)| f.parent.is_none());
        let root = roots().find(|(_, f)| self.started(f.func)).or_else(|| roots().find(|(_, f)| f.group)).or_else(|| roots().next())?.0;
        let top = &found[root];
        if !top.group {
            let command = Command { name: String::new(), help: String::new(), ..top.command.clone() };
            return Some(Program { tool: Tool::Click, about: top.command.help.clone(), common: Vec::new(), commands: vec![command], unread });
        }
        let mut commands = Vec::new();
        for (i, f) in found.iter().enumerate().filter(|(i, _)| *i != root) {
            let mut names = vec![f.command.name.as_str()];
            let (mut up, mut steps) = (f.parent, 0);
            while let Some(p) = up.filter(|p| *p != root && steps < found.len()) {
                names.push(&found[p].command.name);
                (up, steps) = (found[p].parent, steps + 1);
            }
            if up != Some(root) || !within(&found, i, root) {
                continue;
            }
            if f.group {
                unread.extend(f.command.args.iter().map(|a| Unread { line: a.line, what: Missed::InnerGroup }));
                if !f.alone {
                    continue;
                }
            }
            names.reverse();
            commands.push(Command { name: names.join(" "), args: if f.group { Vec::new() } else { f.command.args.clone() }, ..f.command.clone() });
        }
        commands.sort_by_key(|c| c.line);
        if top.alone || commands.is_empty() {
            commands.push(Command { line: top.command.line, ..Default::default() });
        }
        Some(Program { tool: Tool::Click, about: top.command.help.clone(), common: top.command.args.clone(), commands, unread })
    }

    /// A decorator that is not click's: one of this file that adds options is worth a note.
    fn click_other(&self, name: &str, at: Node<'t>, unread: &mut Vec<Unread>) {
        let adds = self.funcs.iter().any(|f| f.name == name && self.src(f.node).contains("option("));
        if adds {
            unread.push(Unread { line: at.start_position().row, what: Missed::Decorator });
        }
    }

    // --- typer --------------------------------------------------------------------------

    fn typer(&self) -> Option<Program> {
        if !self.imported.contains("typer") {
            return None;
        }
        let made = |n: &Node<'t>| {
            let c = self.call(n.child_by_field_name("right")?).filter(|c| last(&c.func) == "Typer")?;
            Some((self.src(n.child_by_field_name("left")?), c))
        };
        let apps: Vec<(&str, Call)> = self.nodes.iter().filter(|n| n.kind() == "assignment").filter_map(made).collect();
        let mut unread = Vec::new();
        let run = self.nodes.iter().filter_map(|n| self.call(*n)).find(|c| c.func == "typer.run").and_then(|c| c.pos.first().map(|n| self.src(*n)));
        if let Some(f) = run.and_then(|name| self.funcs.iter().find(|f| f.name == name)) {
            let command = Command { name: String::new(), help: String::new(), args: self.typer_args(f, &mut unread), line: f.node.start_position().row };
            return Some(Program { tool: Tool::Typer, about: self.doc(f.node), common: Vec::new(), commands: vec![command], unread });
        }
        // Which application is a part of which, and under what name.
        let mut parts: HashMap<&str, (&str, String)> = HashMap::new();
        for c in self.nodes.iter().filter_map(|n| self.call(*n)).filter(|c| last(&c.func) == "add_typer") {
            let Some(sub) = c.pos.first().map(|n| self.src(*n)) else { continue };
            let Some((sub, app)) = apps.iter().find(|(n, _)| *n == sub) else {
                unread.push(Unread { line: c.node.start_position().row, what: Missed::Computed });
                continue;
            };
            let Some((parent, _)) = apps.iter().find(|(n, _)| *n == owner(&c.func)).filter(|(n, _)| n != sub) else { continue };
            let name = self.text_arg(&c, "name").or_else(|| self.text_arg(app, "name")).unwrap_or_default();
            parts.insert(sub, (parent, name));
        }
        let roots = || apps.iter().filter(|(n, _)| !parts.contains_key(n));
        let (root, root_call) = roots().find(|(n, _)| self.started(n)).or_else(|| roots().next())?;
        let (mut commands, mut common, mut callback, mut about) = (Vec::new(), Vec::new(), false, String::new());
        let mut alone = self.is_true(root_call, "invoke_without_command");
        for f in &self.funcs {
            for d in &f.decorators {
                let call = self.call(*d);
                let path = call.as_ref().map_or_else(|| self.src(*d).to_string(), |c| c.func.clone());
                let Some((app, _)) = apps.iter().find(|(n, _)| *n == owner(&path)) else { continue };
                // The names on the way to it.
                let (mut names, mut at) = (Vec::new(), *app);
                while let Some((parent, name)) = parts.get(at).filter(|_| names.len() <= apps.len()) {
                    names.push(name.clone());
                    at = parent;
                }
                if at != *root || names.len() > apps.len() {
                    continue;
                }
                match last(&path) {
                    "callback" if names.is_empty() => {
                        callback = true;
                        alone |= call.as_ref().is_some_and(|c| self.is_true(c, "invoke_without_command"));
                        common = self.typer_args(f, &mut unread);
                        about = self.doc(f.node);
                    }
                    "callback" => {
                        let args = self.typer_args(f, &mut unread);
                        unread.extend(args.iter().map(|a| Unread { line: a.line, what: Missed::InnerGroup }));
                    }
                    "command" => {
                        let given = call.as_ref().and_then(|c| c.pos.first().and_then(|n| self.value(*n).str().map(str::to_string)).or_else(|| self.text_arg(c, "name")));
                        names.reverse();
                        names.push(given.unwrap_or_else(|| f.name.to_lowercase().replace('_', "-")));
                        names.retain(|n| !n.is_empty());
                        let help = call.as_ref().and_then(|c| self.text_arg(c, "help")).map(|h| first_paragraph(&h)).unwrap_or_else(|| self.doc(f.node));
                        commands.push(Command { name: names.join(" "), help, args: self.typer_args(f, &mut unread), line: f.node.start_position().row });
                    }
                    _ => {}
                }
            }
        }
        if about.is_empty() {
            about = self.text_arg(root_call, "help").map(|h| first_paragraph(&h)).unwrap_or_default();
        }
        // The only command of an application needs no name.
        if let ([one], false, true) = (commands.as_mut_slice(), callback, parts.is_empty()) {
            one.name.clear();
            if about.is_empty() {
                about = std::mem::take(&mut one.help);
            }
        }
        if alone || commands.is_empty() {
            commands.push(Command::default());
        }
        Some(Program { tool: Tool::Typer, about, common, commands, unread })
    }

    fn typer_args(&self, f: &Func<'t>, unread: &mut Vec<Unread>) -> Vec<Arg> {
        let mut out = Vec::new();
        let Some(params) = f.node.child_by_field_name("parameters") else { return out };
        let mut c = params.walk();
        for p in params.named_children(&mut c) {
            let (name, annotation, value) = match p.kind() {
                "identifier" => (Some(p), None, None),
                "typed_parameter" => (p.named_child(0).filter(|n| n.kind() == "identifier"), p.child_by_field_name("type"), None),
                "default_parameter" | "typed_default_parameter" => {
                    (p.child_by_field_name("name"), p.child_by_field_name("type"), p.child_by_field_name("value"))
                }
                _ => continue,
            };
            let Some(name) = name.map(|n| self.src(n)) else { continue };
            let mut typed = annotation.map(|a| self.typed(a, DEPTH)).unwrap_or_default();
            if typed.context {
                continue;
            }
            // `Annotated[str, typer.Option(…)] = default` or `= typer.Option(default, …)`.
            let old = value.and_then(|v| self.call(v)).filter(|c| matches!(last(&c.func), "Option" | "Argument"));
            let (call, mut default) = match (typed.call.take(), old) {
                (Some(c), _) => (Some((c, 0)), value.map(|v| self.value(v))),
                (None, Some(c)) => {
                    let first = c.pos.first().copied().or_else(|| c.arg("default")).map(|n| self.value(n));
                    (Some((c, 1)), first)
                }
                (None, None) => (None, value.map(|v| self.value(v))),
            };
            if default.is_none() {
                default = call.as_ref().and_then(|(c, _)| c.arg("default")).map(|n| self.value(n));
            }
            let required = default.as_ref().is_none_or(|d| *d == Val::Ellipsis);
            let option = match &call {
                Some((c, _)) => last(&c.func) == "Option",
                None => !required,
            };
            if call.as_ref().is_some_and(|(c, _)| self.is_true(c, "hidden")) {
                continue;
            }
            let (mut flags, mut off) = (Vec::new(), None);
            if let Some((c, skip)) = call.as_ref().filter(|_| option) {
                if c.splat {
                    unread.push(Unread { line: p.start_position().row, what: Missed::Computed });
                }
                for n in c.pos.iter().skip(*skip).filter_map(|n| self.value(*n).str().map(str::to_string)) {
                    let (on, no) = n.split_once('/').map_or((n.as_str(), None), |(a, b)| (a, Some(b)));
                    if !on.trim().is_empty() {
                        flags.push(on.trim().to_string());
                    }
                    off = off.or_else(|| no.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()));
                }
            }
            let flag = typed.kind == Some(Kind::Flag { off: None });
            if option && flags.is_empty() {
                let dashed = name.replace('_', "-");
                off = flag.then(|| format!("--no-{dashed}"));
                flags.push(format!("--{dashed}"));
            }
            let mut kind = typed.kind.or_else(|| default.as_ref().and_then(kind_of_default)).unwrap_or(Kind::Text);
            if flag && option {
                kind = Kind::Flag { off };
            } else if flag {
                kind = Kind::Choice(vec!["true".into(), "false".into()]);
            }
            if let Some((c, _)) = call.as_ref() {
                if self.is_true(c, "count") {
                    kind = Kind::Count;
                }
                if kind == Kind::File && c.arg("file_okay").is_some_and(|v| self.value(v) == Val::Bool(false)) {
                    kind = Kind::Folder;
                }
            }
            let many = match (typed.many, option) {
                (Many::Several, true) => Many::Repeat,
                (m, _) => m,
            };
            let help = call.as_ref().and_then(|(c, _)| self.text_arg(c, "help")).map(|h| first_paragraph(&h)).unwrap_or_default();
            out.push(Arg {
                flags,
                name: name.to_string(),
                kind: path_by_name(kind, name),
                many,
                required,
                default: default.as_ref().and_then(Val::shown),
                help,
                line: p.start_position().row,
            });
        }
        out
    }

    /// What an annotation says about a parameter.
    fn typed(&self, n: Node<'t>, depth: usize) -> Typed<'t> {
        let Some(depth) = depth.checked_sub(1) else { return Typed::default() };
        let plain = |kind| Typed { kind: Some(kind), ..Default::default() };
        match n.kind() {
            "type" => n.named_child(0).map(|i| self.typed(i, depth)).unwrap_or_default(),
            "identifier" | "attribute" => match last(self.src(n)) {
                "int" => plain(Kind::Integer),
                "float" => plain(Kind::Float),
                "bool" => plain(Kind::Flag { off: None }),
                "Path" | "FileText" | "FileTextWrite" | "FileBinaryRead" | "FileBinaryWrite" => plain(Kind::File),
                "str" => plain(Kind::Text),
                "Context" => Typed { context: true, ..Default::default() },
                name => match self.enums.get(name) {
                    Some(m) => plain(Kind::Choice(m.iter().filter_map(|(_, v)| v.shown()).collect())),
                    None => Typed::default(),
                },
            },
            // `X | None`
            "binary_operator" | "union_type" => {
                let mut c = n.walk();
                let first = n.named_children(&mut c).find(|k| k.kind() != "none" && self.src(*k) != "None");
                first.map(|k| self.typed(k, depth)).unwrap_or_default()
            }
            "generic_type" | "subscript" => {
                let mut c = n.walk();
                let mut parts = Vec::new();
                for k in n.named_children(&mut c) {
                    if k.kind() == "type_parameter" {
                        let mut c = k.walk();
                        parts.extend(k.named_children(&mut c));
                    } else {
                        parts.push(k);
                    }
                }
                let Some((outer, inner)) = parts.split_first() else { return Typed::default() };
                let first = inner.first().map(|i| self.typed(*i, depth)).unwrap_or_default();
                match last(self.src(*outer)) {
                    "Annotated" => {
                        let bare = |n: &Node<'t>| if n.kind() == "type" { n.named_child(0) } else { Some(*n) };
                        let call = inner.iter().skip(1).filter_map(bare).filter_map(|k| self.call(k)).find(|c| matches!(last(&c.func), "Option" | "Argument"));
                        Typed { call, ..first }
                    }
                    "Optional" => first,
                    "Union" => inner.iter().find(|i| self.src(**i) != "None").map(|i| self.typed(*i, depth)).unwrap_or_default(),
                    "list" | "List" | "Sequence" | "Iterable" | "set" | "Set" => Typed { many: Many::Several, ..first },
                    "tuple" | "Tuple" => Typed { many: Many::Exactly(inner.len().max(1)), ..first },
                    "Literal" => {
                        let bare = |n: &Node<'t>| if n.kind() == "type" { n.named_child(0) } else { Some(*n) };
                        plain(Kind::Choice(inner.iter().filter_map(bare).filter_map(|i| self.value(i).shown()).collect()))
                    }
                    _ => Typed::default(),
                }
            }
            _ => Typed::default(),
        }
    }
}

struct Typed<'t> {
    kind: Option<Kind>,
    many: Many,
    context: bool,
    /// `typer.Option(…)` in an `Annotated[…]`.
    call: Option<Call<'t>>,
}

impl Default for Typed<'_> {
    fn default() -> Self {
        Typed { kind: None, many: Many::One, context: false, call: None }
    }
}

struct Clicked<'t> {
    func: &'t str,
    group: bool,
    parent: Option<usize>,
    /// A group that also runs without a command.
    alone: bool,
    command: Command,
}

/// Whether `outer` is `i` or a group around it.
fn within(all: &[Clicked], mut i: usize, outer: usize) -> bool {
    for _ in 0..=all.len() {
        if i == outer {
            return true;
        }
        match all[i].parent {
            Some(p) => i = p,
            None => return false,
        }
    }
    false
}

/// What a name stands for in a file with argparse.
#[derive(Clone, Copy, Debug)]
enum Handle {
    /// A parser or an argument group of it; in a group where one of the arguments is required.
    Parser(usize),
    /// `add_subparsers()` of this parser.
    Commands(usize),
}

#[derive(Default)]
struct Parser {
    name: String,
    about: String,
    /// The parser it is a command of.
    parent: Option<usize>,
    args: Vec<Arg>,
    line: usize,
    /// It has commands, and one of them has to be given.
    command_required: bool,
    parsed: bool,
    parents: Vec<usize>,
}

struct Argparse<'r, 't> {
    r: &'r Reader<'t>,
    parsers: Vec<Parser>,
    /// By the function (its node) and the name in it.
    names: HashMap<(Option<usize>, String), Handle>,
    /// What a call made, by its node.
    made: HashMap<usize, Handle>,
    /// Arguments added to a parameter of a function: who calls it is known at the end.
    later: Vec<(Arg, Node<'t>, usize)>,
    unread: Vec<Unread>,
}

impl<'r, 't> Argparse<'r, 't> {
    fn new(r: &'r Reader<'t>) -> Self {
        Argparse { r, parsers: Vec::new(), names: HashMap::new(), made: HashMap::new(), later: Vec::new(), unread: Vec::new() }
    }

    fn scope_id(&self, n: Node<'t>) -> Option<usize> {
        self.r.scope(n).map(|s| s.id())
    }

    fn handle(&mut self, n: Node<'t>) -> Option<Handle> {
        if n.kind() == "call" {
            return self.make(n);
        }
        let name = self.r.src(n);
        // Attributes of `self` are the same in every method.
        let scope = if name.contains('.') { None } else { self.scope_id(n) };
        let own = self.names.get(&(scope, name.to_string())).copied();
        own.or_else(|| {
            let parameter = self.r.scope(n).is_some_and(|f| self.parameter(f, name).is_some());
            if parameter { None } else { self.names.get(&(None, name.to_string())).copied() }
        })
    }

    /// The place of the parameter `name` of a function.
    fn parameter(&self, f: Node<'t>, name: &str) -> Option<usize> {
        let params = f.child_by_field_name("parameters")?;
        let mut c = params.walk();
        let names: Vec<&str> = params
            .named_children(&mut c)
            .map(|p| if p.kind() == "identifier" { p } else { p.child_by_field_name("name").or_else(|| p.named_child(0)).unwrap_or(p) })
            .map(|n| self.r.src(n))
            .collect();
        names.iter().position(|n| *n == name)
    }

    /// The parser, group or set of commands a call makes.
    fn make(&mut self, n: Node<'t>) -> Option<Handle> {
        if let Some(h) = self.made.get(&n.id()) {
            return Some(*h);
        }
        let c = self.r.call(n)?;
        let line = n.start_position().row;
        let on = |s: &mut Self| s.handle(n.child_by_field_name("function")?.child_by_field_name("object")?);
        let h = match last(&c.func) {
            name if name == "ArgumentParser" || self.r.parsers.contains(name) => {
                let about = self.r.text_arg(&c, "description").map(|d| first_paragraph(&d)).unwrap_or_default();
                let parents = self.parents(&c);
                self.parsers.push(Parser { about, line, parents, ..Default::default() });
                Handle::Parser(self.parsers.len() - 1)
            }
            "add_argument_group" | "add_mutually_exclusive_group" => match on(self)? {
                Handle::Parser(p) => Handle::Parser(p),
                Handle::Commands(_) => return None,
            },
            "add_subparsers" => match on(self)? {
                Handle::Parser(p) => {
                    self.parsers[p].command_required = self.r.is_true(&c, "required");
                    Handle::Commands(p)
                }
                Handle::Commands(_) => return None,
            },
            "add_parser" => {
                let Handle::Commands(parent) = on(self)? else { return None };
                let Some(name) = c.pos.first().and_then(|n| self.r.value(*n).str().map(str::to_string)) else {
                    self.unread.push(Unread { line, what: Missed::Computed });
                    return None;
                };
                let about = self.r.text_arg(&c, "help").or_else(|| self.r.text_arg(&c, "description")).map(|d| first_paragraph(&d)).unwrap_or_default();
                let parents = self.parents(&c);
                self.parsers.push(Parser { name, about, parent: Some(parent), line, parents, ..Default::default() });
                Handle::Parser(self.parsers.len() - 1)
            }
            _ => return None,
        };
        self.made.insert(n.id(), h);
        Some(h)
    }

    fn parents(&mut self, c: &Call<'t>) -> Vec<usize> {
        let Some(list) = c.arg("parents").filter(|l| matches!(l.kind(), "list" | "tuple")) else { return Vec::new() };
        let mut w = list.walk();
        let nodes: Vec<Node> = list.named_children(&mut w).collect();
        nodes.into_iter().filter_map(|n| if let Some(Handle::Parser(p)) = self.handle(n) { Some(p) } else { None }).collect()
    }

    fn argument(&self, c: &Call<'t>) -> Option<Option<Arg>> {
        let r = self.r;
        let names: Option<Vec<String>> = c.pos.iter().map(|n| r.value(*n).str().map(str::to_string)).collect();
        let names = names.filter(|n| !n.is_empty() && !c.splat)?;
        let flags: Vec<String> = names.iter().filter(|n| n.starts_with('-')).cloned().collect();
        let long = flags.iter().find(|f| f.starts_with("--")).or(flags.first());
        let name = match long {
            Some(f) => r.text_arg(c, "dest").unwrap_or_else(|| f.trim_start_matches('-').replace('-', "_")),
            None => names[0].clone(),
        };
        let default = c.arg("default").map(|n| r.value(n));
        let action = c.arg("action").map(|a| r.value(a)).and_then(|v| v.shown()).unwrap_or_default();
        let flag = |off| Kind::Flag { off };
        let mut many = match c.arg("nargs").map(|n| r.value(n)) {
            Some(Val::Str(s)) if s == "?" => Many::One,
            Some(Val::Str(_) | Val::Code(_)) => Many::Several,
            Some(Val::Num(n)) => n.parse().map_or(Many::One, Many::Exactly),
            _ => Many::One,
        };
        let optional = matches!(c.arg("nargs").map(|n| r.value(n)), Some(Val::Str(s)) if s != "+");
        let kind = match last(&action) {
            "help" | "version" => return Some(None),
            "store_true" | "store_false" | "store_const" | "append_const" => flag(None),
            "BooleanOptionalAction" => flag(long.map(|f| format!("--no-{}", f.trim_start_matches('-')))),
            "count" => Kind::Count,
            a => {
                if matches!(a, "append" | "extend") && many == Many::One {
                    many = Many::Repeat;
                }
                let choices = c.arg("choices").and_then(|n| r.choices(n));
                let ty = c.arg("type");
                let of_type = ty.map(|t| match last(r.call(t).map_or_else(|| r.src(t).to_string(), |c| c.func).as_str()) {
                    "int" => Kind::Integer,
                    "float" => Kind::Float,
                    "Path" | "FileType" => Kind::File,
                    name => match r.enums.get(name) {
                        Some(m) => Kind::Choice(m.iter().filter_map(|(_, v)| v.shown()).collect()),
                        None => Kind::Text,
                    },
                });
                // Without a type the value stays text whatever the default is.
                path_by_name(choices.map(Kind::Choice).or(of_type).unwrap_or(Kind::Text), &name)
            }
        };
        let required = if flags.is_empty() { !optional } else { r.is_true(c, "required") };
        let default = default.as_ref().and_then(Val::shown).filter(|d| !matches!(kind, Kind::Flag { .. }) || d == "True");
        let help = match r.text_arg(c, "help") {
            Some(h) => first_paragraph(&h).replace("%(default)s", default.as_deref().unwrap_or("None")).replace("%%", "%"),
            None if c.arg("help").is_some_and(|h| r.src(h).ends_with("SUPPRESS")) => return Some(None),
            None => String::new(),
        };
        Some(Some(Arg { flags, name, kind, many, required, default, help, line: c.node.start_position().row }))
    }

    fn read(mut self) -> Option<Program> {
        if !self.r.imported.contains("argparse") {
            return None;
        }
        for n in &self.r.nodes {
            if n.kind() == "assignment" {
                let (Some(left), Some(right)) = (n.child_by_field_name("left"), n.child_by_field_name("right")) else { continue };
                if let Some(h) = self.make(right) {
                    let name = self.r.src(left).to_string();
                    let scope = if name.contains('.') { None } else { self.scope_id(*n) };
                    self.names.insert((scope, name), h);
                }
                continue;
            }
            let Some(c) = self.r.call(*n) else { continue };
            let object = n.child_by_field_name("function").and_then(|f| f.child_by_field_name("object"));
            match (last(&c.func), object) {
                ("add_argument", Some(on)) => {
                    let line = n.start_position().row;
                    let arg = match self.argument(&c) {
                        Some(Some(a)) => a,
                        Some(None) => continue,
                        None => {
                            self.unread.push(Unread { line, what: Missed::Computed });
                            continue;
                        }
                    };
                    match self.handle(on) {
                        Some(Handle::Parser(p)) => self.parsers[p].args.push(arg),
                        Some(Handle::Commands(_)) => {}
                        None => match self.r.scope(*n).and_then(|f| Some((f, self.parameter(f, self.r.src(on))?))) {
                            Some((f, i)) => self.later.push((arg, f, i)),
                            None => self.unread.push(Unread { line, what: Missed::Computed }),
                        },
                    }
                }
                ("parse_args" | "parse_known_args" | "parse_intermixed_args", Some(on)) => {
                    if let Some(Handle::Parser(p)) = self.handle(on) {
                        self.parsers[p].parsed = true;
                    }
                }
                _ => {
                    self.make(*n);
                }
            }
        }
        self.add_later();
        self.program()
    }

    /// `def add_common(p): p.add_argument(…)`: the arguments go to every parser it is given.
    fn add_later(&mut self) {
        for (arg, f, i) in std::mem::take(&mut self.later) {
            let name = f.child_by_field_name("name").map(|n| self.r.src(n)).unwrap_or_default();
            let param = {
                let params = f.child_by_field_name("parameters");
                params.and_then(|p| p.named_child(i)).map(|p| self.r.src(p).split([':', '=']).next().unwrap_or_default().trim())
            };
            let calls: Vec<Call> = self.r.nodes.iter().filter_map(|n| self.r.call(*n)).filter(|c| last(&c.func) == name).collect();
            let mut given = false;
            for c in calls {
                // `self.add(p)`: the first parameter is `self`.
                let shift = usize::from(c.func.contains('.') && self.parameter(f, "self") == Some(0));
                let node = i.checked_sub(shift).and_then(|i| c.pos.get(i).copied()).or_else(|| c.arg(param?));
                if let Some(Handle::Parser(p)) = node.and_then(|n| self.handle(n)) {
                    self.parsers[p].args.push(arg.clone());
                    given = true;
                }
            }
            if !given {
                self.unread.push(Unread { line: arg.line, what: Missed::Computed });
            }
        }
    }

    fn args_of(&self, p: usize) -> Vec<Arg> {
        let parser = &self.parsers[p];
        let mut out: Vec<Arg> = parser.parents.iter().filter(|q| **q != p).flat_map(|q| self.parsers[*q].args.iter().cloned()).collect();
        out.extend(parser.args.iter().cloned());
        out
    }

    fn program(self) -> Option<Program> {
        let used = |i: usize| self.parsers.iter().any(|p| p.parents.contains(&i));
        let roots: Vec<usize> = (0..self.parsers.len()).filter(|i| self.parsers[*i].parent.is_none() && !used(*i)).collect();
        let root = roots.iter().copied().find(|i| self.parsers[*i].parsed).or_else(|| roots.iter().copied().max_by_key(|i| self.parsers[*i].args.len()))?;
        let top = &self.parsers[root];
        let mut commands = Vec::new();
        let mut unread = self.unread.clone();
        for i in 0..self.parsers.len() {
            let (mut names, mut at) = (Vec::new(), i);
            while let Some(p) = self.parsers[at].parent.filter(|_| names.len() < self.parsers.len()) {
                names.push(self.parsers[at].name.as_str());
                at = p;
            }
            if at != root || i == root {
                continue;
            }
            // A command with commands of its own.
            if self.parsers.iter().any(|p| p.parent == Some(i)) {
                unread.extend(self.parsers[i].args.iter().map(|a| Unread { line: a.line, what: Missed::InnerGroup }));
                continue;
            }
            names.reverse();
            commands.push(Command { name: names.join(" "), help: self.parsers[i].about.clone(), args: self.args_of(i), line: self.parsers[i].line });
        }
        let common = self.args_of(root);
        if commands.is_empty() {
            let command = Command { args: common, line: top.line, ..Default::default() };
            return Some(Program { tool: Tool::Argparse, about: top.about.clone(), common: Vec::new(), commands: vec![command], unread });
        }
        if !top.command_required {
            commands.push(Command { line: top.line, ..Default::default() });
        }
        Some(Program { tool: Tool::Argparse, about: top.about.clone(), common, commands, unread })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(args: &[Arg]) -> Vec<&str> {
        args.iter().map(Arg::label).collect()
    }

    fn by<'a>(args: &'a [Arg], label: &str) -> &'a Arg {
        args.iter().find(|a| a.label() == label).unwrap_or_else(|| panic!("no {label} in {:?}", labels(args)))
    }

    const ARGPARSE: &str = r#"
import argparse
from pathlib import Path
from enum import Enum

LEVELS = ("debug", "info", "error")
MODELS = {"small": 1, "big": 2}
PORT = 8000

class Color(Enum):
    RED = "red"
    BLUE = "blue"

def main():
    parser = argparse.ArgumentParser(
        description="Resizes pictures. "
                    "Keeps the originals.")
    parser.add_argument("source", type=Path, help="picture to read")
    parser.add_argument("-o", "--output-dir", default=Path("out"), help="where to write (default: %(default)s)")
    parser.add_argument("--port", type=int, default=PORT)
    parser.add_argument("--scale", type=float, required=True)
    parser.add_argument("--level", choices=LEVELS, default="info")
    parser.add_argument("--model", choices=sorted(MODELS))
    parser.add_argument("--color", type=Color, choices=[c.value for c in Color])
    parser.add_argument("--retries", choices=range(1, 4), type=int)
    parser.add_argument("-v", "--verbose", action="count", default=0)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--dry-run", action="store_true")
    group.add_argument("--cache", action=argparse.BooleanOptionalAction, default=True)
    parser.add_argument("--tag", action="append")
    parser.add_argument("--size", nargs=2, type=int, metavar=("W", "H"))
    parser.add_argument("extra", nargs="*")
    parser.add_argument("--version", action="version", version="1")
    parser.add_argument("--secret", help=argparse.SUPPRESS)
    for n in ("a", "b"):
        parser.add_argument(f"--{n}")
    args = parser.parse_args()
"#;

    #[test]
    fn a_folder_by_its_help() {
        let text = "import argparse\np = argparse.ArgumentParser()\np.add_argument('source', help='Folder with the pictures')\np.add_argument('mode', help='how the folder is read')\np.parse_args()\n";
        let kinds: Vec<Kind> = program(text).unwrap().commands[0].args.iter().map(|a| a.kind.clone()).collect();
        assert_eq!(kinds, [Kind::Folder, Kind::Text]);
    }

    #[test]
    fn argparse_arguments() {
        let p = program(ARGPARSE).unwrap();
        assert_eq!((p.tool, p.about.as_str()), (Tool::Argparse, "Resizes pictures. Keeps the originals."));
        let [c] = p.commands.as_slice() else { panic!("{:?}", p.commands) };
        let a = &c.args;
        assert_eq!(
            labels(a),
            ["source", "--output-dir", "--port", "--scale", "--level", "--model", "--color", "--retries", "--verbose", "--dry-run", "--cache", "--tag", "--size", "extra"]
        );
        assert!(by(a, "source").required && by(a, "source").kind == Kind::File);
        let out = by(a, "--output-dir");
        assert_eq!((&out.kind, out.default.as_deref(), out.help.as_str()), (&Kind::Folder, Some("out"), "where to write (default: out)"));
        assert_eq!((&by(a, "--port").kind, by(a, "--port").default.as_deref()), (&Kind::Integer, Some("8000")));
        assert!(by(a, "--scale").required);
        assert_eq!(by(a, "--level").kind, Kind::Choice(vec!["debug".into(), "info".into(), "error".into()]));
        assert_eq!(by(a, "--model").kind, Kind::Choice(vec!["small".into(), "big".into()]));
        assert_eq!(by(a, "--color").kind, Kind::Choice(vec!["red".into(), "blue".into()]));
        assert_eq!(by(a, "--retries").kind, Kind::Choice(vec!["1".into(), "2".into(), "3".into()]));
        assert_eq!(by(a, "--verbose").kind, Kind::Count);
        assert_eq!(by(a, "--dry-run").kind, Kind::Flag { off: None });
        assert_eq!(by(a, "--cache").kind, Kind::Flag { off: Some("--no-cache".into()) });
        assert_eq!(by(a, "--tag").many, Many::Repeat);
        assert_eq!(by(a, "--size").many, Many::Exactly(2));
        assert!(!by(a, "extra").required && by(a, "extra").many == Many::Several);
        // The loop's argument has no name yet.
        assert_eq!(p.unread.len(), 1);
    }

    #[test]
    fn argparse_commands_and_shared_arguments() {
        let src = r#"
import argparse
def common(p, required=False):
    p.add_argument("--db", required=True)
def build():
    shared = argparse.ArgumentParser(add_help=False)
    shared.add_argument("--json", action="store_true")
    top = argparse.ArgumentParser(description="Tool")
    top.add_argument("--config")
    sub = top.add_subparsers(dest="cmd", required=True)
    up = sub.add_parser("up", help="apply", parents=[shared])
    up.add_argument("revision")
    common(up)
    down = sub.add_parser("down")
    common(down)
    sub.add_parser("status").add_argument("--short", action="store_true")
    return top
args = build().parse_args()
"#;
        let p = program(src).unwrap();
        assert_eq!(labels(&p.common), ["--config"]);
        let shown: Vec<(&str, Vec<&str>)> = p.commands.iter().map(|c| (c.name.as_str(), labels(&c.args))).collect();
        assert_eq!(shown, [("up", vec!["--json", "revision", "--db"]), ("down", vec!["--db"]), ("status", vec!["--short"])]);
        assert_eq!(p.commands[0].help, "apply");
        assert!(p.unread.is_empty(), "{:?}", p.unread);
    }

    #[test]
    fn click_group_with_options() {
        let src = r#"
import click

@click.group()
@click.option("--config", type=click.Path(exists=True), help="Settings file.")
def cli(config):
    """Works with the shop.

    More text."""

@cli.command()
@click.argument("name")
@click.argument("files", nargs=-1, type=click.File("rb"))
@click.option("--count", "-c", default=1, show_default=True, help="How many.")
@click.option("--shout/--no-shout", default=False)
@click.option("--out", "target", type=click.Path(file_okay=False), required=True)
@click.option("--level", type=click.Choice(["low", "high"], case_sensitive=False), multiple=True)
@click.option("-v", "--verbose", count=True)
@click.option("--old", hidden=True)
def add_item(name, **kw):
    """Adds an item."""

@cli.group()
def db():
    pass

@db.command("init")
def init_db():
    pass

@click.command()
def serve():
    pass

cli.add_command(serve, name="run")

if __name__ == "__main__":
    cli()
"#;
        let p = program(src).unwrap();
        assert_eq!((p.tool, p.about.as_str()), (Tool::Click, "Works with the shop."));
        assert_eq!(labels(&p.common), ["--config"]);
        assert_eq!(p.commands.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["add-item", "db init", "run"]);
        let a = &p.commands[0].args;
        assert_eq!(labels(a), ["name", "files", "--count", "--shout", "--out", "--level", "--verbose"]);
        assert!(by(a, "name").required && !by(a, "files").required);
        assert_eq!((&by(a, "files").kind, by(a, "files").many), (&Kind::File, Many::Several));
        assert_eq!(by(a, "--count").kind, Kind::Integer);
        assert_eq!(by(a, "--shout").kind, Kind::Flag { off: Some("--no-shout".into()) });
        assert_eq!((&by(a, "--out").kind, by(a, "--out").name.as_str()), (&Kind::Folder, "target"));
        assert_eq!(by(a, "--level").many, Many::Repeat);
    }

    #[test]
    fn typer_parameters() {
        let src = r#"
from enum import Enum
from pathlib import Path
from typing import Annotated, List, Optional
import typer

class Size(str, Enum):
    small = "small"
    big = "big"

app = typer.Typer(help="Pictures")

@app.command()
def convert(
    ctx: typer.Context,
    source: Annotated[Path, typer.Argument(help="Picture to read", exists=True)],
    count: int = 3,
    size: Size = Size.small,
    force: bool = False,
    quiet: Annotated[bool, typer.Option("--quiet", "-q")] = False,
    tags: Optional[List[str]] = typer.Option(None, "--tag", help="Tags"),
    token: str = typer.Option(...),
    title: str | None = None,
):
    """Converts one picture."""

if __name__ == "__main__":
    app()
"#;
        let p = program(src).unwrap();
        let [c] = p.commands.as_slice() else { panic!("{:?}", p.commands) };
        assert_eq!((p.tool, c.name.as_str(), p.about.as_str()), (Tool::Typer, "", "Pictures"));
        let a = &c.args;
        assert_eq!(labels(a), ["source", "--count", "--size", "--force", "--quiet", "--tag", "--token", "--title"]);
        assert_eq!((&by(a, "source").kind, by(a, "source").required, by(a, "source").help.as_str()), (&Kind::File, true, "Picture to read"));
        assert_eq!((&by(a, "--count").kind, by(a, "--count").default.as_deref()), (&Kind::Integer, Some("3")));
        assert_eq!((&by(a, "--size").kind, by(a, "--size").default.as_deref()), (&Kind::Choice(vec!["small".into(), "big".into()]), Some("small")));
        assert_eq!(by(a, "--force").kind, Kind::Flag { off: Some("--no-force".into()) });
        assert_eq!(by(a, "--quiet").kind, Kind::Flag { off: None });
        assert_eq!((by(a, "--tag").many, by(a, "--tag").required), (Many::Repeat, false));
        assert!(by(a, "--token").required && !by(a, "--title").required);
    }

    #[test]
    fn typer_applications_in_one_another() {
        let src = "import typer\napp = typer.Typer()\nusers = typer.Typer()\napp.add_typer(users, name='users')\n@app.callback()\ndef main(verbose: bool = False):\n    '''Shop'''\n@users.command('new')\ndef create(name: str):\n    pass\n@app.command()\ndef serve():\n    pass\n";
        let p = program(src).unwrap();
        assert_eq!((p.about.as_str(), labels(&p.common)), ("Shop", vec!["--verbose"]));
        assert_eq!(p.commands.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["users new", "serve"]);
        let p = program("import typer\ndef main(name: str, n: int = 2):\n    print(name)\ntyper.run(main)\n").unwrap();
        assert_eq!(labels(&p.commands[0].args), ["name", "--n"]);
    }

    #[test]
    fn files_without_a_command_line() {
        assert_eq!(program("print('argparse')\n"), None);
        assert_eq!(program("import argparse\n"), None);
        assert_eq!(program("import click\nclick.echo('x')\n"), None);
        assert_eq!(program(""), None);
        // Broken while it is typed: what is there is read.
        let p = program("import argparse\np = argparse.ArgumentParser()\np.add_argument('--имя', help='é')\np.add_argument(\n").unwrap();
        assert_eq!(labels(&p.commands[0].args), ["--имя"]);
        // Endless definitions.
        let _ = program("import argparse\nA = B\nB = A\np = argparse.ArgumentParser()\np.add_argument('x', default=A, choices=B)\n");
        let deep = format!("import argparse\np = argparse.ArgumentParser()\np.add_argument('x', default={}1{})\n", "[".repeat(5000), "]".repeat(5000));
        let _ = program(&deep);
    }
}
