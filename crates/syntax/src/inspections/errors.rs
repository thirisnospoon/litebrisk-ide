//! An `except` that never runs because one above it takes the exception already.

use super::{kids, src, Finding, FixKind, ModuleFacts, Problem};
use crate::intentions::line_start;
use tree_sitter::Node;

/// Python's own exceptions with the class right above each.
const PARENTS: &[(&str, &str)] = &[
    ("Exception", "BaseException"),
    ("GeneratorExit", "BaseException"),
    ("KeyboardInterrupt", "BaseException"),
    ("SystemExit", "BaseException"),
    ("BaseExceptionGroup", "BaseException"),
    ("ArithmeticError", "Exception"),
    ("AssertionError", "Exception"),
    ("AttributeError", "Exception"),
    ("BufferError", "Exception"),
    ("EOFError", "Exception"),
    ("ExceptionGroup", "Exception"),
    ("ImportError", "Exception"),
    ("LookupError", "Exception"),
    ("MemoryError", "Exception"),
    ("NameError", "Exception"),
    ("OSError", "Exception"),
    ("ReferenceError", "Exception"),
    ("RuntimeError", "Exception"),
    ("StopAsyncIteration", "Exception"),
    ("StopIteration", "Exception"),
    ("SyntaxError", "Exception"),
    ("SystemError", "Exception"),
    ("TypeError", "Exception"),
    ("ValueError", "Exception"),
    ("Warning", "Exception"),
    ("FloatingPointError", "ArithmeticError"),
    ("OverflowError", "ArithmeticError"),
    ("ZeroDivisionError", "ArithmeticError"),
    ("ModuleNotFoundError", "ImportError"),
    ("IndexError", "LookupError"),
    ("KeyError", "LookupError"),
    ("UnboundLocalError", "NameError"),
    ("BlockingIOError", "OSError"),
    ("ChildProcessError", "OSError"),
    ("ConnectionError", "OSError"),
    ("FileExistsError", "OSError"),
    ("FileNotFoundError", "OSError"),
    ("InterruptedError", "OSError"),
    ("IsADirectoryError", "OSError"),
    ("NotADirectoryError", "OSError"),
    ("PermissionError", "OSError"),
    ("ProcessLookupError", "OSError"),
    ("TimeoutError", "OSError"),
    ("BrokenPipeError", "ConnectionError"),
    ("ConnectionAbortedError", "ConnectionError"),
    ("ConnectionRefusedError", "ConnectionError"),
    ("ConnectionResetError", "ConnectionError"),
    ("NotImplementedError", "RuntimeError"),
    ("PythonFinalizationError", "RuntimeError"),
    ("RecursionError", "RuntimeError"),
    ("IndentationError", "SyntaxError"),
    ("TabError", "IndentationError"),
    ("UnicodeError", "ValueError"),
    ("UnicodeDecodeError", "UnicodeError"),
    ("UnicodeEncodeError", "UnicodeError"),
    ("UnicodeTranslateError", "UnicodeError"),
];

/// Old names of one class.
fn canonical(name: &str) -> &str {
    match name {
        "IOError" | "EnvironmentError" | "WindowsError" => "OSError",
        n => n,
    }
}

fn is_below(name: &str, above: &str) -> bool {
    let mut at = name;
    while let Some((_, parent)) = PARENTS.iter().find(|(n, _)| *n == at) {
        if *parent == above {
            return true;
        }
        at = parent;
    }
    false
}

/// The classes an `except` names; `None` when it is not a list of names.
fn handled<'t>(clause: Node<'t>) -> Option<Vec<Node<'t>>> {
    let mut e = clause.child_by_field_name("value").or_else(|| clause.named_child(0).filter(|n| n.kind() != "block"))?;
    if e.kind() == "as_pattern" {
        e = e.named_child(0)?;
    }
    while e.kind() == "parenthesized_expression" {
        e = e.named_child(0)?;
    }
    if e.kind() == "tuple" { Some(kids(e)) } else { Some(vec![e]) }
}

pub(super) fn check(n: Node, text: &str, facts: &ModuleFacts, out: &mut Vec<Finding>) {
    let clauses: Vec<Node> = kids(n).into_iter().filter(|k| k.kind() == "except_clause").collect();
    if clauses.len() < 2 {
        return;
    }
    // Of the clauses above: each class with its clause.
    let mut above: Vec<(&str, Node)> = Vec::new();
    for clause in clauses {
        // `except*` runs for each part of a group.
        let Some(classes) = handled(clause).filter(|_| !src(clause, text).starts_with("except*") && !src(clause, text).starts_with("except *")) else { return };
        // A name the module gives another meaning is not Python's.
        let names: Vec<&str> = classes.iter().filter(|c| c.kind() == "identifier").map(|c| src(*c, text)).filter(|c| !facts.binds(c)).map(canonical).collect();
        if names.len() == classes.len() && !names.is_empty() {
            let earlier: Vec<_> = names.iter().map(|c| above.iter().find(|(a, _)| is_below(c, a))).collect();
            if let (true, Some(Some((name, first)))) = (earlier.iter().all(Option::is_some), earlier.first()) {
                let first_class = classes[0].start_byte()..classes[classes.len() - 1].end_byte();
                out.push(Finding {
                    problem: Problem::ExceptOrder { handled: names.join(", "), earlier: name.to_string() },
                    range: first_class,
                    row: 0,
                    fix: move_up(clause, *first, text),
                });
            }
        }
        above.extend(names.into_iter().map(|c| (c, clause)));
    }
}

/// The whole lines of `clause` before those of `first`.
fn move_up(clause: Node, first: Node, text: &str) -> Option<(FixKind, Vec<crate::signature::Edit>)> {
    let to = line_start(text, first.start_byte());
    let from = line_start(text, clause.start_byte());
    let end = text[clause.end_byte()..].find('\n').map(|i| clause.end_byte() + i + 1)?;
    let lines = text.get(from..end)?;
    Some((FixKind::MoveUp, vec![(to..to, lines.to_string()), (from..end, String::new())]))
}
