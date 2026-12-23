//! Alt+Enter on an `if` with more nesting than it needs: merge nested ones, turn `else: if`
//! into `elif`, drop an `else` after a `return`, leave early instead of nesting. The code does
//! exactly the same afterwards, and every comment stays.

use crate::intentions::{alternatives, indent_at, line_start, negate, src, unit, Intention};
use std::ops::Range;
use tree_sitter::Node;

/// What applies to the `if`, `elif` or `else` whose header holds the caret.
pub(crate) fn simplifications(n: Node, text: &str, byte: usize) -> Vec<Intention> {
    let mut out = Vec::new();
    let Some(clause) = clause_at(n, text, byte) else { return out };
    let whole = match clause.kind() {
        "if_statement" => Some(clause),
        _ => clause.parent().filter(|p| p.kind() == "if_statement"),
    };
    let Some(whole) = whole.filter(|w| !w.has_error()) else { return out };
    let mut offer = |label: &str, edit: Option<(Range<usize>, String)>| out.extend(edit.map(|e| Intention { label: label.into(), edits: vec![e] }));
    offer("Merge nested 'if's", merge_nested(clause, whole, text));
    if clause.kind() == "else_clause" {
        offer("Replace 'else: if' with 'elif'", flatten_else(clause, whole, text));
    }
    offer("Remove redundant 'else'", remove_else(whole, text));
    if clause.kind() == "if_statement" {
        offer("Invert 'if' and exit early", exit_early(whole, text));
    }
    out
}

/// The innermost clause of an `if` with the caret between its keyword and the end of the
/// line of its colon.
fn clause_at<'t>(n: Node<'t>, text: &str, byte: usize) -> Option<Node<'t>> {
    let mut n = n;
    loop {
        if matches!(n.kind(), "if_statement" | "elif_clause" | "else_clause") {
            if let Some(colon) = colon_end(n) {
                let line_end = text[colon..].find('\n').map_or(text.len(), |i| colon + i);
                if (n.start_byte()..=line_end).contains(&byte) {
                    return Some(n);
                }
            }
        }
        n = n.parent()?;
    }
}

fn body_of(clause: Node) -> Option<Node> {
    clause.child_by_field_name("consequence").or_else(|| clause.child_by_field_name("body"))
}

/// The byte after the colon that opens the clause's body.
fn colon_end(clause: Node) -> Option<usize> {
    let body = body_of(clause)?;
    let mut c = clause.walk();
    let colon = clause.children(&mut c).take_while(|k| k.start_byte() < body.start_byte() || k.kind() == ":").filter(|k| k.kind() == ":").last();
    colon.map(|k| k.end_byte())
}

/// The statements of a block, comments left out.
fn statements(block: Node) -> Vec<Node> {
    let mut c = block.walk();
    block.named_children(&mut c).filter(|k| k.kind() != "comment").collect()
}

/// Strings over several lines: what they contain must not be indented differently.
fn long_strings(n: Node, out: &mut Vec<Range<usize>>) {
    if n.start_position().row == n.end_position().row {
        return;
    }
    if n.kind() == "string" {
        return out.push(n.byte_range());
    }
    let mut c = n.walk();
    for k in n.children(&mut c) {
        long_strings(k, out);
    }
}

/// The text of `range` with `f` applied to each whole line in it, except for lines that begin
/// inside a string. The first line counts as whole when the range begins at its start.
pub(crate) fn map_lines(root: Node, text: &str, range: Range<usize>, f: impl Fn(&str) -> String) -> String {
    let mut strings = Vec::new();
    long_strings(root, &mut strings);
    let mut at = range.start;
    let mut out = Vec::new();
    for l in text[range.clone()].split('\n') {
        let whole = at == line_start(text, at);
        let in_string = strings.iter().any(|s| s.start < at && at < s.end);
        out.push(match (whole, l.trim().is_empty()) {
            _ if in_string => l.to_string(),
            (false, _) => l.to_string(),
            (true, true) => String::new(),
            (true, false) => f(l),
        });
        at += l.len() + 1;
    }
    out.join("\n")
}

/// One level less for lines of a block. A line that hangs further left (inside brackets, a
/// comment) goes as far as it can.
fn dedent(root: Node, text: &str, range: Range<usize>, u: &str) -> String {
    map_lines(root, text, range, |l| l.strip_prefix(u).unwrap_or(l.trim_start()).to_string())
}

