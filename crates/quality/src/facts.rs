//! What one Python file defines, imports and mentions, read from its syntax tree in one
//! pass. The project-wide checks of this crate work on these facts instead of the trees:
//! they are small, and a file is parsed once.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// Longer strings are data, not names somebody looks up.
const MAX_STRING: usize = 2000;

/// No enclosing definition: the module itself.
pub const MODULE: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Function,
    Method,
    Class,
    /// A module-level name that is assigned.
    Variable,
    /// A name assigned in a class body.
    Attribute,
    /// Any other statement of the module (`app.include_router(api)`); it has no name.
    Statement,
    /// The block under `if __name__ == "__main__":`.
    Main,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub name: String,
    pub typed: bool,
    /// `*args`, `**kwargs`.
    pub star: bool,
    /// Where the default value is, in bytes.
    pub default: Option<Range<usize>>,
    /// The end of the name, where an annotation goes.
    pub end: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Decorator {
    /// Without its arguments: `app.route`.
    pub name: String,
    pub args: String,
}

#[derive(Clone, Debug)]
pub struct Def {
    pub name: String,
    pub kind: Kind,
    /// The definition around it, by index; [`MODULE`] at the top.
    pub parent: u32,
    /// The line of the name (0-based) and its column in characters.
    pub line: usize,
    pub col: usize,
    /// Bytes, with the decorators.
    pub range: Range<usize>,
    /// The last line (0-based).
    pub end_line: usize,
    pub decorators: Vec<Decorator>,
    /// Base classes as written.
    pub bases: Vec<String>,
    pub params: Vec<Param>,
    /// A return annotation is there.
    pub returns: bool,
    /// A hash of the code without comments, docstrings and layout.
    pub code: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Import {
    /// Leading dots of a relative import.
    pub level: usize,
    pub module: String,
    /// `from module import name`; `*` for all.
    pub name: Option<String>,
    /// The name it is known by in the file (`a` for `import a.b`).
    pub bound: String,
    pub line: usize,
    /// The whole statement, in bytes.
    pub range: Range<usize>,
    pub owner: u32,
    /// In a `try`, or under an `if` (`TYPE_CHECKING`, a version check).
    pub guarded: bool,
    /// Under `if TYPE_CHECKING:`: only type checkers read it.
    pub typing: bool,
    /// Several names in one statement.
    pub shared: bool,
}

/// A name that is read somewhere, once per definition that reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Use {
    pub name: u32,
    pub owner: u32,
    /// `x.name` rather than `name`.
    pub attr: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub names: Vec<Box<str>>,
    ids: HashMap<Box<str>, u32>,
    pub defs: Vec<Def>,
    pub imports: Vec<Import>,
    pub uses: Vec<Use>,
    /// Strings that are one name or a dotted path, with the definition they are in.
    pub strings: Vec<(String, u32)>,
    /// Every word of the strings, docstrings left out.
    pub words: HashSet<Box<str>>,
    /// Beginnings of names put together at run time (`f"handle_{x}"`, `"visit_" + x`).
    pub prefixes: HashSet<String>,
    /// `__all__`, when the file has one.
    pub exports: Option<Vec<String>>,
    /// Imports a module whose name is only known at run time.
    pub dynamic_import: bool,
    /// Reads names from `globals()`, `locals()` or `vars()`.
    pub namespace: bool,
    /// The syntax tree has errors: the facts may lack something.
    pub broken: bool,
}

impl Facts {
    pub fn read(text: &str) -> Option<Facts> {
        let tree = syntax::parse_full(syntax::Lang::Python, text, None)?;
        Some(Self::of(&tree, text))
    }

