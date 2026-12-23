//! Litebrisk IDE's own inspections of a Python file, on its syntax tree: mistakes that ruff
//! and ty do not report. A wrong warning costs more than a missing one, so each check gives
//! up as soon as something it cannot see could make the code right: a base class that is not
//! found, a decorator it does not know, an attribute set by name.
//!
//! One walk over the tree calls every check; what a check needs beyond its node comes from
//! the nodes around it (`Path`), never from `Node::parent`, which searches from the root.
//! The text of the messages is the caller's.

mod classes;
mod errors;
mod facts;
mod suppress;
mod testing;
mod values;

pub use facts::{Init, ModuleFacts, Modules};
pub use suppress::silenced;

use crate::signature::Edit;
use std::ops::Range;
use std::path::Path as FilePath;
use tree_sitter::{Node, Tree};

/// What is wrong, with the names its message needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// A method without parameters; the name of the one it lacks.
    NoSelf(&'static str),
    /// `x = items.sort()`: the call.
    NoneResult(String),
    /// The base class whose `__init__` is not called, and an attribute only it sets.
    SuperInit { base: String, attribute: String },
    /// An attribute first set outside `__init__`, and the method that sets it.
    OutsideInit { attribute: String, method: String },
    /// Abstract methods the class leaves open.
    Abstract(Vec<String>),
    /// An `except` for `handled` after one for `earlier`, which takes it already.
    ExceptOrder { handled: String, earlier: String },
    /// A list, set or dictionary where only a hashable value fits: its Python type.
    Unhashable(&'static str),
    /// The name both loops use.
    LoopVariable(String),
    /// A flag where a compiled pattern takes a position: `re.I`.
    RegexFlag(String),
    /// A fixture's function used in place of its value.
    Fixture(String),
    /// A name of `parametrize` that is no parameter of the test.
    ParametrizeName(String),
    /// A row of values that does not fit the names.
    ParametrizeRow { names: usize, values: usize },
    /// More `patch` decorators than parameters.
    PatchArguments { patches: usize, parameters: usize },
}

impl Problem {
    /// The name in Settings and in comments that silence it.
    pub fn code(&self) -> &'static str {
        match self {
            Problem::NoSelf(_) => "no-self-parameter",
            Problem::NoneResult(_) => "none-result",
            Problem::SuperInit { .. } => "missing-super-init",
            Problem::OutsideInit { .. } => "attribute-outside-init",
            Problem::Abstract(_) => "abstract-methods",
            Problem::ExceptOrder { .. } => "except-order",
            Problem::Unhashable(_) => "unhashable-item",
            Problem::LoopVariable(_) => "loop-variable-reused",
            Problem::RegexFlag(_) => "misplaced-regex-flag",
            Problem::Fixture(_) => "fixture-not-requested",
            Problem::ParametrizeName(_) | Problem::ParametrizeRow { .. } => "parametrize-names",
            Problem::PatchArguments { .. } => "mock-patch-arguments",
        }
    }
}

/// What a fix does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FixKind {
    AddParameter(String),
    /// The call on a line of its own, and the object where its result was used.
    SplitCall,
    CallSuper,
    /// `self.x = None` in `__init__`.
    Declare(String),
    MoveUp,
    Tuple,
    FrozenSet,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub problem: Problem,
    pub range: Range<usize>,
    /// The row for a comment that silences it.
    pub row: usize,
    pub fix: Option<(FixKind, Vec<Edit>)>,
}

/// The file a check looks at.
pub struct Context<'a> {
    pub file: &'a FilePath,
    /// A file with tests or their fixtures.
    pub tests: bool,
    /// Where base classes from other files come from.
    pub modules: &'a dyn Modules,
    /// What `crate::fixtures::parameters` gives for the `conftest.py` files above it.
    pub fixtures: &'a [String],
}

/// The nodes above one, the root first.
type Path<'t, 'p> = &'p [Node<'t>];

pub(crate) fn src<'a>(n: Node, text: &'a str) -> &'a str {
    text.get(n.byte_range()).unwrap_or("")
}

/// Named children without comments.
pub(crate) fn kids<'t>(n: Node<'t>) -> Vec<Node<'t>> {
    let mut c = n.walk();
    n.named_children(&mut c).filter(|k| k.kind() != "comment").collect()
}

/// Calls `f` for every named node of `root`, parents first, with the nodes above it up to
/// `root`. `f` says whether to go into the node.
pub(crate) fn walk<'t>(root: Node<'t>, f: &mut dyn FnMut(Node<'t>, Path<'t, '_>) -> bool) {
    let mut cursor = root.walk();
    let mut path: Vec<Node> = Vec::new();
    loop {
        let n = cursor.node();
        let go_in = !n.is_named() || f(n, &path);
        if go_in && cursor.goto_first_child() {
            path.push(n);
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
            path.pop();
        }
    }
}

/// Problems of the file, by position.
pub fn check(tree: &Tree, text: &str, cx: &Context) -> Vec<Finding> {
    let root = tree.root_node();
    if cx.file.extension().is_some_and(|e| e == "pyi") || suppress::generated(text) {
        return Vec::new();
    }
    let facts = ModuleFacts::of_tree(root, text);
    let fixtures = if cx.tests { testing::Fixtures::of(tree, text, cx) } else { Default::default() };
    let patterns = values::compiled_patterns(root, text);
    let mut out = Vec::new();
    walk(root, &mut |n, path| {
        // Half-typed code says little.
        if n.has_error() {
            return true;
        }
        match n.kind() {
            "class_definition" => classes::check(n, path, text, &facts, cx, &mut out),
            "function_definition" => testing::check(n, path, text, &fixtures, cx, &mut out),
            "call" => values::check_call(n, path, text, &patterns, &mut out),
            "try_statement" => errors::check(n, text, &facts, &mut out),
            "dictionary" | "set" => values::check_items(n, path, text, &mut out),
            "for_statement" => values::check_loop(n, path, text, &mut out),
            _ => {}
        }
        true
    });
    out.sort_by_key(|f: &Finding| (f.range.start, f.range.end));
    suppress::finish(out, root, text)
}

#[cfg(test)]
mod tests;
