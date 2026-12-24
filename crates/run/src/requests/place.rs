//! Where a function or a class that the server named is in the text of its file now: the file
//! may have changed since the server read it.

use syntax::Lang;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    /// The line of its `def` or `class`, from 0.
    pub line: usize,
    /// The first line of a function that runs when it is called.
    pub first: Option<usize>,
}

/// The definition with the qualified name `name` (`Books.get`, `create_app.<locals>.index`);
/// of several the one nearest to `near`, a 1-based line.
pub fn find(text: &str, name: &str, near: usize) -> Option<Found> {
    with_definition(text, name, near, |node| Found { line: name_row(node), first: first_line(node) })
}

/// The line (from 0) of a field of the class `name`, or of a parameter of the function; the
/// definition's own when it is not there.
pub fn field(text: &str, name: &str, field: &str, near: usize) -> Option<usize> {
    with_definition(text, name, near, |node| {
        let of_class = node.kind() == "class_definition";
        let within = node.child_by_field_name(if of_class { "body" } else { "parameters" });
        let Some(within) = within else { return name_row(node) };
        let named = |n: syntax::Node| text.get(n.byte_range()) == Some(field);
        let mut c = within.walk();
        let found = within.named_children(&mut c).find_map(|child| {
            if of_class {
                let left = child.named_child(0)?.child_by_field_name("left")?;
                return named(left).then(|| child.start_position().row);
            }
            let name = child.child_by_field_name("name").or_else(|| child.named_child(0)).unwrap_or(child);
            named(name).then(|| child.start_position().row)
        });
        found.unwrap_or_else(|| name_row(node))
    })
}

fn name_row(node: syntax::Node) -> usize {
    node.child_by_field_name("name").unwrap_or(node).start_position().row
}

fn with_definition<T>(text: &str, name: &str, near: usize, take: impl Fn(syntax::Node) -> T) -> Option<T> {
    let wanted: Vec<&str> = name.split('.').filter(|p| *p != "<locals>").collect();
    let tree = syntax::parse_full(Lang::Python, text, None)?;
    let mut cursor = tree.walk();
    // The definitions around the cursor: their names, and how deep in the tree they are.
    let mut around: Vec<(&str, usize)> = Vec::new();
    let mut depth = 0;
    let mut best: Option<(usize, T)> = None;
    loop {
        let node = cursor.node();
        if matches!(node.kind(), "function_definition" | "class_definition") {
            around.push((node.child_by_field_name("name").and_then(|n| text.get(n.byte_range())).unwrap_or_default(), depth));
            if around.iter().map(|a| a.0).eq(wanted.iter().copied()) {
                let far = (name_row(node) + 1).abs_diff(near);
                if best.as_ref().is_none_or(|b| far < b.0) {
                    best = Some((far, take(node)));
                }
            }
        }
        if cursor.goto_first_child() {
            depth += 1;
            continue;
        }
        loop {
            around.pop_if(|a| a.1 == depth);
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return best.map(|b| b.1);
            }
            depth -= 1;
        }
    }
}

/// Past the documentation and what only declares.
fn first_line(node: syntax::Node) -> Option<usize> {
    if node.kind() != "function_definition" {
        return None;
    }
    let body = node.child_by_field_name("body")?;
    let mut c = body.walk();
    let statements: Vec<_> = body.named_children(&mut c).filter(|n| !matches!(n.kind(), "comment" | "global_statement" | "nonlocal_statement")).collect();
    let is_doc = |n: &syntax::Node| n.kind() == "expression_statement" && n.named_child(0).is_some_and(|s| s.kind() == "string");
    let first = match statements.as_slice() {
        [doc, next, ..] if is_doc(doc) => next,
        [first, ..] => first,
        [] => return None,
    };
    Some(first.start_position().row)
}
