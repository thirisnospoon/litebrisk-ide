//! Intentions that write the expression at the caret another way with the same meaning:
//! Flip a comparison, De Morgan's laws, the other quotes of a string.

use crate::intentions::{negate, src, Intention};
use tree_sitter::Node;

pub(crate) fn rewrites(n: Node, text: &str, byte: usize) -> Vec<Intention> {
    let mut out = Vec::new();
    let mut offer = |label: String, node: Node, new: String| out.push(Intention { label, edits: vec![(node.byte_range(), new)] });
    // The operator at the caret: the nearest, not one of a call around it.
    let mut at = Some(n);
    while let Some(e) = at.filter(|e| !matches!(e.kind(), "argument_list" | "subscript" | "lambda" | "block" | "module")) {
        match e.kind() {
            "comparison_operator" => {
                if let Some((label, new)) = flip(e, text) {
                    offer(label, e, new);
                }
                break;
            }
            "boolean_operator" => break,
            _ => at = e.parent(),
        }
    }
    let mut at = Some(n);
    while let Some(e) = at.filter(|e| !matches!(e.kind(), "argument_list" | "subscript" | "lambda" | "block" | "module")) {
        if e.kind() == "boolean_operator" && e.parent().is_none_or(|p| p.kind() != "boolean_operator") {
            if let Some((node, new)) = de_morgan(e, text) {
                offer("Apply De Morgan's laws".into(), node, new);
            }
            break;
        }
        at = e.parent();
    }
    if let Some((node, new, quote)) = quotes(n, text, byte) {
        offer(if quote == '"' { "Use double quotes" } else { "Use single quotes" }.into(), node, new);
    }
    out
}

/// `a < b` → `b > a`, with the label that shows both operators.
fn flip(e: Node, text: &str) -> Option<(String, String)> {
    if e.named_child_count() != 2 {
        return None;
    }
    let (a, b) = (e.named_child(0)?, e.named_child(1)?);
    let gap = &text[a.end_byte()..b.start_byte()];
    let op = gap.trim();
    let flipped = match op {
        "<" => ">",
        ">" => "<",
        "<=" => ">=",
        ">=" => "<=",
        "==" | "!=" => op,
        _ => return None,
    };
    let label = if op == flipped { format!("Flip '{op}'") } else { format!("Flip '{op}' to '{flipped}'") };
    Some((label, format!("{}{}{}", src(b, text), gap.replacen(op, flipped, 1), src(a, text))))
}

/// The operands joined by the outermost operator of `e`, and that operator.
fn operands<'t>(e: Node<'t>, text: &str) -> Option<(Vec<Node<'t>>, &'static str)> {
    let op_of = |e: Node| match e.child_by_field_name("operator").map(|o| src(o, text)) {
        Some("and") => Some("and"),
        Some("or") => Some("or"),
        _ => None,
    };
    let op = op_of(e)?;
    let mut out = vec![e.child_by_field_name("right")?];
    let mut left = e.child_by_field_name("left")?;
    while left.kind() == "boolean_operator" && op_of(left) == Some(op) {
        out.push(left.child_by_field_name("right")?);
        left = left.child_by_field_name("left")?;
    }
    out.push(left);
    out.reverse();
    Some((out, op))
}

/// `a and not b` → `not (not a or b)`, and `not (a and b)` → `not a or not b`. Only where the
/// value is a condition: `a or b` gives one of them, the other form gives True or False.
fn de_morgan<'t>(e: Node<'t>, text: &str) -> Option<(Node<'t>, String)> {
    let (parts, op) = operands(e, text)?;
    // A comment between the operands has no place in one expression.
    if src(e, text).contains('#') {
        return None;
    }
    let other = if op == "and" { "or" } else { "and" };
    // `not` binds tighter than both; `and` inside `or` needs no brackets, the other way does.
    let part = |p: &Node| {
        let s = negate(*p, text);
        // The negation of `not (a or b)` is `a or b`, in the brackets it had.
        if p.kind() == "conditional_expression" || p.kind() == "lambda" { format!("not ({})", src(*p, text)) } else { s }
    };
    let joined = parts.iter().map(part).collect::<Vec<_>>().join(&format!(" {other} "));
    let mut outer = e;
    while let Some(p) = outer.parent().filter(|p| p.kind() == "parenthesized_expression") {
        outer = p;
    }
    let not = outer.parent().filter(|p| p.kind() == "not_operator");
    if let Some(not) = not {
        let inside = not.parent().is_some_and(|p| p.kind() == "boolean_operator" && !(p.child_by_field_name("operator").map(|o| src(o, text)) == Some("or") && other == "and"));
        return Some((not, if inside { format!("({joined})") } else { joined }));
    }
    let holder = outer.parent()?;
    let condition = match holder.kind() {
        "if_statement" | "elif_clause" | "while_statement" => holder.child_by_field_name("condition") == Some(outer),
        "assert_statement" => holder.named_child(0) == Some(outer),
        "if_clause" => true,
        "conditional_expression" => holder.named_child(1) == Some(outer),
        _ => false,
    };
    condition.then(|| (e, format!("not ({joined})")))
}

