//! Changes to a Python file made in several steps, and imports that only type checkers read.

use crate::facts::{Facts, MODULE};
use std::ops::Range;

pub(crate) type Edit = (Range<usize>, String);

/// `change` of the text with `\n` line ends and without a byte order mark, which come back after
/// it. None when it gives nothing new, the line ends are mixed, or the result does not parse.
pub(crate) fn rewritten(text: &str, change: impl FnOnce(&str) -> Option<String>) -> Option<String> {
    let bare = text.strip_prefix('\u{feff}').unwrap_or(text);
    let crlf = bare.contains("\r\n");
    if crlf && bare.matches('\n').count() != bare.matches("\r\n").count() {
        return None;
    }
    let lf = if crlf { bare.replace("\r\n", "\n") } else { bare.to_string() };
    let new = change(&lf).filter(|n| *n != lf)?;
    if syntax::parse_full(syntax::Lang::Python, &new, None)?.root_node().has_error() {
        return None;
    }
    let new = if crlf { new.replace('\n', "\r\n") } else { new };
    Some(if bare.len() < text.len() { format!("\u{feff}{new}") } else { new })
}

pub(crate) fn apply(text: &str, mut edits: Vec<Edit>) -> String {
    edits.sort_by_key(|e| (e.0.start, e.0.end));
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (r, new) in edits {
        out.push_str(&text[at..r.start.max(at)]);
        out.push_str(&new);
        at = r.end.max(at);
    }
    out + &text[at..]
}

/// Whether annotations are not worked out when the file runs: names in them need no quotes.
pub(crate) fn future_annotations(text: &str) -> bool {
    text.lines().any(|l| l.starts_with("from __future__ import") && l.contains("annotations"))
}

/// `text` with the import statements `lines` under `if TYPE_CHECKING:` at its top.
pub(crate) fn typing_imports(text: &str, lines: &[String], project: &dyn Fn(&str) -> bool) -> Option<String> {
    if lines.is_empty() {
        return Some(text.to_string());
    }
    let tree = syntax::parse_full(syntax::Lang::Python, text, None)?;
    let facts = Facts::of(&tree, text);
    let root = tree.root_node();
    let mut c = root.walk();
    let block = root.named_children(&mut c).filter(|n| n.kind() == "if_statement").find_map(|n| {
        let condition = text.get(n.child_by_field_name("condition")?.byte_range())?;
        let first = n.child_by_field_name("consequence")?.named_child(0)?;
        // `if TYPE_CHECKING: import x` on one line has no place for more.
        let own_line = first.start_position().row > n.start_position().row;
        (matches!(condition, "TYPE_CHECKING" | "typing.TYPE_CHECKING") && own_line).then_some(first)
    });
    if let Some(first) = block {
        let indent = " ".repeat(first.start_position().column);
        let new: String = lines.iter().map(|l| format!("{l}\n{indent}")).collect();
        return Some(apply(text, vec![(first.start_byte()..first.start_byte(), new)]));
    }
    let known = facts.imports.iter().any(|i| i.bound == "TYPE_CHECKING" && i.owner == MODULE);
    let text = match known {
        true => text.to_string(),
        false => apply(text, vec![index::imports::place(text, "from typing import TYPE_CHECKING", project)]),
    };
    // After the imports at the top, which now has one at least.
    let tree = syntax::parse_full(syntax::Lang::Python, &text, None)?;
    let root = tree.root_node();
    let mut c = root.walk();
    let is_import = |k: &str| matches!(k, "import_statement" | "import_from_statement" | "future_import_statement");
    let mut last = None;
    for (i, n) in root.named_children(&mut c).filter(|n| n.kind() != "comment").enumerate() {
        match n.kind() {
            k if is_import(k) => last = Some(n.end_byte()),
            "expression_statement" if i == 0 => {}
            _ => break,
        }
    }
    let at = text[last?..].find('\n').map_or(text.len(), |i| last.unwrap_or(0) + i + 1);
    let gap = if text[..at].ends_with('\n') { "" } else { "\n" };
    let body: String = lines.iter().map(|l| format!("    {l}\n")).collect();
    let after = if text[at..].starts_with('\n') || text[at..].is_empty() { "" } else { "\n" };
    Some(format!("{}{gap}\nif TYPE_CHECKING:\n{body}{after}{}", &text[..at], &text[at..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(text: &str) -> String {
        typing_imports(text, &["from a import B".into()], &|m| m == "a").unwrap()
    }

    #[test]
    fn imports_for_type_checkers() {
        assert_eq!(with("\"\"\"Doc.\"\"\"\nimport os\n\nx = 1\n"), "\"\"\"Doc.\"\"\"\nimport os\nfrom typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from a import B\n\nx = 1\n");
        assert_eq!(with("from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    import c\n"), "from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    from a import B\n    import c\n");
        assert_eq!(with("x = 1\n"), "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from a import B\n\nx = 1\n");
    }

    #[test]
    fn line_ends_and_the_byte_order_mark_stay() {
        let up = |t: &str| Some(t.replace("a = 1\n", "a = 2\nb = 3\n"));
        assert_eq!(rewritten("\u{feff}a = 1\r\nc = 1\r\n", up).unwrap(), "\u{feff}a = 2\r\nb = 3\r\nc = 1\r\n");
        assert_eq!(rewritten("a = 1\r\nc = 1\n", up), None);
        assert_eq!(rewritten("c = 1\n", up), None);
        assert_eq!(rewritten("a = 1\n", |t| Some(t.replace('1', "("))), None);
    }
}