    pub fn of(tree: &Tree, text: &str) -> Facts {
        let mut r = Reader::new(text);
        r.facts.broken = tree.root_node().has_error();
        let mut c = tree.walk();
        'all: loop {
            if r.enter(c.node(), c.field_name()) && c.goto_first_child() {
                continue;
            }
            loop {
                r.leave(c.node());
                if c.goto_next_sibling() {
                    break;
                }
                if !c.goto_parent() {
                    break 'all;
                }
            }
        }
        let mut f = r.facts;
        let mut seen = HashSet::new();
        f.uses.retain(|u| seen.insert(*u));
        f
    }

    pub fn id(&self, name: &str) -> Option<u32> {
        self.ids.get(name).copied()
    }

    pub fn name(&self, id: u32) -> &str {
        &self.names[id as usize]
    }

    fn intern(&mut self, s: &str) -> u32 {
        if let Some(&i) = self.ids.get(s) {
            return i;
        }
        let i = self.names.len() as u32;
        self.names.push(s.into());
        self.ids.insert(s.into(), i);
        i
    }

    /// `Class.method` of a definition.
    pub fn qualified(&self, def: usize) -> String {
        let mut parts = vec![self.defs[def].name.as_str()];
        let mut p = self.defs[def].parent;
        while p != MODULE {
            parts.push(&self.defs[p as usize].name);
            p = self.defs[p as usize].parent;
        }
        parts.reverse();
        parts.join(".")
    }

    /// The module-level definition around `owner`, itself included.
    pub fn top(&self, mut owner: u32) -> u32 {
        while owner != MODULE && self.defs[owner as usize].parent != MODULE {
            owner = self.defs[owner as usize].parent;
        }
        owner
    }

    /// Whether `inner` is `outer` or inside it.
    pub fn within(&self, mut inner: u32, outer: u32) -> bool {
        while inner != MODULE {
            if inner == outer {
                return true;
            }
            inner = self.defs[inner as usize].parent;
        }
        false
    }
}

/// `a.b.c` or `a`: names only.
pub fn is_dotted(s: &str) -> bool {
    !s.is_empty() && s.split('.').all(syntax::classes::is_identifier)
}

/// A decorated definition being read: its decorators come before it.
struct Decorated {
    start: usize,
    decorators: Vec<Decorator>,
    /// `facts.uses` and `facts.strings` when it began.
    uses: usize,
    strings: usize,
}

/// A function's or class's names that live only inside it.
struct Scope {
    node: usize,
    def: u32,
    class: bool,
    /// `facts.uses` when the scope began.
    uses: usize,
    bound: HashSet<u32>,
    global: HashSet<u32>,
}

struct Reader<'a> {
    text: &'a str,
    facts: Facts,
    /// Kind and field of every node around the current one.
    path: Vec<(&'static str, Option<&'static str>)>,
    scopes: Vec<Scope>,
    /// Statements at module or class level that own their uses: node id, definition.
    statements: Vec<(usize, u32)>,
    /// Names are being bound (`true`) or read again (`false`) from this depth on.
    binding: Vec<(usize, bool)>,
    /// The depth of the innermost `try` or `if` around a statement.
    guards: Vec<usize>,
    /// The depth of the `if TYPE_CHECKING:` a statement is in.
    typing: Option<usize>,
    decorated: Vec<Decorated>,
    /// Definitions whose code is being hashed.
    hashes: Vec<(usize, u32, u64)>,
}