/// The clause's body as lines, up to byte `end`: the comment after the colon, and the rest.
/// `inline` says the body is on the line of the colon; it then has no indentation.
struct Body<'a> {
    comment: Option<&'a str>,
    lines: Range<usize>,
    inline: bool,
}

fn body_lines<'a>(clause: Node, text: &'a str, end: usize) -> Option<Body<'a>> {
    let from = colon_end(clause)?;
    let rest = &text[from..end];
    let first = rest.split('\n').next().unwrap_or_default();
    let trimmed = first.trim();
    let end = from + rest.trim_end().len();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        let start = (from + first.len() + 1).min(end);
        return Some(Body { comment: Some(trimmed).filter(|c| !c.is_empty()), lines: start..end, inline: false });
    }
    let start = from + first.len() - first.trim_start().len();
    Some(Body { comment: None, lines: start..end, inline: true })
}

/// The body one level further left, as lines with their indentation.
fn outdented(root: Node, text: &str, b: &Body, ind: &str, u: &str) -> String {
    if b.inline {
        return format!("{ind}{}", dedent(root, text, b.lines.clone(), u));
    }
    // A comment before the `else` belongs to the lines above it, not to the level outside.
    map_lines(root, text, b.lines.clone(), |l| match l.strip_prefix(u).filter(|r| r.starts_with(ind)) {
        Some(r) => r.to_string(),
        None => format!("{ind}{}", l.trim_start()),
    })
}

/// The comments between a clause's colon and byte `to`, each on a line above what follows.
fn comments_above(clause: Node, text: &str, to: usize, ind: &str) -> Option<String> {
    let between = text.get(colon_end(clause)?..to)?;
    Some(between.lines().map(str::trim).filter(|l| !l.is_empty()).map(|c| format!("{c}\n{ind}")).collect())
}

/// The one statement of the clause's body, when it is an `if`.
fn lone_if<'t>(clause: Node<'t>) -> Option<Node<'t>> {
    match statements(body_of(clause)?)[..] {
        [s] if s.kind() == "if_statement" => Some(s),
        _ => None,
    }
}

/// `c` as an operand of `and`.
fn operand(c: Node, text: &str) -> String {
    let s = src(c, text);
    let and = || {
        let (l, r) = (c.child_by_field_name("left"), c.child_by_field_name("right"));
        l.zip(r).is_some_and(|(l, r)| text[l.end_byte()..r.start_byte()].trim_matches([' ', '\t', '\n', '\\']) == "and")
    };
    let loose = matches!(c.kind(), "conditional_expression" | "lambda" | "named_expression") || c.kind() == "boolean_operator" && !and();
    if loose {
        format!("({s})")
    } else {
        s.to_string()
    }
}

/// `if a:` / `if b: X` → `if a and b: X`, when neither has an `else`.
fn merge_nested(clause: Node, whole: Node, text: &str) -> Option<(Range<usize>, String)> {
    let last = match clause.kind() {
        "if_statement" => alternatives(clause).is_empty(),
        "elif_clause" => alternatives(whole).last() == Some(&clause),
        _ => return None,
    };
    let inner = lone_if(clause).filter(|i| last && alternatives(*i).is_empty())?;
    let (a, b) = (clause.child_by_field_name("condition")?, inner.child_by_field_name("condition")?);
    let ind = indent_at(text, clause.start_byte());
    let u = unit(text, clause, body_of(clause)?);
    let above = comments_above(clause, text, inner.start_byte(), ind)?;
    let word = if clause.kind() == "if_statement" { "if" } else { "elif" };
    let rest = dedent(clause, text, b.end_byte()..clause.end_byte(), &u);
    Some((clause.byte_range(), format!("{above}{word} {} and {}{rest}", operand(a, text), operand(b, text))))
}

/// `else:` / `if b: X` → `elif b: X`.
fn flatten_else(els: Node, whole: Node, text: &str) -> Option<(Range<usize>, String)> {
    let inner = lone_if(els)?;
    let ind = indent_at(text, whole.start_byte());
    let u = unit(text, els, body_of(els)?);
    let above = comments_above(els, text, inner.start_byte(), ind)?;
    let rest = dedent(els, text, inner.start_byte()..els.end_byte(), &u);
    Some((els.byte_range(), format!("{above}el{rest}")))
}

