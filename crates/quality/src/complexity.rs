//! How hard a function is to follow: cyclomatic complexity (the number of paths through it)
//! and cognitive complexity (what a reader has to keep in mind: nesting costs more), with
//! the lines that add to them.

use i18n::mark;
use tree_sitter::{Node, Tree};

/// One line's share.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub line: usize,
    pub cyclomatic: u32,
    pub cognitive: u32,
    /// How deep it is nested, included in `cognitive`.
    pub nesting: u32,
    /// For people: "a condition".
    pub what: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Score {
    /// `Class.method`.
    pub name: String,
    /// The line and column of the name, 0-based.
    pub line: usize,
    pub col: usize,
    /// The length of the name in characters.
    pub len: usize,
    pub end_line: usize,
    pub cyclomatic: u32,
    pub cognitive: u32,
    pub parts: Vec<Part>,
}

struct Open {
    node: usize,
    score: Score,
    nesting: u32,
}

/// Every function and method, in the order of the text. A function inside another one counts
/// as a part of it.
pub fn of(tree: &Tree, text: &str) -> Vec<Score> {
    let mut out = Vec::new();
    let mut classes: Vec<(usize, &str)> = Vec::new();
    let mut open: Option<Open> = None;
    // The kinds of the nodes around the current one.
    let mut path: Vec<&'static str> = Vec::new();
    let mut operators: Vec<Option<&'static str>> = Vec::new();
    let mut c = tree.walk();
    loop {
        let n = c.node();
        let kind = n.kind();
        let parent = path.last().copied().unwrap_or("");
        let mut operator = None;
        match &mut open {
            None if kind == "class_definition" => classes.push((n.id(), name_of(n, text))),
            None if kind == "function_definition" => {
                if let Some(at) = n.child_by_field_name("name") {
                    let name = name_of(n, text);
                    let full = classes.iter().map(|c| c.1).chain([name]).collect::<Vec<_>>().join(".");
                    let start = at.start_byte();
                    let col = text.get(start - at.start_position().column..start).map_or(0, |s| s.chars().count());
                    let score = Score {
                        name: full,
                        line: at.start_position().row,
                        col,
                        len: name.chars().count(),
                        end_line: n.end_position().row,
                        cyclomatic: 1,
                        cognitive: 0,
                        parts: Vec::new(),
                    };
                    open = Some(Open { node: n.id(), score, nesting: 0 });
                }
            }
            None => {}
            Some(o) => {
                operator = visit(n, kind, parent, operators.last().copied().flatten(), o);
                if nests(kind, parent) {
                    o.nesting += 1;
                }
            }
        }
        if c.goto_first_child() {
            path.push(kind);
            operators.push(operator);
            continue;
        }
        loop {
            let n = c.node();
            let parent = path.last().copied().unwrap_or("");
            if let Some(o) = &mut open {
                if n.id() == o.node {
                    out.extend(open.take().map(|o| o.score));
                } else if nests(n.kind(), parent) {
                    o.nesting -= 1;
                }
            } else if classes.last().is_some_and(|c| c.0 == n.id()) {
                classes.pop();
            }
            if c.goto_next_sibling() {
                break;
            }
            if !c.goto_parent() {
                return out;
            }
            path.pop();
            operators.pop();
        }
    }
}

fn name_of<'t>(n: Node, text: &'t str) -> &'t str {
    n.child_by_field_name("name").and_then(|m| text.get(m.byte_range())).unwrap_or("")
}

/// Whether what is inside the node is one level deeper.
fn nests(kind: &str, parent: &str) -> bool {
    match kind {
        "block" => matches!(parent, "if_statement" | "elif_clause" | "else_clause" | "for_statement" | "while_statement" | "except_clause" | "except_group_clause" | "case_clause" | "function_definition"),
        "conditional_expression" | "lambda" => true,
        _ => false,
    }
}

