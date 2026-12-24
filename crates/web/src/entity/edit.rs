//! Changes of Python text: imports added where they belong, code at the end.

use crate::ts;

/// The end (bytes) of the last import at the top level, or of the docstring; 0 without them.
fn after_imports(src: &str) -> usize {
    let Some(tree) = ts::parse(src) else { return 0 };
    let root = tree.root_node();
    let mut c = root.walk();
    let mut end = 0;
    for (i, n) in root.named_children(&mut c).enumerate() {
        let docstring = i == 0 && n.kind() == "expression_statement" && n.named_child(0).is_some_and(|s| s.kind() == "string");
        if docstring || matches!(n.kind(), "import_statement" | "import_from_statement" | "future_import_statement") {
            end = n.end_byte();
        }
    }
    line_end(src, end)
}

/// The start of the line after the one `at` is in.
fn line_end(src: &str, at: usize) -> usize {
    if at == 0 {
        return 0;
    }
    src[at..].find('\n').map_or(src.len(), |i| at + i + 1)
}

/// Adds `from module import name` unless the file has it. `(module, "")` is `import module`.
pub fn import(src: &str, module: &str, name: &str) -> String {
    if name.is_empty() {
        let line = format!("import {module}");
        return if src.lines().any(|l| l.trim_end() == line) { src.into() } else { insert_import(src, &line) };
    }
    let head = format!("from {module} import ");
    let mut at = 0;
    for l in src.split_inclusive('\n') {
        if let Some(names) = l.strip_prefix(&head) {
            let plain = names.split('#').next().unwrap_or(names).trim_end();
            if plain.trim_matches(['(', ')']).split(',').any(|n| n.trim() == name) {
                return src.into();
            }
            // One line without brackets or a comment takes one more name.
            if !names.contains(['(', '#', '\\', '*']) && !names.contains(" as ") {
                let mut all: Vec<&str> = plain.split(',').map(str::trim).collect();
                let sorted = all.is_sorted();
                all.push(name);
                if sorted {
                    all.sort_unstable();
                }
                let line = format!("{head}{}", all.join(", "));
                if line.len() <= 100 {
                    let ending = &l[l.trim_end_matches(['\r', '\n']).len()..];
                    return format!("{}{line}{ending}{}", &src[..at], &src[at + l.len()..]);
                }
            }
        }
        at += l.len();
    }
    insert_import(src, &format!("{head}{name}"))
}

fn insert_import(src: &str, line: &str) -> String {
    let at = after_imports(src);
    let gap = if at == 0 && !src.is_empty() { "\n\n" } else { "" };
    let start = if at > 0 && !src[..at].ends_with('\n') { "\n" } else { "" };
    format!("{}{start}{line}\n{gap}{}", &src[..at], &src[at..])
}

/// `body` after everything else, two empty lines apart.
pub fn append(src: &str, body: &str) -> String {
    if src.trim().is_empty() {
        return body.into();
    }
    format!("{}\n\n\n{body}", src.trim_end())
}

/// `lines` with the same indent after the statement around byte `at`.
pub fn after_statement(src: &str, at: usize, lines: &str) -> String {
    let Some(tree) = ts::parse(src) else { return append(src, lines) };
    let mut n = tree.root_node().descendant_for_byte_range(at, at).unwrap_or(tree.root_node());
    while let Some(p) = n.parent() {
        if matches!(n.kind(), "expression_statement" | "assignment") && matches!(p.kind(), "module" | "block") {
            break;
        }
        n = p;
    }
    let start = src[..n.start_byte()].rfind('\n').map_or(0, |i| i + 1);
    let indent: String = src[start..].chars().take_while(|c| *c == ' ' || *c == '\t').collect();
    let end = line_end(src, n.end_byte());
    let gap = if end == src.len() && !src.ends_with('\n') { "\n" } else { "" };
    let text: String = lines.lines().map(|l| format!("{indent}{l}\n")).collect();
    format!("{}{gap}{text}{}", &src[..end], &src[end..])
}

/// The calls of `name` (`include_router`, `path`): where each starts and its text.
pub fn calls(src: &str, name: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    if let Some(tree) = ts::parse(src) {
        ts::walk(tree.root_node(), &mut |n| {
            if n.kind() == "call" && ts::call_name(n, src) == Some(name) {
                out.push((n.start_byte(), ts::text(n, src).to_string()));
            }
        });
    }
    out.sort();
    out
}

/// The variable at the top level a call of `name` is assigned to, and where the call is.
pub fn made_by(src: &str, name: &str) -> Option<(String, usize)> {
    let tree = ts::parse(src)?;
    let root = tree.root_node();
    let mut c = root.walk();
    let found = root.named_children(&mut c).find_map(|st| {
        let a = st.named_child(0).filter(|a| a.kind() == "assignment")?;
        let (left, right) = (a.child_by_field_name("left")?, a.child_by_field_name("right")?);
        (left.kind() == "identifier" && right.kind() == "call" && ts::call_name(right, src) == Some(name)).then(|| (ts::text(left, src).to_string(), right.start_byte()))
    });
    found
}