/// Whether the end of the block is never reached. Only what is certain counts: a `with` may
/// swallow an exception, a `while True` may have a `break`.
fn leaves(block: Node) -> bool {
    let Some(last) = statements(block).last().copied() else { return false };
    match last.kind() {
        "return_statement" | "raise_statement" | "continue_statement" | "break_statement" => true,
        "if_statement" => {
            let alts = alternatives(last);
            alts.last().is_some_and(|a| a.kind() == "else_clause") && [last].iter().chain(&alts).all(|c| body_of(*c).is_some_and(leaves))
        }
        _ => false,
    }
}

/// `if a: return x` / `else: Y` → `if a: return x` / `Y`.
fn remove_else(whole: Node, text: &str) -> Option<(Range<usize>, String)> {
    let alts = alternatives(whole);
    let (els, before) = alts.split_last().filter(|(e, _)| e.kind() == "else_clause")?;
    if ![whole].iter().chain(before).all(|c| body_of(*c).is_some_and(leaves)) {
        return None;
    }
    let ind = indent_at(text, whole.start_byte());
    let u = unit(text, *els, body_of(*els)?);
    let body = body_lines(*els, text, els.end_byte())?;
    let comment = body.comment.map(|c| format!("{ind}{c}\n")).unwrap_or_default();
    Some((line_start(text, els.start_byte())..els.end_byte(), format!("{comment}{}", outdented(*els, text, &body, ind, &u))))
}

/// What does the same as reaching the end of `stmt`: `return` when nothing of the function
/// comes after it, `continue` when nothing of the loop's body does.
fn exit_after(stmt: Node) -> Option<&'static str> {
    let block = stmt.parent().filter(|p| p.kind() == "block")?;
    if statements(block).last() != Some(&stmt) {
        return None;
    }
    let owner = block.parent()?;
    match owner.kind() {
        "function_definition" => Some("return"),
        "for_statement" | "while_statement" => Some("continue"),
        "if_statement" | "with_statement" => exit_after(owner),
        "elif_clause" | "else_clause" | "except_clause" => exit_after(owner.parent()?),
        // Leaving the `try` body skips its `else`.
        "try_statement" => {
            let mut c = owner.walk();
            let has_else = owner.named_children(&mut c).any(|k| k.kind() == "else_clause");
            (!has_else).then(|| exit_after(owner)).flatten()
        }
        // In `finally` it would swallow an exception on its way; in `except*` it is an error.
        _ => None,
    }
}

/// `if c: X` at the end of a function → `if not c: return` / `X`; with an `else` that leaves
/// (or at such an end), `if not c: Y` / `X`.
fn exit_early(whole: Node, text: &str) -> Option<(Range<usize>, String)> {
    let alts = alternatives(whole);
    let els = match alts[..] {
        [] => None,
        [e] if e.kind() == "else_clause" => Some(e),
        _ => return None,
    };
    let block = body_of(whole)?;
    // `if c: return` is one already.
    if statements(block).len() == 1 && (leaves(block) || block.named_child(0).is_some_and(|s| s.kind() == "pass_statement")) {
        return None;
    }
    let else_leaves = els.and_then(body_of).is_some_and(leaves);
    let exit = if else_leaves { None } else { Some(exit_after(whole)?) };
    let ind = indent_at(text, whole.start_byte());
    let u = unit(text, whole, block);
    let cond = whole.child_by_field_name("condition")?;
    let end = els.map_or(whole.end_byte(), |e| line_start(text, e.start_byte()));
    let body = body_lines(whole, text, end)?;
    let mut out = format!("if {}:{}\n", negate(cond, text), body.comment.map(|c| format!("  {c}")).unwrap_or_default());
    if let Some(e) = els {
        let other = body_lines(e, text, e.end_byte())?;
        out += &other.comment.map(|c| format!("{ind}{u}{c}\n")).unwrap_or_default();
        if other.inline {
            out += &format!("{ind}{u}");
        }
        out += &text[other.lines];
        out.push('\n');
    }
    if let Some(e) = exit {
        out += &format!("{ind}{u}{e}\n");
    }
    out += &outdented(whole, text, &body, ind, &u);
    Some((whole.byte_range(), out))
}