/// Counts one node; returns the operator of a boolean expression for the ones inside it.
fn visit(n: Node, kind: &str, parent: &str, around: Option<&'static str>, o: &mut Open) -> Option<&'static str> {
    // The body of the measured function itself is not deeper than the function.
    let deep = o.nesting.saturating_sub(1);
    let mut operator = None;
    let (cyclomatic, cognitive, nesting, what) = match kind {
        "if_statement" => (1, 1 + deep, deep, mark("a condition")),
        "elif_clause" => (1, 1, 0, mark("another condition")),
        "else_clause" => (0, 1, 0, mark("an else")),
        "for_statement" | "while_statement" => (1, 1 + deep, deep, mark("a loop")),
        "except_clause" | "except_group_clause" => (1, 1 + deep, deep, mark("an exception handler")),
        "match_statement" => (0, 1 + deep, deep, mark("a match")),
        "case_clause" => (1, 0, 0, mark("a case")),
        "conditional_expression" => (1, 1 + deep, deep, mark("a conditional expression")),
        "for_in_clause" => (1, 0, 0, mark("a loop in a comprehension")),
        "if_clause" if parent != "case_clause" => (1, 0, 0, mark("a condition in a comprehension")),
        "boolean_operator" => {
            let op = n.child_by_field_name("operator").map(|k| k.kind());
            operator = op;
            // A run of the same operator is read as one thing.
            let same = parent == "boolean_operator" && op == around;
            (1, u32::from(!same), 0, mark("a combined condition"))
        }
        _ => return None,
    };
    o.score.cyclomatic += cyclomatic;
    o.score.cognitive += cognitive;
    let line = n.start_position().row;
    match o.score.parts.last_mut().filter(|p| p.line == line && p.what == what) {
        Some(p) => {
            p.cyclomatic += cyclomatic;
            p.cognitive += cognitive;
        }
        None => o.score.parts.push(Part { line, cyclomatic, cognitive, nesting, what }),
    }
    operator
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scores(text: &str) -> Vec<Score> {
        of(&syntax::parse_full(syntax::Lang::Python, text, None).unwrap(), text)
    }

    #[test]
    fn counts_paths_and_nesting() {
        let s = scores(
            "def plain():\n    return 1\n\nclass A:\n    @p\n    async def m(self, x):\n        if x and x > 1 and x < 9:\n            for i in x:\n                while i:\n                    pass\n        elif x or y:\n            pass\n        else:\n            pass\n",
        );
        assert_eq!(s.iter().map(|s| (s.name.as_str(), s.line, s.cyclomatic, s.cognitive)).collect::<Vec<_>>(), [("plain", 0, 1, 0), ("A.m", 5, 8, 10)]);
        // if 1, and 1, for 1+1, while 1+2, elif 1, or 1, else 1.
        let parts: Vec<_> = s[1].parts.iter().map(|p| (p.line, p.cognitive, p.nesting)).collect();
        assert_eq!(parts, [(6, 1, 0), (6, 1, 0), (7, 2, 1), (8, 3, 2), (10, 1, 0), (10, 1, 0), (12, 1, 0)]);
    }

    #[test]
    fn other_constructs() {
        let one = |t: &str| scores(t).first().map(|s| (s.cyclomatic, s.cognitive)).unwrap();
        assert_eq!(one("def f(x):\n    try:\n        a()\n    except E:\n        if x:\n            b()\n"), (3, 3));
        assert_eq!(one("def f(x):\n    return [i for i in x if i]\n"), (3, 0));
        assert_eq!(one("def f(x):\n    return 1 if x else 2 if y else 3\n"), (3, 3));
        assert_eq!(one("def f(x):\n    match x:\n        case 1:\n            pass\n        case _:\n            pass\n"), (3, 1));
        // A nested function belongs to the outer one, a level deeper.
        assert_eq!(one("def f(x):\n    def g():\n        if x:\n            pass\n    return g\n"), (2, 2));
        assert_eq!(one("def f(x):\n    return a and b or c and d\n"), (4, 3));
    }

    #[test]
    fn odd_input() {
        assert!(scores("").is_empty());
        assert!(scores("x = 1\n").is_empty());
        scores("def (:\n  if\n");
        let s = scores("class Ж:\n\tdef метод(self):\n\t\treturn 1\n");
        assert_eq!((s[0].name.as_str(), s[0].col, s[0].len), ("Ж.метод", 5, 5));
    }
}
