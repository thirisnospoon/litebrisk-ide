//! Code left from debugging: `print()`, `breakpoint()`, `pdb.set_trace()`, `console.log()` and
//! `debugger` as statements of their own, and the edits that take them out so that the rest
//! stays valid.

use crate::signature::Edit;
use crate::Lang;
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// A statement that is there for debugging.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leftover {
    /// 0-based, of its first line.
    pub line: usize,
    pub range: Range<usize>,
}

const DEBUGGERS: [&str; 4] = ["pdb", "ipdb", "pudb", "pdbpp"];

fn src<'a>(n: Node, text: &'a str) -> &'a str {
    text.get(n.byte_range()).unwrap_or("")
}

fn is_leftover(n: Node, text: &str) -> bool {
    match n.kind() {
        "debugger_statement" => return true,
        "import_statement" => {
            let mut w = n.walk();
            let names: Vec<&str> = n.children_by_field_name("name", &mut w).map(|c| src(c, text)).collect();
            return matches!(names[..], [name] if DEBUGGERS.contains(&name));
        }
        "expression_statement" => {}
        _ => return false,
    }
    let Some(call) = n.named_child(0).filter(|c| n.named_child_count() == 1 && matches!(c.kind(), "call" | "call_expression")) else { return false };
    let Some(f) = call.child_by_field_name("function") else { return false };
    match (f.kind(), call.kind()) {
        // `print(…, file=f)` writes something for somebody.
        ("identifier", "call") => match src(f, text) {
            "print" => !call.child_by_field_name("arguments").is_some_and(|a| {
                let mut w = a.walk();
                let to_file = a.named_children(&mut w).any(|k| k.kind() == "keyword_argument" && k.child_by_field_name("name").is_some_and(|n| src(n, text) == "file"));
                to_file
            }),
            name => name == "breakpoint",
        },
        ("attribute", _) => src(f, text).strip_suffix(".set_trace").is_some_and(|m| DEBUGGERS.contains(&m)),
        ("member_expression", _) => matches!(src(f, text), "console.log" | "console.debug" | "console.trace"),
        _ => false,
    }
}

/// The debugging statements of Python, JavaScript or TypeScript text, in order. `import pdb` is
/// one when nothing but such statements uses it.
pub fn find(lang: Lang, tree: &Tree, text: &str) -> Vec<Leftover> {
    if lang != Lang::Python && !lang.is_js() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut imports = Vec::new();
    // Other uses of a debugger's module: its import has to stay.
    let mut used = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        if is_leftover(n, text) {
            let found = Leftover { line: n.start_position().row, range: n.byte_range() };
            if n.kind() == "import_statement" {
                imports.push((n.named_child(0).map(|c| src(c, text)).unwrap_or_default(), found));
            } else {
                out.push(found);
            }
            continue;
        }
        if n.kind() == "identifier" && DEBUGGERS.contains(&src(n, text)) {
            used.push(src(n, text));
        }
        let mut w = n.walk();
        stack.extend(n.children(&mut w));
    }
    out.extend(imports.into_iter().filter(|(name, _)| !used.contains(name)).map(|(_, f)| f));
    out.sort_by_key(|l| l.range.start);
    out
}

/// Whitespace and a comment, up to the end of the line.
fn idle(rest: &str) -> bool {
    let rest = rest.trim_start_matches([' ', '\t', ';']);
    rest.is_empty() || rest.starts_with(['\n', '\r', '#']) || rest.starts_with("//")
}

/// The edits that take out the statements at `ranges` (of [`find`], over the same text): whole
/// lines where nothing else is on them, `pass` or `{}` where a statement has to stay.
pub fn removal(tree: &Tree, text: &str, ranges: &[Range<usize>]) -> Vec<Edit> {
    let mut edits: Vec<Edit> = Vec::new();
    let mut done: Vec<usize> = Vec::new();
    for r in ranges {
        // The statement, not the call that is all of it.
        let node = tree.root_node().named_descendant_for_byte_range(r.start, r.end);
        let Some(node) = std::iter::successors(node, |n| n.parent()).find(|n| n.kind().ends_with("_statement")) else { continue };
        let Some(parent) = node.parent() else { continue };
        if !matches!(parent.kind(), "module" | "block" | "program" | "statement_block" | "switch_case" | "switch_default" | "class_static_block") {
            // The body of an `if (x)` without braces.
            edits.push((node.byte_range(), "{}".into()));
            continue;
        }
        if done.contains(&parent.id()) {
            continue;
        }
        done.push(parent.id());
        edits.extend(removal_in(parent, text, ranges));
    }
    edits.sort_by_key(|e| e.0.start);
    edits
}