#[cfg(test)]
mod tests {
    use crate::intentions_at;

    /// The text after the intention `label` at the first `at`; `None` when it is not offered.
    fn run(text: &str, at: &str, label: &str) -> Option<String> {
        let tree = crate::parse_full(crate::Lang::Python, text, None).unwrap();
        let i = intentions_at(&tree, text, text.find(at).unwrap()).into_iter().find(|i| i.label == label)?;
        let mut s = text.to_string();
        let mut edits = i.edits;
        edits.sort_by_key(|e| std::cmp::Reverse(e.0.start));
        for (r, t) in edits {
            s.replace_range(r, &t);
        }
        assert!(!crate::parse_full(crate::Lang::Python, &s, None).unwrap().root_node().has_error(), "{s}");
        Some(s)
    }

    const MERGE: &str = "Merge nested 'if's";
    const FLAT: &str = "Replace 'else: if' with 'elif'";
    const ELSE: &str = "Remove redundant 'else'";
    const EARLY: &str = "Invert 'if' and exit early";

    #[test]
    fn merging() {
        assert_eq!(run("if a:\n    if b:\n        x()\n", "if a", MERGE).unwrap(), "if a and b:\n    x()\n");
        assert_eq!(run("if a or b:\n    if c if d else e: x()\n", "if a", MERGE).unwrap(), "if (a or b) and (c if d else e): x()\n");
        assert_eq!(run("if a and b:\n\tif (n := f()):\n\t\tx(n)\n", "if a", MERGE).unwrap(), "if a and b and (n := f()):\n\tx(n)\n");
        assert_eq!(run("if n := f():\n    if n > 1:\n        x(n)\n", "if n", MERGE).unwrap(), "if (n := f()) and n > 1:\n    x(n)\n");
        // Comments stay, a string's own lines stay as they are.
        let t = "def f():\n    if a:  # why\n        # й 🙂\n        if b:  # inner\n            x = '''\n            keep\n'''\n            # last\n            y()\n    z()\n";
        let want = "def f():\n    # why\n    # й 🙂\n    if a and b:  # inner\n        x = '''\n            keep\n'''\n        # last\n        y()\n    z()\n";
        assert_eq!(run(t, "if a", MERGE).unwrap(), want);
        // The last `elif` can take it; one with an `else` anywhere after cannot.
        assert_eq!(run("if z:\n    y()\nelif a:\n    if b:\n        x()\n", "elif", MERGE).unwrap(), "if z:\n    y()\nelif a and b:\n    x()\n");
        for t in [
            "if a:\n    if b:\n        x()\n    else:\n        y()\n",
            "if a:\n    if b:\n        x()\nelse:\n    y()\n",
            "if a:\n    if b:\n        x()\n    y()\n",
            "if a:\n    for b in c:\n        x()\n",
        ] {
            assert_eq!(run(t, "if a", MERGE), None, "{t}");
        }
        assert_eq!(run("if z:\n    y()\nelif a:\n    if b:\n        x()\nelse:\n    w()\n", "elif", MERGE), None);
    }

    #[test]
    fn else_if() {
        let t = "if a:\n    x()\nelse:  # note\n    # more\n    if b:\n        y()\n    elif c:\n        z()\n    else:\n        w()\nv()\n";
        let want = "if a:\n    x()\n# note\n# more\nelif b:\n    y()\nelif c:\n    z()\nelse:\n    w()\nv()\n";
        assert_eq!(run(t, "else:", FLAT).unwrap(), want);
        assert_eq!(run("if a:\n    x()\nelse:\n    if b:\n        y()\n    z()\n", "else", FLAT), None);
        assert_eq!(run("for a in b:\n    x()\nelse:\n    if b:\n        y()\n", "else", FLAT), None);
    }

