//! What a line of Python that raised an exception says about it: the object whose attribute
//! was missing, the subscript that failed, where a name got its value, whether a function
//! can end without `return`. Every answer is `None` unless the source leaves no doubt.

use crate::{parse_full, Lang};
use tree_sitter::{Node, Tree};

pub struct Failing<'a> {
    text: &'a str,
    tree: Tree,
    /// 0-based.
    line: usize,
}

/// An expression on the line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expr {
    pub text: String,
    pub kind: ExprKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExprKind {
    Name,
    /// `text` is what is called, without the arguments.
    Call,
    /// `await call()`: `text` as for a call.
    Await,
    Other,
}

/// How a function can end with `None`. The line of its `def`, 0-based.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoValue {
    /// It returns nothing anywhere.
    Never(usize),
    /// It returns values, but not on every way through it.
    Sometimes(usize),
}

const FUNCTION: &str = "function_definition";
/// Longer expressions are not repeated in a sentence.
const MAX_EXPR: usize = 60;
/// Functions that do not come back.
const EXITS: &[&str] = &["exit", "quit", "sys.exit", "os._exit", "os.abort", "pytest.fail", "pytest.skip", "self.fail", "self.skipTest"];

impl<'a> Failing<'a> {
    /// `code`: the line as the traceback shows it. `None` when the file has another line there
    /// now, or does not parse around it.
    pub fn new(text: &'a str, line: usize, code: &str) -> Option<Self> {
        let now = text.lines().nth(line)?.trim();
        if now.is_empty() || now != code.trim() {
            return None;
        }
        let tree = parse_full(Lang::Python, text, None)?;
        let f = Failing { text, tree, line };
        // `raise KeyError(names[0])` is not about `names[0]`.
        let mut n = f.at_line();
        while let Some(at) = n {
            if at.kind() == "raise_statement" {
                return None;
            }
            n = at.parent();
        }
        f.root().is_some_and(|n| !n.has_error()).then_some(f)
    }