/// The string at the caret in the other quotes, when nothing in it has to change but them.
fn quotes<'t>(n: Node<'t>, text: &str, byte: usize) -> Option<(Node<'t>, String, char)> {
    let mut s = n;
    while s.kind() != "string" {
        // Not from inside `{…}` of an f-string.
        if !matches!(s.kind(), "string_start" | "string_content" | "string_end" | "escape_sequence" | "escape_interpolation") {
            return None;
        }
        s = s.parent()?;
    }
    let mut above = s.parent();
    while let Some(p) = above.filter(|p| p.kind() != "interpolation" && !p.kind().ends_with("statement")) {
        above = p.parent();
    }
    if byte < s.start_byte() || above.is_some_and(|p| p.kind() == "interpolation") {
        return None;
    }
    let whole = src(s, text);
    let open = whole.find(['"', '\''])?;
    let old = whole[open..].chars().next()?;
    let new = if old == '"' { '\'' } else { '"' };
    let triple = whole[open..].len() >= 6 && whole[open..].starts_with(&old.to_string().repeat(3));
    let width = if triple { 3 } else { 1 };
    let body = whole.get(open + width..whole.len().checked_sub(width)?)?;
    if body.contains(new) || body.contains('\\') && body.contains(old) {
        return None;
    }
    let q = new.to_string().repeat(width);
    Some((s, format!("{}{q}{body}{q}", &whole[..open]), new))
}

#[cfg(test)]
mod tests {
    use crate::intentions_at;

    fn run(text: &str, at: &str, label: &str) -> Option<String> {
        let tree = crate::parse_full(crate::Lang::Python, text, None).unwrap();
        let i = intentions_at(&tree, text, text.find(at).unwrap()).into_iter().find(|i| i.label.starts_with(label))?;
        let mut out = text.to_string();
        for (r, new) in i.edits {
            out.replace_range(r, &new);
        }
        Some(out)
    }

    #[test]
    fn flipped() {
        assert_eq!(run("if a.b < len(c): ...\n", "<", "Flip '<' to '>'").unwrap(), "if len(c) > a.b: ...\n");
        assert_eq!(run("x = None==a\n", "==", "Flip '=='").unwrap(), "x = a==None\n");
        assert_eq!(run("if жук >= 'я': ...\n", "жук", "Flip").unwrap(), "if 'я' <= жук: ...\n");
        assert!(run("x = a in b\n", "in", "Flip").is_none() && run("x = 1 < a < 2\n", "<", "Flip").is_none());
        // Not the comparison around the call the caret is in.
        assert!(run("x = f(a, b) < 2\n", "a,", "Flip").is_none());
    }

    #[test]
    fn de_morgan() {
        let f = |t: &str, at: &str| run(t, at, "Apply De Morgan");
        assert_eq!(f("if a and not b and c == 1: ...\n", "and").unwrap(), "if not (not a or b or c != 1): ...\n");
        assert_eq!(f("x = not (a or b)\n", "or").unwrap(), "x = not a and not b\n");
        assert_eq!(f("x = c and not (a and b)\n", "a and b").unwrap(), "x = c and (not a or not b)\n");
        assert_eq!(f("x = c or not (a or b)\n", "a or").unwrap(), "x = c or not a and not b\n");
        assert_eq!(f("while a or (b and c): ...\n", "or").unwrap(), "while not (not a and not (b and c)): ...\n");
        // The value may be one of the operands.
        assert!(f("x = a or b\n", "or").is_none() && f("f(a or b)\n", "or").is_none());
        assert!(f("if (a  # one\n    or b): ...\n", "or").is_none());
    }

    #[test]
    fn quotes() {
        assert_eq!(run("x = rb'a\\d'\n", "a", "Use double").unwrap(), "x = rb\"a\\d\"\n");
        assert_eq!(run("x = f\"{a} b\"\n", "b\"", "Use single").unwrap(), "x = f'{a} b'\n");
        assert_eq!(run("x = '''a\nb'''\n", "a", "Use double").unwrap(), "x = \"\"\"a\nb\"\"\"\n");
        assert_eq!(run("x = ''\n", "''", "Use double").unwrap(), "x = \"\"\n");
        assert!(run("x = 'say \"hi\"'\n", "say", "Use").is_none() && run("x = 'it\\'s'\n", "it", "Use").is_none());
        assert!(run("x = f\"{d['a']}\"\n", "a'", "Use").is_none() && run("x = f\"{d['a']}b\"\n", "b\"", "Use").is_none());
    }
}