    #[test]
    fn needless_else() {
        let t = "def f(a):\n    if a:\n        return 1\n    else:  # zero\n        # it is\n        b = 0\n\n        return b\n";
        assert_eq!(run(t, "if a", ELSE).unwrap(), "def f(a):\n    if a:\n        return 1\n    # zero\n    # it is\n    b = 0\n\n    return b\n");
        assert_eq!(run(t, "if a", ELSE), run(t, "else", ELSE));
        assert_eq!(run("def f(a):\n    if a: return 1\n    else: return 2\n", "if a", ELSE).unwrap(), "def f(a):\n    if a: return 1\n    return 2\n");
        // Every branch before it has to leave.
        let t = "for a in b:\n    if a:\n        continue\n    elif c:\n        if d:\n            break\n        else:\n            raise E\n    else:\n        x()\n    y()\n";
        assert!(run(t, "elif", ELSE).unwrap().ends_with("            raise E\n    x()\n    y()\n"));
        for t in [
            "def f(a):\n    if a:\n        return 1\n    elif b:\n        x()\n    else:\n        return 2\n",
            "def f(a):\n    if a:\n        with b:\n            return 1\n    else:\n        return 2\n",
            "def f(a):\n    if a:\n        try:\n            return 1\n        except E:\n            pass\n    else:\n        return 2\n",
            "def f(a):\n    if a:\n        return 1\n",
        ] {
            assert_eq!(run(t, "if a", ELSE), None, "{t}");
        }
    }

    #[test]
    fn early_exit() {
        let t = "def f(a):\n    b()\n    if a:  # yes\n        x()\n\n        return 1\n    # after\n";
        assert_eq!(run(t, "if a", EARLY).unwrap(), "def f(a):\n    b()\n    if not a:  # yes\n        return\n    x()\n\n    return 1\n    # after\n");
        assert_eq!(run("while b:\n\tif a == 1: x(); y()\n", "if a", EARLY).unwrap(), "while b:\n\tif a != 1:\n\t\tcontinue\n\tx(); y()\n".replace("\t\t", "\t    "));
        assert_eq!(run("def f():\n    if m := g():\n        x(m)\n", "if m", EARLY).unwrap(), "def f():\n    if not (m := g()):\n        return\n    x(m)\n");
        // With an `else` that leaves it works anywhere; else only where nothing follows.
        let t = "def f(a):\n    if a:\n        x()\n    # about b\n    else:  # no\n        raise E\n    y()\n";
        assert_eq!(run(t, "if a", EARLY).unwrap(), "def f(a):\n    if not a:\n        # no\n        raise E\n    x()\n    # about b\n    y()\n");
        let t = "def f(a):\n    if a:\n        x()\n    else:\n        y()\n";
        assert_eq!(run(t, "if a", EARLY).unwrap(), "def f(a):\n    if not a:\n        y()\n        return\n    x()\n");
        // Through blocks that end with it.
        let t = "def f(a):\n    try:\n        with b:\n            if a:\n                x()\n    finally:\n        z()\n";
        assert!(run(t, "if a", EARLY).unwrap().contains("            if not a:\n                return\n            x()\n    finally:"));
        for t in [
            "if a:\n    x()\n",
            "def f(a):\n    if a:\n        x()\n    y()\n",
            "def f(a):\n    if a:\n        return\n",
            "def f(a):\n    if a:\n        x()\n    elif b:\n        y()\n",
            "def f(a):\n    try:\n        z()\n    finally:\n        if a:\n            x()\n",
            "def f(a):\n    try:\n        if a:\n            x()\n    except E:\n        z()\n    else:\n        y()\n",
            "class C:\n    if a:\n        x()\n",
        ] {
            assert_eq!(run(t, "if a", EARLY), None, "{t}");
        }
    }

    #[test]
    fn negation_is_exact() {
        // `not a < b` is not `a >= b` for NaN and for sets.
        assert_eq!(run("def f(a):\n    if a < 1:\n        x()\n", "if a", EARLY).unwrap(), "def f(a):\n    if not a < 1:\n        return\n    x()\n");
        assert_eq!(run("def f(a):\n    if not a:\n        x()\n", "if not", EARLY).unwrap(), "def f(a):\n    if a:\n        return\n    x()\n");
    }

    #[test]
    fn broken_code_is_left_alone() {
        for t in ["if a:\n    if b\n", "if a:\n", "else:\n    x\n", "if a:\n    if b:\n"] {
            let tree = crate::parse_full(crate::Lang::Python, t, None).unwrap();
            for at in 0..=t.len() {
                let _ = intentions_at(&tree, t, at);
            }
        }
    }
}