    fn src(&self, n: Node) -> &'a str {
        self.text.get(n.byte_range()).unwrap_or("")
    }

    /// The function around the line, else the statement at the top of the module.
    fn root(&self) -> Option<Node<'_>> {
        let mut n = self.at_line()?;
        let mut top = n;
        while let Some(p) = n.parent() {
            if n.kind() == FUNCTION {
                return Some(n);
            }
            top = n;
            n = p;
        }
        Some(top)
    }

    fn at_line(&self) -> Option<Node<'_>> {
        let start: usize = self.text.split_inclusive('\n').take(self.line).map(str::len).sum();
        let line = self.text[start..].lines().next()?;
        let first = start + (line.len() - line.trim_start().len());
        self.tree.root_node().descendant_for_byte_range(first, first + 1)
    }

    /// Every node that starts on the line and matches; `None` unless there is exactly one.
    fn only(&self, is: impl Fn(Node) -> bool) -> Option<Node<'_>> {
        let mut found = None;
        let mut stack = vec![self.tree.root_node()];
        while let Some(n) = stack.pop() {
            if n.start_position().row > self.line || n.end_position().row < self.line {
                continue;
            }
            if is(n) && self.row_of(n) == self.line && found.replace(n).is_some() {
                return None;
            }
            let mut w = n.walk();
            stack.extend(n.children(&mut w));
        }
        found
    }

    /// The line a traceback gives for `n`: a chain over several lines fails at its last part.
    fn row_of(&self, n: Node) -> usize {
        let part = n.child_by_field_name("attribute").or_else(|| n.child_by_field_name("subscript")).unwrap_or(n);
        part.start_position().row
    }

    fn expr(&self, n: Node) -> Option<Expr> {
        let call = |n: Node| n.child_by_field_name("function").map(|f| self.src(f));
        let (text, kind) = match n.kind() {
            "parenthesized_expression" => return self.expr(n.named_child(0)?),
            "identifier" => (self.src(n), ExprKind::Name),
            "call" => (call(n)?, ExprKind::Call),
            "await" => match n.named_child(0).filter(|c| c.kind() == "call") {
                Some(c) => (call(c)?, ExprKind::Await),
                None => (self.src(n), ExprKind::Other),
            },
            _ => (self.src(n), ExprKind::Other),
        };
        (text.len() <= MAX_EXPR && !text.contains('\n')).then(|| Expr { text: text.to_string(), kind })
    }

    /// What `.attribute` is read from.
    pub fn owner_of(&self, attribute: &str) -> Option<Expr> {
        let n = self.only(|n| n.kind() == "attribute" && n.child_by_field_name("attribute").is_some_and(|a| self.src(a) == attribute))?;
        self.expr(n.child_by_field_name("object")?)
    }

    /// The only subscript of the line: the object and the index.
    pub fn subscript(&self) -> Option<(Expr, String)> {
        let n = self.only(|n| n.kind() == "subscript")?;
        let index = self.src(n.child_by_field_name("subscript")?);
        Some((self.expr(n.child_by_field_name("value")?)?, index.to_string()))
    }

    /// Both sides of the only `operator` of the line.
    pub fn operands(&self, operator: &str) -> Option<(Expr, Expr)> {
        let augmented = operator.ends_with('=');
        let kind = if augmented { "augmented_assignment" } else { "binary_operator" };
        let n = self.only(|n| n.kind() == kind && n.child_by_field_name("operator").is_some_and(|o| self.src(o) == operator))?;
        Some((self.expr(n.child_by_field_name("left")?)?, self.expr(n.child_by_field_name("right")?)?))
    }

    /// What the line goes over: `for x in …:`, or what it takes apart: `a, b = …`.
    pub fn iterated(&self) -> Option<Expr> {
        let loops = |n: Node| matches!(n.kind(), "for_statement" | "for_in_clause");
        let taken_apart = |n: Node| n.kind() == "assignment" && n.child_by_field_name("left").is_some_and(|l| matches!(l.kind(), "pattern_list" | "tuple_pattern" | "list_pattern"));
        let n = self.only(|n| loops(n) || taken_apart(n))?;
        self.expr(n.child_by_field_name("right")?)
    }

    /// What the only call of the line calls.
    pub fn called(&self) -> Option<Expr> {
        self.expr(self.only(|n| n.kind() == "call")?.child_by_field_name("function")?)
    }

    /// The only call of something named `name` or `….name` on the line: has it an argument `keyword`?
    pub fn call_has_keyword(&self, name: &str, keyword: &str) -> Option<bool> {
        let named = |f: Node| self.src(f) == name || f.kind() == "attribute" && f.child_by_field_name("attribute").is_some_and(|a| self.src(a) == name);
        let n = self.only(|n| n.kind() == "call" && n.child_by_field_name("function").is_some_and(named))?;
        let arguments = n.child_by_field_name("arguments")?;
        let mut w = arguments.walk();
        let has = arguments.named_children(&mut w).any(|a| {
            a.kind() == "dictionary_splat" || a.kind() == "keyword_argument" && a.child_by_field_name("name").is_some_and(|k| self.src(k) == keyword)
        });
        Some(has)
    }

    fn function(&self) -> Option<Node<'_>> {
        let mut n = self.at_line()?;
        loop {
            match n.kind() {
                FUNCTION => return Some(n),
                "lambda" | "class_definition" => return None,
                _ => n = n.parent()?,
            }
        }
    }

    /// Nodes of `scope`'s own code: of functions and classes in it only the name.
    fn own_nodes<'t>(&self, scope: Node<'t>) -> Vec<Node<'t>> {
        let mut out = Vec::new();
        let mut stack = vec![scope];
        while let Some(n) = stack.pop() {
            out.push(n);
            if n.id() != scope.id() && matches!(n.kind(), FUNCTION | "class_definition" | "lambda") {
                out.extend(n.child_by_field_name("name"));
                continue;
            }
            let mut w = n.walk();
            stack.extend(n.children(&mut w));
        }
        out
    }

    /// Whether `n`, an identifier, gets a value here in some way.
    fn binds(n: Node) -> bool {
        let Some(p) = n.parent() else { return false };
        let is = |field: &str| p.child_by_field_name(field).is_some_and(|c| c.id() == n.id());
        match p.kind() {
            "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => is("left"),
            "named_expression" | FUNCTION | "class_definition" => is("name"),
            "aliased_import" => is("alias"),
            "dotted_name" => p.parent().is_some_and(|i| matches!(i.kind(), "import_statement" | "import_from_statement" | "aliased_import")),
            "pattern_list" | "tuple_pattern" | "list_pattern" | "list_splat_pattern" | "as_pattern_target" | "parameters" | "lambda_parameters" | "typed_parameter"
            | "dictionary_splat_pattern" | "global_statement" | "nonlocal_statement" | "delete_statement" | "case_pattern" => true,
            "default_parameter" | "typed_default_parameter" => is("name"),
            _ => false,
        }
    }

    /// Where the function around the line (or the module) gives `name` its value, when it does
    /// so once, before the line, with a plain `name = …`: the line (0-based) and the value.
    pub fn only_value(&self, name: &str) -> Option<(usize, Expr)> {
        let scope = self.function().unwrap_or_else(|| self.tree.root_node());
        let bound: Vec<Node> = self.own_nodes(scope).into_iter().filter(|n| n.kind() == "identifier" && self.src(*n) == name && Self::binds(*n)).collect();
        let [one] = bound.as_slice() else { return None };
        let assignment = one.parent().filter(|p| p.kind() == "assignment")?;
        let row = assignment.start_position().row;
        if row >= self.line {
            return None;
        }
        Some((row, self.expr(assignment.child_by_field_name("right")?)?))
    }

    /// The first line (0-based) of the function around this one that assigns `name`.
    pub fn assigned_in_function(&self, name: &str) -> Option<usize> {
        let nodes = self.own_nodes(self.function()?);
        let named = nodes.iter().filter(|n| n.kind() == "identifier" && self.src(**n) == name);
        let assigns = |n: &&Node| n.parent().is_some_and(|p| matches!(p.kind(), "assignment" | "augmented_assignment" | "for_statement" | "pattern_list")) && Self::binds(**n);
        // A deleted name, and `except … as name` after its block, are unbound for another reason.
        let gone = nodes.iter().any(|n| n.kind() == "delete_statement" && self.src(*n).contains(name));
        named.filter(|n| assigns(n)).map(|n| n.start_position().row).min().filter(|_| !gone)
    }

    /// Whether the module itself gives `name` a value.
    pub fn module_has(&self, name: &str) -> bool {
        self.own_nodes(self.tree.root_node()).into_iter().any(|n| n.kind() == "identifier" && self.src(n) == name && Self::binds(n))
    }

    /// How the function `name` of this module can end with `None`: only for a plain function
    /// that has no other value in the module, and is not hidden by a local name.
    pub fn no_value(&self, name: &str) -> Option<NoValue> {
        if self.function().is_some_and(|f| self.own_nodes(f).into_iter().any(|n| n.kind() == "identifier" && self.src(n) == name && n.parent().is_some_and(|p| p.id() != f.id()) && Self::binds(n))) {
            return None;
        }
        let root = self.tree.root_node();
        let bound: Vec<Node> = self.own_nodes(root).into_iter().filter(|n| n.kind() == "identifier" && self.src(*n) == name && Self::binds(*n)).collect();
        let [one] = bound.as_slice() else { return None };
        let def = one.parent().filter(|p| p.kind() == FUNCTION)?;
        // A decorator can return something else; `async def` returns a coroutine.
        if def.parent()?.kind() == "decorated_definition" || def.child(0)?.kind() == "async" || def.has_error() {
            return None;
        }
        let body = def.child_by_field_name("body")?;
        let own = self.own_nodes(body);
        if own.iter().any(|n| n.kind() == "yield") {
            return None;
        }
        let row = def.start_position().row;
        if !own.iter().any(|n| n.kind() == "return_statement" && n.named_child_count() > 0) {
            return Some(NoValue::Never(row));
        }
        self.falls_through(body).then_some(NoValue::Sometimes(row))
    }

    /// Whether the end of the block (or of the statement) can be reached.
    fn falls_through(&self, n: Node) -> bool {
        let field = |name: &str| n.child_by_field_name(name);
        let children = |kind: &str| {
            let mut w = n.walk();
            n.named_children(&mut w).filter(|c| c.kind() == kind).collect::<Vec<_>>()
        };
        match n.kind() {
            "block" => {
                let mut w = n.walk();
                let all = n.named_children(&mut w).all(|s| self.falls_through(s));
                all
            }
            "return_statement" | "raise_statement" | "continue_statement" | "break_statement" => false,
            "assert_statement" => n.named_child(0).is_none_or(|c| c.kind() != "false"),
            "expression_statement" => {
                let call = n.named_child(0).filter(|c| c.kind() == "call").and_then(|c| c.child_by_field_name("function"));
                call.is_none_or(|f| !EXITS.contains(&self.src(f)))
            }
            "if_statement" => {
                let last = children("else_clause");
                last.is_empty()
                    || field("consequence").is_none_or(|b| self.falls_through(b))
                    || children("elif_clause").into_iter().chain(last).any(|c| self.falls_through(c))
            }
            "elif_clause" => field("consequence").is_none_or(|b| self.falls_through(b)),
            "else_clause" | "finally_clause" | "with_statement" | "except_clause" | "except_group_clause" => {
                let body = field("body").or_else(|| children("block").pop());
                body.is_none_or(|b| self.falls_through(b))
            }
            "while_statement" => {
                let endless = field("condition").is_some_and(|c| matches!(self.src(c), "True" | "1"));
                !endless || self.own_nodes(n).iter().any(|c| c.kind() == "break_statement")
            }
            "try_statement" => {
                if children("finally_clause").iter().any(|f| !self.falls_through(*f)) {
                    return false;
                }
                let body = field("body").is_none_or(|b| self.falls_through(b));
                let tried = body && children("else_clause").iter().all(|c| self.falls_through(*c));
                tried || children("except_clause").into_iter().chain(children("except_group_clause")).any(|c| self.falls_through(c))
            }
            // Whether its patterns cover everything is not known: nothing is claimed.
            "match_statement" => false,
            _ => true,
        }
    }

    /// Whether the method `name` of the class `class` of this file (`class` empty: of any one)
    /// lacks the parameter for the object: the line of its `def`, 0-based.
    pub fn method_without_self(&self, class: &str, name: &str) -> Option<usize> {
        let mut found: Option<Node> = None;
        let mut stack = vec![self.tree.root_node()];
        while let Some(n) = stack.pop() {
            if n.kind() == FUNCTION && n.child_by_field_name("name").is_some_and(|f| self.src(f) == name) {
                let owner = n.parent().and_then(|b| b.parent()).filter(|c| c.kind() == "class_definition");
                let owner = owner.and_then(|c| c.child_by_field_name("name")).map(|c| self.src(c));
                // One of the same name in another place leaves it open which one was called.
                if (class.is_empty() || owner == Some(class)) && found.replace(n).is_some() {
                    return None;
                }
            }
            let mut w = n.walk();
            stack.extend(n.children(&mut w));
        }
        let def = found?;
        if def.parent()?.parent()?.kind() != "class_definition" {
            return None;
        }
        let first = def.child_by_field_name("parameters")?.named_child(0);
        let takes_object = first.is_some_and(|p| {
            let name = if p.kind() == "identifier" { Some(p) } else { p.named_child(0) };
            p.kind() == "list_splat_pattern" || name.is_some_and(|n| matches!(self.src(n), "self" | "cls" | "mcs" | "this" | "_" | "_self"))
        });
        (!takes_object).then(|| def.start_position().row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The line that ends with `# here`.
    fn at(text: &str) -> Failing<'_> {
        let (line, code) = text.lines().enumerate().find(|(_, l)| l.ends_with("# here")).expect("a marked line");
        Failing::new(text, line, code).expect("it parses")
    }

    fn name(text: &str) -> Option<Expr> {
        Some(Expr { text: text.into(), kind: ExprKind::Name })
    }

    fn call(text: &str) -> Option<Expr> {
        Some(Expr { text: text.into(), kind: ExprKind::Call })
    }

    #[test]
    fn the_object_of_an_attribute() {
        assert_eq!(at("x = 1\nx.go()  # here").owner_of("go"), name("x"));
        assert_eq!(at("load(1, 2).go()  # here").owner_of("go"), call("load"));
        assert_eq!(at("a.b.go()  # here").owner_of("go").map(|e| (e.text, e.kind)), Some(("a.b".into(), ExprKind::Other)));
        assert_eq!(at("(await load()).go  # here").owner_of("go").map(|e| e.kind), Some(ExprKind::Await));
        // Two of them: either could be meant.
        assert_eq!(at("a.go() + b.go()  # here").owner_of("go"), None);
        assert_eq!(at("a.stop()  # here").owner_of("go"), None);
        assert_eq!(at("(a\n .go())  # here").owner_of("go"), name("a"));
    }

    #[test]
    fn a_changed_or_broken_file_says_nothing() {
        assert!(Failing::new("x = 1\n", 0, "y = 1").is_none());
        assert!(Failing::new("x = 1\n", 5, "x = 1").is_none());
        assert!(Failing::new("", 0, "").is_none());
        assert!(Failing::new("def f(:\n    x.go()\n", 1, "x.go()").is_none());
        // Trouble in another function is no trouble; CRLF and tabs neither.
        assert!(Failing::new("def f():\r\n\tx.go()\r\n", 1, "x.go()").is_some());
    }

    #[test]
    fn subscripts_operands_and_loops() {
        assert_eq!(at("d['k']  # here").subscript(), Some((name("d").unwrap(), "'k'".into())));
        assert_eq!(at("d['k'][0]  # here").subscript(), None);
        assert_eq!(at("a + f(1)  # here").operands("+"), Some((name("a").unwrap(), call("f").unwrap())));
        assert_eq!(at("a += b  # here").operands("+="), Some((name("a").unwrap(), name("b").unwrap())));
        assert_eq!(at("a + b + c  # here").operands("+"), None);
        assert_eq!(at("for i in rows():  # here\n    pass").iterated(), call("rows"));
        assert_eq!(at("a, b = pair  # here").iterated(), name("pair"));
        assert_eq!(at("a = b = pair  # here").iterated(), None);
        assert_eq!(at("total()  # here").called(), name("total"));
        assert_eq!(at("print(total())  # here").called(), None);
        assert_eq!(at("f = open(p)  # here").call_has_keyword("open", "encoding"), Some(false));
        assert_eq!(at("f = path.open(encoding='utf-8')  # here").call_has_keyword("open", "encoding"), Some(true));
        assert_eq!(at("f = open(p, **kw)  # here").call_has_keyword("open", "encoding"), Some(true));
    }

    #[test]
    fn where_a_name_got_its_value() {
        assert_eq!(at("def f():\n    x = load()\n    x.go()  # here").only_value("x"), Some((1, call("load").unwrap())));
        assert_eq!(at("x = load()\nx.go()  # here").only_value("x"), Some((0, call("load").unwrap())));
        for other in ["def f(x):\n    x = load()", "def f():\n    x = load()\n    x = 1", "def f():\n    x = load()\n    for x in y: pass", "def f():\n    global x\n    x = load()", "def f():\n    x, y = load()"] {
            assert_eq!(at(&format!("{other}\n    x.go()  # here")).only_value("x"), None, "{other}");
        }
        // In a loop the value can come from below.
        assert_eq!(at("while 1:\n    x.go()  # here\n    x = load()").only_value("x"), None);
        let local = at("total = 0\ndef add(n):\n    print(total)  # here\n    total = total + n");
        assert_eq!(local.assigned_in_function("total"), Some(3));
        assert!(local.module_has("total") && !local.module_has("n"));
        assert_eq!(at("def f():\n    x = 1\n    del x\n    print(x)  # here").assigned_in_function("x"), None);
    }

    fn ends(body: &str) -> Option<NoValue> {
        let text = format!("def load(a):\n{body}\n\nload(1).go()  # here");
        at(&text).no_value("load")
    }

    #[test]
    fn functions_that_end_without_a_value() {
        assert_eq!(ends("    a.sort()"), Some(NoValue::Never(0)));
        assert_eq!(ends("    if a:\n        return"), Some(NoValue::Never(0)));
        assert_eq!(ends("    def g():\n        return 1\n    g()"), Some(NoValue::Never(0)));
        let some = Some(NoValue::Sometimes(0));
        assert_eq!(ends("    if a:\n        return 1"), some);
        assert_eq!(ends("    if a:\n        return 1\n    elif b:\n        pass\n    else:\n        return 2"), some);
        assert_eq!(ends("    for i in a:\n        return i"), some);
        assert_eq!(ends("    try:\n        return a()\n    except ValueError:\n        print(1)"), some);
        assert_eq!(ends("    while True:\n        if a:\n            break\n        return 1"), some);
        for certain in [
            "    return a",
            "    if a:\n        return 1\n    else:\n        raise ValueError",
            "    if a:\n        return 1\n    sys.exit(1)",
            "    while True:\n        if a():\n            return 1",
            "    try:\n        return a()\n    except ValueError:\n        raise",
            "    try:\n        a()\n    finally:\n        return 1",
            "    with a:\n        return 1",
            "    if a:\n        return 1\n    assert False",
            // Not known, so not said.
            "    match a:\n        case 1:\n            return 1",
            "    yield 1",
        ] {
            assert_eq!(ends(certain), None, "{certain}");
        }
    }

    #[test]
    fn functions_that_may_be_another_one() {
        for text in [
            "@cache\ndef load():\n    pass\nload().go()  # here",
            "async def load():\n    pass\nload().go()  # here",
            "def load():\n    pass\nload = other\nload().go()  # here",
            "def load():\n    pass\ndef f(load):\n    load().go()  # here",
            "from m import load\nload().go()  # here",
            "class A:\n    def load(self): pass\nload().go()  # here",
        ] {
            assert_eq!(at(text).no_value("load"), None, "{text}");
        }
    }

    #[test]
    fn methods_without_self() {
        let text = "class A:\n    def go():\n        pass\n    def run(x):\n        pass\n    def ok(self): pass\nclass B:\n    def run(self): pass\nA().go()  # here";
        let f = at(text);
        assert_eq!(f.method_without_self("A", "go"), Some(1));
        assert_eq!(f.method_without_self("", "go"), Some(1));
        assert_eq!(f.method_without_self("A", "run"), Some(3));
        assert_eq!(f.method_without_self("", "run"), None);
        assert_eq!(f.method_without_self("A", "ok"), None);
        assert_eq!(f.method_without_self("A", "none"), None);
        // A static method is called without the object, so this error has another cause.
        assert_eq!(at("class A:\n    @staticmethod\n    def go(): pass\nA().go(1)  # here").method_without_self("A", "go"), None);
    }
}