fn mix(h: u64, b: &[u8]) -> u64 {
    b.iter().fold(h ^ 0x9e37_79b9, |h, &b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

const HASH: u64 = 0xcbf2_9ce4_8422_2325;

impl<'a> Reader<'a> {
    fn new(text: &'a str) -> Self {
        Reader {
            text,
            facts: Facts::default(),
            path: Vec::new(),
            scopes: Vec::new(),
            statements: Vec::new(),
            binding: Vec::new(),
            guards: Vec::new(),
            typing: None,
            decorated: Vec::new(),
            hashes: Vec::new(),
        }
    }

    fn src(&self, n: Node) -> &'a str {
        self.text.get(n.byte_range()).unwrap_or("")
    }

    fn col(&self, n: Node) -> usize {
        let at = n.start_byte();
        self.text.get(at - n.start_position().column..at).map_or(0, |s| s.chars().count())
    }

    /// The definition that owns what is read here.
    fn owner(&self) -> u32 {
        match (self.scopes.last(), self.statements.last()) {
            (Some(s), _) => s.def,
            (None, Some(s)) => s.1,
            _ => MODULE,
        }
    }

    fn in_function(&self) -> bool {
        self.scopes.last().is_some_and(|s| !s.class)
    }

    fn binds(&self) -> bool {
        self.binding.last().is_some_and(|b| b.1)
    }

    fn bind(&mut self, name: &str) {
        if self.scopes.iter().all(|s| s.class) {
            return;
        }
        let id = self.facts.intern(name);
        if let Some(s) = self.scopes.iter_mut().rev().find(|s| !s.class) {
            s.bound.insert(id);
        }
    }

    fn read(&mut self, name: &str, attr: bool) {
        let u = Use { name: self.facts.intern(name), owner: self.owner(), attr };
        self.facts.uses.push(u);
    }

    fn define(&mut self, name: &str, kind: Kind, at: Node, whole: Node) -> u32 {
        let i = self.facts.defs.len() as u32;
        self.facts.defs.push(Def {
            name: name.to_string(),
            kind,
            parent: self.scopes.last().map_or(MODULE, |s| s.def),
            line: at.start_position().row,
            col: self.col(at),
            range: whole.byte_range(),
            end_line: whole.end_position().row,
            decorators: Vec::new(),
            bases: Vec::new(),
            params: Vec::new(),
            returns: false,
            code: 0,
        });
        i
    }

    /// Whether to go into the node.
    fn enter(&mut self, n: Node, field: Option<&'static str>) -> bool {
        let kind = n.kind();
        let depth = self.path.len();
        let go = self.visit(n, kind, field, depth);
        self.path.push((kind, field));
        let leaf = n.child_count() == 0 || !go;
        // Comments and docstrings change nothing.
        if leaf && !matches!(kind, "comment" | "expression_statement") {
            let s = self.src(n).as_bytes();
            for h in &mut self.hashes {
                h.2 = mix(h.2, s);
            }
        } else if kind == "block" {
            for h in &mut self.hashes {
                h.2 = mix(h.2, b"{");
            }
        }
        go
    }

    fn leave(&mut self, n: Node) {
        self.path.pop();
        let depth = self.path.len();
        if n.kind() == "block" {
            for h in &mut self.hashes {
                h.2 = mix(h.2, b"}");
            }
        }
        while self.binding.last().is_some_and(|b| b.0 >= depth) {
            self.binding.pop();
        }
        while self.guards.last().is_some_and(|&g| g >= depth) {
            self.guards.pop();
        }
        self.typing = self.typing.filter(|&d| d < depth);
        while self.hashes.last().is_some_and(|h| h.0 == n.id()) {
            if let Some((_, def, h)) = self.hashes.pop() {
                self.facts.defs[def as usize].code = h;
            }
        }
        if self.statements.last().is_some_and(|s| s.0 == n.id()) {
            self.statements.pop();
        }
        if self.scopes.last().is_some_and(|s| s.node == n.id()) {
            if let Some(s) = self.scopes.pop().filter(|s| !s.class) {
                // What a function binds itself says nothing about names outside it.
                let mine = self.facts.uses.split_off(s.uses);
                self.facts.uses.extend(mine.into_iter().filter(|u| u.attr || !s.bound.contains(&u.name) || s.global.contains(&u.name)));
            }
        }
        if n.kind() == "decorated_definition" {
            self.decorated.pop();
        }
    }

    fn visit(&mut self, n: Node, kind: &'static str, field: Option<&'static str>, depth: usize) -> bool {
        let parent = self.path.last().map_or("", |p| p.0);
        match kind {
            "comment" => return false,
            "decorated_definition" => self.decorated.push(Decorated { start: n.start_byte(), decorators: Vec::new(), uses: self.facts.uses.len(), strings: self.facts.strings.len() }),
            "decorator" => {
                if let Some(e) = n.named_child(0) {
                    let (name, args) = match e.kind() {
                        "call" => (e.child_by_field_name("function").map_or("", |f| self.src(f)), e.child_by_field_name("arguments").map_or("", |a| self.src(a))),
                        _ => (self.src(e), ""),
                    };
                    let d = Decorator { name: name.to_string(), args: args.to_string() };
                    if let Some(all) = self.decorated.last_mut() {
                        all.decorators.push(d);
                    }
                }
            }
            "function_definition" | "class_definition" => return self.definition(n, kind == "class_definition"),
            "import_statement" | "import_from_statement" => {
                self.import(n, kind == "import_from_statement");
                return false;
            }
            "future_import_statement" => return false,
            "try_statement" => self.guards.push(depth),
            "if_statement" => {
                self.guards.push(depth);
                let condition = n.child_by_field_name("condition").map_or("", |c| self.src(c));
                if self.typing.is_none() && (condition == "TYPE_CHECKING" || condition.ends_with(".TYPE_CHECKING") && !condition.contains(' ')) {
                    self.typing = Some(depth);
                }
                if self.scopes.is_empty() && self.statements.is_empty() && self.is_main(n) {
                    let i = self.define("", Kind::Main, n, n);
                    self.statements.push((n.id(), i));
                }
            }
            // What runs when nobody checks types.
            "else_clause" | "elif_clause" if self.typing.is_some_and(|d| d + 1 == depth) => self.typing = None,
            "expression_statement" => {
                let only = n.named_child(0);
                if n.named_child_count() == 1 && only.is_some_and(|c| c.kind() == "string") {
                    // A docstring, or a string used as a comment.
                    return false;
                }
                self.statement(n, only);
            }
            "delete_statement" | "assert_statement" | "raise_statement" | "type_alias_statement" => self.statement(n, None),
            "global_statement" | "nonlocal_statement" => {
                for k in n.named_children(&mut n.walk()).filter(|k| k.kind() == "identifier") {
                    let id = self.facts.intern(self.src(k));
                    if let Some(s) = self.scopes.last_mut() {
                        s.global.insert(id);
                    }
                }
                return false;
            }
            "attribute" | "subscript" | "call" if self.binds() => self.binding.push((depth, false)),
            "call" => self.call(n),
            "string" => {
                self.string(n);
                // Only the replacement fields of an f-string hold code.
                return n.named_children(&mut n.walk()).any(|c| c.kind() == "interpolation");
            }
            "binary_operator" => {
                if let Some(l) = n.child_by_field_name("left").filter(|l| l.kind() == "string") {
                    let s = string_text(l, self.text).unwrap_or_default();
                    let head = s.split('%').next().unwrap_or("");
                    self.prefix(head);
                }
            }
            "as_pattern_target" => self.binding.push((depth, true)),
            "lambda_parameters" => self.binding.push((depth, true)),
            "identifier" => self.identifier(n, field, parent),
            _ => {}
        }
        // `a, b = …` binds names; `a.b = …` and `a[i] = …` read them.
        if matches!((parent, field), ("assignment" | "augmented_assignment" | "for_statement" | "for_in_clause", Some("left"))) && kind != "identifier" {
            self.binding.push((depth, !matches!(kind, "attribute" | "subscript")));
        }
        true
    }

    fn identifier(&mut self, n: Node, field: Option<&'static str>, parent: &str) {
        let s = self.src(n);
        match (parent, field) {
            ("keyword_argument" | "function_definition" | "class_definition", Some("name")) => {}
            ("attribute", Some("attribute")) => self.read(s, true),
            ("assignment" | "augmented_assignment" | "for_statement" | "for_in_clause", Some("left")) | ("named_expression", Some("name")) => self.bind(s),
            _ if self.binds() => self.bind(s),
            _ => self.read(s, false),
        }
    }

    /// An `if` of the module that checks `__name__`.
    fn is_main(&self, n: Node) -> bool {
        n.child_by_field_name("condition").is_some_and(|c| {
            let s = self.src(c);
            s.contains("__name__") && s.contains("__main__")
        })
    }

    /// A simple statement outside functions owns its uses, so a change can be followed
    /// through it.
    fn statement(&mut self, n: Node, inner: Option<Node>) {
        let in_class = self.scopes.last().is_some_and(|s| s.class) && self.scopes.iter().all(|s| s.class);
        if !self.statements.is_empty() || !(self.scopes.is_empty() || in_class) {
            return;
        }
        let kind = if in_class { Kind::Attribute } else { Kind::Variable };
        let mut names = Vec::new();
        let mut at = inner.filter(|i| i.kind() == "assignment" || i.kind() == "augmented_assignment");
        let plain = at.is_some_and(|a| a.kind() == "assignment");
        while let Some(a) = at {
            if let Some(l) = a.child_by_field_name("left") {
                targets(l, &mut names);
            }
            // a = b = value
            at = a.child_by_field_name("right").filter(|r| r.kind() == "assignment");
        }
        if let Some(a) = inner.filter(|_| names.iter().any(|t| self.src(*t) == "__all__")) {
            self.exports(a);
        }
        if let Some(c) = inner.filter(|i| i.kind() == "call" && self.src(*i).starts_with("__all__.")) {
            self.exports(c);
        }
        let first = self.facts.defs.len() as u32;
        if plain {
            for t in names {
                let s = self.src(t);
                self.define(s, kind, t, n);
            }
        }
        if self.facts.defs.len() as u32 == first {
            if in_class {
                return;
            }
            self.define("", Kind::Statement, n, n);
        }
        for i in first..self.facts.defs.len() as u32 {
            self.hashes.push((n.id(), i, HASH));
        }
        // A class keeps owning what its body reads.
        if !in_class {
            self.statements.push((n.id(), first));
        }
    }

    fn exports(&mut self, n: Node) {
        let mut out = self.facts.exports.take().unwrap_or_default();
        let mut stack = vec![n];
        while let Some(n) = stack.pop() {
            if n.kind() == "string" {
                out.extend(string_text(n, self.text));
                continue;
            }
            stack.extend(n.named_children(&mut n.walk()));
        }
        self.facts.exports = Some(out);
    }

    fn definition(&mut self, n: Node, class: bool) -> bool {
        let Some(name) = n.child_by_field_name("name") else { return true };
        let text = self.src(name);
        let in_class = self.scopes.last().is_some_and(|s| s.class);
        if self.in_function() {
            self.bind(text);
        }
        let kind = match (class, in_class) {
            (true, _) => Kind::Class,
            (false, true) => Kind::Method,
            (false, false) => Kind::Function,
        };
        let i = self.define(text, kind, name, n);
        let mut hash = HASH;
        if self.path.last().is_some_and(|p| p.0 == "decorated_definition") {
            if let Some(d) = self.decorated.last() {
                for d in &d.decorators {
                    hash = mix(mix(hash, d.name.as_bytes()), d.args.as_bytes());
                }
                // The decorators were read before the definition began: they are part of it.
                for u in &mut self.facts.uses[d.uses..] {
                    u.owner = i;
                }
                for s in &mut self.facts.strings[d.strings..] {
                    s.1 = i;
                }
                let def = &mut self.facts.defs[i as usize];
                (def.range.start, def.decorators) = (d.start, d.decorators.clone());
            }
        }
        let params: Vec<Param> = match n.child_by_field_name("parameters") {
            Some(list) => list.named_children(&mut list.walk()).filter_map(|p| self.param(p)).collect(),
            None => Vec::new(),
        };
        let bases = n.child_by_field_name("superclasses").map(|l| {
            let mut c = l.walk();
            l.named_children(&mut c).filter(|b| b.kind() != "comment").map(|b| self.src(b).to_string()).collect()
        });
        // The names of a class body are not seen from its methods.
        let bound = params.iter().filter(|_| !class).map(|p| self.facts.intern(&p.name)).collect();
        let d = &mut self.facts.defs[i as usize];
        d.returns = n.child_by_field_name("return_type").is_some();
        d.bases = bases.unwrap_or_default();
        d.params = params;
        self.hashes.push((n.id(), i, hash));
        self.scopes.push(Scope { node: n.id(), def: i, class, uses: self.facts.uses.len(), bound, global: HashSet::new() });
        true
    }

    fn param(&self, p: Node) -> Option<Param> {
        let (mut at, typed) = match p.kind() {
            "identifier" | "list_splat_pattern" | "dictionary_splat_pattern" => (p, false),
            "typed_parameter" => (p.named_child(0)?, true),
            "default_parameter" => (p.child_by_field_name("name")?, false),
            "typed_default_parameter" => (p.child_by_field_name("name")?, true),
            _ => return None,
        };
        let star = at.kind() != "identifier";
        if star {
            at = at.named_child(0)?;
        }
        let default = p.child_by_field_name("value").map(|v| v.byte_range());
        Some(Param { name: self.src(at).to_string(), typed, star, default, end: at.end_byte() })
    }

    fn import(&mut self, n: Node, from: bool) {
        let owner = self.owner();
        let guarded = !self.guards.is_empty();
        let (mut level, mut module) = (0, String::new());
        let source = n.child_by_field_name("module_name");
        if let Some(m) = source {
            let s = self.src(m);
            level = s.chars().take_while(|c| *c == '.').count();
            module = s[level..].trim().to_string();
        }
        let mut found = Vec::new();
        for k in n.children(&mut n.walk()) {
            if source.is_some_and(|m| m.id() == k.id()) {
                continue;
            }
            let (name, alias) = match k.kind() {
                "dotted_name" => (self.src(k), None),
                "aliased_import" => match k.child_by_field_name("name") {
                    Some(name) => (self.src(name), k.child_by_field_name("alias").map(|a| self.src(a))),
                    None => continue,
                },
                "wildcard_import" => ("*", None),
                _ => continue,
            };
            found.push((name, alias, k.start_position().row));
        }
        let shared = found.len() > 1;
        for (name, alias, line) in found {
            let bound = alias.unwrap_or(if from { name } else { name.split('.').next().unwrap_or(name) });
            self.bind(bound);
            self.facts.imports.push(Import {
                level,
                module: if from { module.clone() } else { name.to_string() },
                name: from.then(|| name.to_string()),
                bound: bound.to_string(),
                line,
                range: n.byte_range(),
                owner,
                guarded,
                typing: self.typing.is_some(),
                shared,
            });
        }
    }

    fn call(&mut self, n: Node) {
        let Some(f) = n.child_by_field_name("function").map(|f| self.src(f)) else { return };
        match f.rsplit('.').next().unwrap_or(f) {
            "import_module" | "__import__" => {
                let first = n.child_by_field_name("arguments").and_then(|a| a.named_child(0));
                if !first.is_some_and(|a| string_text(a, self.text).is_some()) {
                    self.facts.dynamic_import = true;
                }
            }
            "globals" | "locals" | "vars" => self.facts.namespace = true,
            _ => {}
        }
    }

    fn string(&mut self, n: Node) {
        let mut c = n.walk();
        let parts: Vec<Node> = n.named_children(&mut c).filter(|k| matches!(k.kind(), "string_content" | "interpolation")).collect();
        if let [a, b, ..] = parts[..] {
            if a.kind() == "string_content" && b.kind() == "interpolation" {
                self.prefix(self.src(a));
            }
        }
        for p in parts.iter().filter(|p| p.kind() == "string_content" && p.byte_range().len() <= MAX_STRING) {
            for w in self.src(*p).split(|c: char| c != '_' && !c.is_alphanumeric()).filter(|w| w.len() > 1) {
                if !self.facts.words.contains(w) {
                    self.facts.words.insert(w.into());
                }
            }
        }
        if let Some(s) = string_text(n, self.text).filter(|s| s.len() <= 200 && is_dotted(s)) {
            let owner = self.owner();
            self.facts.strings.push((s, owner));
        }
    }

    fn prefix(&mut self, s: &str) {
        if s.len() >= 3 && s.chars().all(|c| c == '_' || c == '.' || c.is_alphanumeric()) {
            self.facts.prefixes.insert(s.to_string());
        }
    }
}

/// The text of a string without replacement fields.
fn string_text(n: Node, text: &str) -> Option<String> {
    if n.kind() != "string" {
        return None;
    }
    let mut out = String::new();
    for k in n.named_children(&mut n.walk()) {
        match k.kind() {
            "string_content" => out.push_str(text.get(k.byte_range())?),
            "interpolation" => return None,
            _ => {}
        }
    }
    Some(out)
}

/// The names an assignment's left side binds.
fn targets<'t>(n: Node<'t>, out: &mut Vec<Node<'t>>) {
    match n.kind() {
        "identifier" => out.push(n),
        "pattern_list" | "tuple_pattern" | "list_pattern" | "list_splat_pattern" => {
            for k in n.named_children(&mut n.walk()) {
                targets(k, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Facts {
        Facts::read(text).unwrap()
    }

    fn used(f: &Facts) -> Vec<String> {
        let owner = |o: u32| if o == MODULE { String::new() } else { f.qualified(o as usize) };
        f.uses.iter().map(|u| format!("{}>{}{}", owner(u.owner), if u.attr { "." } else { "" }, f.name(u.name))).collect()
    }

    #[test]
    fn definitions_and_what_they_read() {
        let f = read(
            r#"
import os.path as p
from . import a, b as c
from ..x.y import *
X, Y = make(1), 2

@app.route('/x')
async def view(req, *, n: int = LIMIT, **kw) -> str:
    local = req.go(X)
    return local

class C(Base, metaclass=M):
    size = 3
    def m(self):
        global X
        X = self.size
        return [i for i in Y]

app.include(view)
if __name__ == '__main__':
    view(1)
"#,
        );
        let defs: Vec<_> = f.defs.iter().enumerate().map(|(i, d)| (f.qualified(i), d.kind)).collect();
        let want = [
            ("X", Kind::Variable),
            ("Y", Kind::Variable),
            ("view", Kind::Function),
            ("C", Kind::Class),
            ("C.size", Kind::Attribute),
            ("C.m", Kind::Method),
            ("", Kind::Statement),
            ("", Kind::Main),
        ];
        assert_eq!(defs, want.map(|(n, k)| (n.to_string(), k)));
        let imports: Vec<_> = f.imports.iter().map(|i| (i.level, i.module.as_str(), i.name.as_deref(), i.bound.as_str())).collect();
        assert_eq!(imports, [(0, "os.path", None, "p"), (1, "", Some("a"), "a"), (1, "", Some("b"), "c"), (2, "x.y", Some("*"), "*")]);
        assert!(f.imports[1].shared && !f.imports[0].shared);
        let view = &f.defs[2];
        assert_eq!(view.decorators, [Decorator { name: "app.route".into(), args: "('/x')".into() }]);
        assert!(view.returns);
        let params: Vec<_> = view.params.iter().map(|p| (p.name.as_str(), p.typed, p.star, p.default.is_some())).collect();
        assert_eq!(params, [("req", false, false, false), ("n", true, false, true), ("kw", false, true, false)]);
        let u = used(&f);
        for want in ["X>make", "view>app", "view>.route", "view>X", "view>LIMIT", "view>.go", "C>Base", "C>M", "C.m>.size", "C.m>Y", ">app", ">view"] {
            assert!(u.iter().any(|x| x == want), "{want} in {u:?}");
        }
        for no in ["view>local", "view>req", "C.m>i", "C.m>self", "C.m>X", "view>view", "C>C"] {
            assert!(!u.iter().any(|x| x == no), "{no} in {u:?}");
        }
    }

    #[test]
    fn strings_and_names_made_at_run_time() {
        let f = read(
            r#"'''doc words'''
__all__ = ['one']
__all__ += ['two']
x = getattr(o, f'handle_{k}')
y = 'visit_' + k
z = 'on_%s' % k
patch('pkg.mod.func')
import importlib
importlib.import_module(k)
q = 'select total from t'
"#,
        );
        assert_eq!(f.exports, Some(vec!["one".into(), "two".into()]));
        let mut p: Vec<_> = f.prefixes.iter().cloned().collect();
        p.sort();
        assert_eq!(p, ["handle_", "on_", "visit_"]);
        assert!(f.strings.iter().any(|s| s.0 == "pkg.mod.func"));
        assert!(f.words.contains("total") && !f.words.contains("doc"));
        assert!(f.dynamic_import);
        assert!(!read("import importlib\nimportlib.import_module('a.b')\n").dynamic_import);
    }

    #[test]
    fn code_is_compared_without_comments_and_layout() {
        let code = |t: &str| read(t).defs[0].code;
        let a = code("def f(a):\n    '''doc'''\n    if a:\n        b()\n        c()\n");
        assert_eq!(a, code("def f( a ):\r\n    # why\r\n    if a:  # x\r\n        b()\r\n        c()\r\n"));
        assert_ne!(a, code("def f(a):\n    if a:\n        b()\n    c()\n"), "a statement moved out of the block");
        assert_ne!(code("x = 'a'\n"), code("x = 'b'\n"));
        assert_ne!(code("@a\ndef f(): pass\n"), code("@b\ndef f(): pass\n"));
    }

    #[test]
    fn broken_and_odd_input() {
        assert!(read("").defs.is_empty());
        assert!(read("def f(:\n  x\n").broken);
        let f = read("def привет(имя):\n    return имя\n\nя = привет('😀')\n");
        assert_eq!((f.defs[0].name.as_str(), f.defs[1].name.as_str(), f.defs[1].line), ("привет", "я", 3));
        // Deep nesting does not use the thread's stack.
        read(&format!("x = {}1{}\n", "(".repeat(5000), ")".repeat(5000)));
        read(&("x = 1".to_string() + &" + a".repeat(20000)));
    }
}