fn removal_in(parent: Node, text: &str, ranges: &[Range<usize>]) -> Vec<Edit> {
    let mut w = parent.walk();
    let value = parent.child_by_field_name("value").map(|v| v.id());
    let kids: Vec<Node> = parent.named_children(&mut w).filter(|k| !k.kind().ends_with("comment") && Some(k.id()) != value).collect();
    let gone = |n: &Node| ranges.contains(&n.byte_range());
    let mut out = Vec::new();
    // A Python block needs a statement: the first one becomes `pass`.
    let stub = (parent.kind() == "block" && kids.iter().all(gone)).then(|| kids[0].id());
    // Statements that share lines (`a = 1; print(a)`) are looked at together.
    let mut from = 0;
    while from < kids.len() {
        let mut to = from + 1;
        while to < kids.len() && kids[to].start_position().row == kids[to - 1].end_position().row {
            to += 1;
        }
        let row = &kids[from..to];
        from = to;
        let kept = |n: &Node| !gone(n) || Some(n.id()) == stub;
        let first = row[0].start_byte();
        let last = row[row.len() - 1].end_byte();
        if let Some(k) = row.iter().find(|n| Some(n.id()) == stub) {
            out.push((k.byte_range(), "pass".to_string()));
        }
        if !row.iter().any(kept) {
            let line = text[..first].rfind('\n').map_or(0, |i| i + 1);
            if text[line..first].trim().is_empty() && idle(&text[last..]) {
                let end = text[last..].find('\n').map_or(text.len(), |i| last + i + 1);
                out.push((line..end, String::new()));
            } else {
                out.push((first..last, String::new()));
            }
            continue;
        }
        // Up to the next statement; after the last one that stays, from its end.
        let end_kept = row.iter().rposition(kept).unwrap_or(0);
        for (i, n) in row.iter().enumerate().take(end_kept) {
            if !kept(n) {
                out.push((n.start_byte()..row[i + 1].start_byte(), String::new()));
            }
        }
        if end_kept + 1 < row.len() {
            out.push((row[end_kept].end_byte()..last, String::new()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(lang: Lang, text: &str) -> (Vec<usize>, String) {
        let tree = crate::parse_full(lang, text, None).unwrap();
        let found = find(lang, &tree, text);
        let ranges: Vec<_> = found.iter().map(|l| l.range.clone()).collect();
        let mut out = text.to_string();
        for (r, new) in removal(&tree, text, &ranges).into_iter().rev() {
            out.replace_range(r, &new);
        }
        let after = crate::parse_full(lang, &out, None).unwrap();
        assert_eq!(after.root_node().has_error(), tree.root_node().has_error(), "{out}");
        (found.iter().map(|l| l.line).collect(), out)
    }

    fn py(text: &str) -> String {
        clean(Lang::Python, text).1
    }

    #[test]
    fn whole_lines_go() {
        assert_eq!(clean(Lang::Python, "a = 1\nprint(a)  # look\nb = 2\n"), (vec![1], "a = 1\nb = 2\n".into()));
        assert_eq!(py("a = 1\r\nprint(\r\n    a,\r\n)\r\nb = 2\r\n"), "a = 1\r\nb = 2\r\n");
        assert_eq!(py("a = 1\nprint('кіт 猫 \u{1f600}')"), "a = 1\n");
        assert_eq!(py("print(1)\n"), "");
        // Written to a file: not forgotten.
        assert_eq!(py("print(1, file=out)\nprint(2, end='')\n"), "print(1, file=out)\n");
    }

    #[test]
    fn a_block_keeps_a_statement() {
        assert_eq!(py("def f():\n\tprint(1)\n\tprint(2)\n"), "def f():\n\tpass\n");
        assert_eq!(py("if x:\n    # why\n    breakpoint()\nelse:\n    y()\n"), "if x:\n    # why\n    pass\nelse:\n    y()\n");
        assert_eq!(py("if x: print(1)\n"), "if x: pass\n");
        assert_eq!(py("if x: print(1); print(2)\n"), "if x: pass\n");
        assert_eq!(py("def f():\n    \"\"\"Doc.\"\"\"\n    print(1)\n"), "def f():\n    \"\"\"Doc.\"\"\"\n");
        assert_eq!(py("for a in b:\n    print(a)\n    if a:\n        print(1)\n"), "for a in b:\n    if a:\n        pass\n");
    }

    #[test]
    fn statements_on_one_line() {
        assert_eq!(py("a = 1; print(a)\n"), "a = 1\n");
        assert_eq!(py("print(a); a = 1\n"), "a = 1\n");
        assert_eq!(py("a = 1; print(a); print(b); b = 2; print(b);\n"), "a = 1; b = 2;\n");
        assert_eq!(py("import pdb; pdb.set_trace()\nx = 1\n"), "x = 1\n");
    }

    #[test]
    fn only_debugging() {
        assert_eq!(clean(Lang::Python, "import pdb\npdb.run('x')\npdb.set_trace()\n").0, [2], "the import is used");
        assert_eq!(clean(Lang::Python, "x = print\nself.print(1)\ny = print(2)\nlog.print(3)\nprint\n# print(1)\n's = print(1)'\nawait_(print(1))\n").0, Vec::<usize>::new());
        // Broken code around it.
        assert!(clean(Lang::Python, "def f(:\n  x = (\nprint(1)\n").0.len() < 2);
        assert!(find(Lang::Css, &crate::parse_full(Lang::Css, "a{}", None).unwrap(), "a{}").is_empty());
    }

    #[test]
    fn javascript() {
        let js = "function f(a) {\n  console.log(a);\n  debugger;\n  if (a) console.log(1);\n  else b();\n  return a && console.log(2);\n}\n";
        let (lines, out) = clean(Lang::JavaScript, js);
        assert_eq!(lines, [1, 2, 3]);
        assert_eq!(out, "function f(a) {\n  if (a) {}\n  else b();\n  return a && console.log(2);\n}\n");
        assert_eq!(clean(Lang::TypeScript, "switch (x) {\n  case 1:\n    console.log(x)\n    break\n}\nconsole.error(1)\n").1, "switch (x) {\n  case 1:\n    break\n}\nconsole.error(1)\n");
        assert_eq!(clean(Lang::Tsx, "const f = () => { console.log(1) }\n").1, "const f = () => {  }\n");
    }
}
