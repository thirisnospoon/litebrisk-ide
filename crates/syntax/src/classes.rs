//! Class refactorings: Pull Members Up, Push Members Down, Extract Superclass and Copy Class.
//! Like `signature`, text in and byte edits out: the caller finds the classes in other files
//! (imports, ty) and applies the edits. Two building blocks do the work: taking members out
//! of a class body and putting them into another one, re-indented.

use std::ops::Range;
use tree_sitter::{Node, Tree};

pub type Edit = (Range<usize>, String);

fn src<'a>(n: Node, text: &'a str) -> &'a str {
    text.get(n.byte_range()).unwrap_or("")
}

// Byte-wise, so a position inside a character cannot panic.
fn line_start(text: &str, b: usize) -> usize {
    let b = b.min(text.len());
    text.as_bytes()[..b].iter().rposition(|&c| c == b'\n').map_or(0, |i| i + 1)
}

/// The byte after the newline ending the line that holds `b` (the text's end without one).
fn line_end(text: &str, b: usize) -> usize {
    let b = b.min(text.len());
    text.as_bytes()[b..].iter().position(|&c| c == b'\n').map_or(text.len(), |i| b + i + 1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberKind {
    Method,
    Attribute,
    Class,
}

/// A statement of a class body that defines a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub name: String,
    pub kind: MemberKind,
    /// Whole lines: decorators and the comment lines right above it included.
    pub range: Range<usize>,
}

/// A `class` statement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Class {
    pub name: String,
    pub name_range: Range<usize>,
    /// Whole lines, decorators included.
    pub range: Range<usize>,
    /// The indentation of the `class` line.
    pub indent: String,
    /// The positional bases as written (`Base`, `mod.Base`, `Generic[T]`).
    pub bases: Vec<String>,
    /// Keyword arguments as written (`metaclass=Meta`).
    pub keywords: Vec<String>,
    /// The parenthesized bases, parentheses included.
    pub args_range: Option<Range<usize>>,
    /// Where `(Base)` goes when the class has no parentheses.
    pub bases_insert: usize,
    /// The indentation of the body's statements.
    pub body_indent: String,
    /// The body is on the `class` line (`class A: pass`).
    pub one_line: bool,
    pub members: Vec<Member>,
    /// The lines of a lone `pass` or `...` (beside a docstring): new members replace it.
    pub placeholder: Option<Range<usize>>,
    /// The byte after the last line of the body.
    pub body_end: usize,
    /// The body's statements other than comments and the docstring, as line ranges.
    pub statements: Vec<Range<usize>>,
}

impl Class {
    pub fn member(&self, name: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.name == name)
    }

    /// The names of the members, in order.
    pub fn member_names(&self) -> Vec<String> {
        self.members.iter().map(|m| m.name.clone()).collect()
    }

    /// The member whose lines hold `byte`.
    pub fn member_at(&self, byte: usize) -> Option<&Member> {
        self.members.iter().find(|m| m.range.start <= byte && byte < m.range.end)
    }
}

fn docstring(n: Node) -> bool {
    n.kind() == "expression_statement" && n.named_child(0).is_some_and(|s| s.kind() == "string")
}

fn member_of(n: Node, text: &str) -> Option<(String, MemberKind)> {
    let def = if n.kind() == "decorated_definition" { n.child_by_field_name("definition")? } else { n };
    match def.kind() {
        "function_definition" => Some((src(def.child_by_field_name("name")?, text).to_string(), MemberKind::Method)),
        "class_definition" => Some((src(def.child_by_field_name("name")?, text).to_string(), MemberKind::Class)),
        "expression_statement" => {
            let a = def.named_child(0).filter(|a| a.kind() == "assignment")?;
            let left = a.child_by_field_name("left").filter(|l| l.kind() == "identifier")?;
            Some((src(left, text).to_string(), MemberKind::Attribute))
        }
        _ => None,
    }
}

fn class_of(node: Node, text: &str) -> Option<Class> {
    let outer = node.parent().filter(|p| p.kind() == "decorated_definition").unwrap_or(node);
    let name = node.child_by_field_name("name")?;
    let start = line_start(text, outer.start_byte());
    let range = start..line_end(text, outer.end_byte().saturating_sub(1).max(outer.start_byte()));
    let indent = text[start..outer.start_byte()].to_string();
    let (mut bases, mut keywords) = (Vec::new(), Vec::new());
    let args = node.child_by_field_name("superclasses");
    if let Some(a) = args {
        let mut w = a.walk();
        for c in a.named_children(&mut w) {
            match c.kind() {
                "comment" => {}
                "keyword_argument" | "dictionary_splat" => keywords.push(src(c, text).to_string()),
                _ => bases.push(src(c, text).to_string()),
            }
        }
    }
    let bases_insert = node.child_by_field_name("type_parameters").map_or(name.end_byte(), |t| t.end_byte());
    let body = node.child_by_field_name("body")?;
    let one_line = body.start_position().row == node.start_position().row;
    let kids: Vec<Node> = {
        let mut w = body.walk();
        body.named_children(&mut w).collect()
    };
    let body_indent = match kids.iter().find(|k| k.kind() != "comment") {
        Some(k) if !one_line => text[line_start(text, k.start_byte())..k.start_byte()].to_string(),
        _ => format!("{indent}    "),
    };
    let mut members = Vec::new();
    let mut statements = Vec::new();
    let lines_of = |n: &Node| line_start(text, n.start_byte())..line_end(text, n.end_byte().saturating_sub(1).max(n.start_byte()));
    for (i, k) in kids.iter().enumerate() {
        if k.kind() == "comment" || (i == 0 && docstring(*k)) || (docstring(*k) && kids[..i].iter().all(|p| p.kind() == "comment")) {
            continue;
        }
        let mut r = lines_of(k);
        statements.push(r.clone());
        if let Some((name, kind)) = member_of(*k, text) {
            // The comments right above it go with it.
            let mut j = i;
            while j > 0 {
                let p = kids[j - 1];
                if p.kind() != "comment" || p.end_position().row + 1 != kids[j].start_position().row {
                    break;
                }
                if text[line_start(text, p.start_byte())..p.start_byte()].trim().is_empty() {
                    r.start = line_start(text, p.start_byte());
                }
                j -= 1;
            }
            members.push(Member { name, kind, range: r });
        }
    }
    let placeholder = match &statements[..] {
        [only]
            if kids.iter().any(|k| {
                lines_of(k) == *only
                    && (k.kind() == "pass_statement" || k.kind() == "expression_statement" && k.named_child(0).is_some_and(|e| e.kind() == "ellipsis"))
            }) =>
        {
            Some(only.clone())
        }
        _ => None,
    };
    let body_end = kids.last().map_or(range.end, |k| lines_of(k).end);
    Some(Class {
        name: src(name, text).to_string(),
        name_range: name.byte_range(),
        range,
        indent,
        bases,
        keywords,
        args_range: args.map(|a| a.byte_range()),
        bases_insert,
        body_indent,
        one_line,
        members,
        placeholder,
        body_end,
        statements,
    })
}

/// The innermost class around `byte` (a decorator line counts as its class).
pub fn class_at(tree: &Tree, text: &str, byte: usize) -> Option<Class> {
    let mut n = tree.root_node().descendant_for_byte_range(byte, byte);
    while let Some(c) = n {
        if c.kind() == "class_definition" {
            return class_of(c, text);
        }
        if c.kind() == "decorated_definition" {
            if let Some(d) = c.child_by_field_name("definition").filter(|d| d.kind() == "class_definition") {
                return class_of(d, text);
            }
        }
        n = c.parent();
    }
    None
}

/// Every class in the module, nested ones included, in order.
pub fn classes(tree: &Tree, text: &str) -> Vec<Class> {
    let mut out = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        if n.kind() == "class_definition" {
            out.extend(class_of(n, text));
        }
        let mut w = n.walk();
        let kids: Vec<Node> = n.children(&mut w).collect();
        stack.extend(kids.into_iter().rev());
    }
    out
}

/// The top-level class named `name`.
pub fn top_class(tree: &Tree, text: &str, name: &str) -> Option<Class> {
    classes(tree, text).into_iter().find(|c| c.indent.is_empty() && c.name == name)
}

/// The simple name a base is written with: `Base`, `mod.Base` → `Base`, `Generic[T]` → `Generic`.
pub fn base_name(base: &str) -> &str {
    let b = base.split('[').next().unwrap_or(base).trim();
    b.rsplit('.').next().unwrap_or(b)
}

const KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else", "except", "finally", "for",
    "from", "global", "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while", "with", "yield",
];

pub fn is_identifier(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(|f| f == '_' || f.is_alphabetic()) && c.all(|x| x == '_' || x.is_alphanumeric()) && !KEYWORDS.contains(&s)
}

/// Member names as typed: separated by commas or spaces.
pub fn parse_members(q: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in q.split(|c: char| c == ',' || c.is_whitespace()).filter(|s| !s.is_empty()) {
        if !out.iter().any(|o| o == n) {
            out.push(n.to_string());
        }
    }
    out
}

/// The lines of `block` moved from the indentation `from` to `to`; blank lines stay empty.
fn reindent(block: &str, from: &str, to: &str) -> String {
    let mut out = String::new();
    for line in block.split_inclusive('\n') {
        let (body, nl) = match line.strip_suffix('\n') {
            Some(b) => (b, "\n"),
            None => (line, ""),
        };
        if body.trim().is_empty() {
            out.push_str(nl);
        } else if let Some(rest) = body.strip_prefix(from) {
            out.push_str(to);
            out.push_str(rest);
            out.push_str(nl);
        } else {
            out.push_str(line);
        }
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// A member's text and kind, taken from its class, for `insert_members`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub name: String,
    pub kind: MemberKind,
    /// Whole lines at the indentation of `indent`.
    pub text: String,
    pub indent: String,
}

pub fn blocks(text: &str, c: &Class, names: &[String]) -> Result<Vec<Block>, String> {
    names
        .iter()
        .map(|n| {
            let m = c.member(n).ok_or_else(|| format!("'{n}' is not a member of '{}'", c.name))?;
            let mut t = text[m.range.clone()].to_string();
            if !t.ends_with('\n') {
                t.push('\n');
            }
            Ok(Block { name: n.clone(), kind: m.kind, text: t, indent: c.body_indent.clone() })
        })
        .collect()
}

/// The blocks as one piece at `indent`: methods and classes apart by a blank line.
fn joined(blocks: &[Block], indent: &str) -> String {
    let mut out = String::new();
    for (i, b) in blocks.iter().enumerate() {
        if i > 0 && (b.kind != MemberKind::Attribute || blocks[i - 1].kind != MemberKind::Attribute) {
            out.push('\n');
        }
        out.push_str(&reindent(&b.text, &b.indent, indent));
    }
    out
}

/// Takes the members `names` out of the class body; a body left empty gets `pass`.
pub fn remove_members(text: &str, c: &Class, names: &[String]) -> Vec<Edit> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for m in c.members.iter().filter(|m| names.contains(&m.name)) {
        let mut r = m.range.clone();
        if r.end < c.body_end {
            // The blank lines after it, when more of the body follows.
            while r.end < c.body_end && text[r.end..line_end(text, r.end)].trim().is_empty() {
                r.end = line_end(text, r.end);
            }
        } else {
            // The last statement: the blank lines before it instead.
            while r.start > 0 {
                let p = line_start(text, r.start - 1);
                if p <= c.range.start || !text[p..r.start].trim().is_empty() {
                    break;
                }
                r.start = p;
            }
        }
        ranges.push(r);
    }
    ranges.sort_by_key(|r| r.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for r in ranges {
        match merged.last_mut() {
            Some(l) if r.start <= l.end => l.end = l.end.max(r.end),
            _ => merged.push(r),
        }
    }
    let left = c.statements.iter().any(|s| !merged.iter().any(|m| m.start <= s.start && s.end <= m.end));
    let mut edits: Vec<Edit> = merged.into_iter().map(|r| (r, String::new())).collect();
    if !left {
        if let Some(first) = edits.first_mut() {
            first.1 = format!("{}pass\n", c.body_indent);
        }
    }
    edits
}

/// Puts the blocks at the end of the class body (in place of a lone `pass`).
pub fn insert_members(text: &str, c: &Class, blocks: &[Block]) -> Result<Edit, String> {
    if c.one_line {
        return Err(format!("Put the body of '{}' on its own lines first", c.name));
    }
    let body = joined(blocks, &c.body_indent);
    if let Some(p) = &c.placeholder {
        return Ok((p.clone(), body));
    }
    let last_is_attr = c.members.last().is_some_and(|m| m.range.end == c.body_end && m.kind == MemberKind::Attribute);
    let first_is_attr = blocks.first().is_some_and(|b| b.kind == MemberKind::Attribute);
    let gap = if last_is_attr && first_is_attr { "" } else { "\n" };
    let nl = if c.body_end == text.len() && !text.ends_with('\n') { "\n" } else { "" };
    Ok((c.body_end..c.body_end, format!("{nl}{gap}{body}")))
}

/// The names used as `self.x` or `cls.x` in `t` (a rough scan, for warnings).
fn self_names(t: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for pre in ["self.", "cls."] {
        let mut from = 0;
        while let Some(i) = t[from..].find(pre) {
            let at = from + i;
            let ok = at == 0 || !t[..at].chars().next_back().is_some_and(|c| c == '_' || c.is_alphanumeric() || c == '.');
            let rest = &t[at + pre.len()..];
            let name: String = rest.chars().take_while(|c| *c == '_' || c.is_alphanumeric()).collect();
            if ok && !name.is_empty() && !out.contains(&name) {
                out.push(name);
            }
            from = at + pre.len();
        }
    }
    out
}

/// What a class refactoring changes: edits in the class's own file, edits in the other file
/// (the base or the new home), and what the user should check.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub edits: Vec<Edit>,
    pub other: Vec<Edit>,
    pub warnings: Vec<String>,
}

fn check_names(c: &Class, names: &[String]) -> Result<(), String> {
    if names.is_empty() {
        return Err("Name the members, separated by commas".into());
    }
    match names.iter().find(|n| c.member(n).is_none()) {
        Some(n) => Err(format!("'{n}' is not a member of '{}'", c.name)),
        None => Ok(()),
    }
}

/// Pull Members Up: `names` go from `sub` to `base`. `same_file`: both in `text`, and
/// `base_text` is `text` too.
pub fn pull_up(text: &str, sub: &Class, names: &[String], base_text: &str, base: &Class, same_file: bool) -> Result<Plan, String> {
    check_names(sub, names)?;
    if let Some(n) = names.iter().find(|n| base.member(n).is_some()) {
        return Err(format!("'{}' already has '{n}'", base.name));
    }
    if same_file && (base.range.start < sub.range.end && sub.range.start < base.range.end) {
        return Err(format!("'{}' and '{}' are nested in each other", base.name, sub.name));
    }
    let moved = blocks(text, sub, names)?;
    let mut warnings = Vec::new();
    for b in &moved {
        for n in self_names(&b.text) {
            if !names.contains(&n) && sub.member(&n).is_some() && base.member(&n).is_none() {
                warnings.push(format!("'{}' uses '{n}', which stays in '{}'", b.name, sub.name));
            }
        }
    }
    let insert = insert_members(base_text, base, &moved)?;
    let mut plan = Plan { edits: remove_members(text, sub, names), other: Vec::new(), warnings };
    if same_file {
        plan.edits.push(insert);
    } else {
        plan.other.push(insert);
    }
    Ok(plan)
}

/// Push Members Down: `names` go from `base` into each subclass that does not define them
/// itself. Returns the base file's edits and each subclass's edits, in the order given.
pub fn push_down(text: &str, base: &Class, names: &[String], subs: &[(&str, &Class)]) -> Result<(Plan, Vec<Vec<Edit>>), String> {
    check_names(base, names)?;
    if subs.is_empty() {
        return Err(format!("No subclasses of '{}' found", base.name));
    }
    let moved = blocks(text, base, names)?;
    let mut warnings = Vec::new();
    for m in base.members.iter().filter(|m| !names.contains(&m.name)) {
        for n in self_names(&text[m.range.clone()]) {
            if names.contains(&n) {
                warnings.push(format!("'{}.{}' still uses '{n}'", base.name, m.name));
            }
        }
    }
    let mut per = Vec::new();
    for (t, s) in subs {
        let own: Vec<Block> = moved.iter().filter(|b| s.member(&b.name).is_none()).cloned().collect();
        for b in moved.iter().filter(|b| s.member(&b.name).is_some()) {
            warnings.push(format!("'{}' keeps its own '{}'", s.name, b.name));
        }
        per.push(if own.is_empty() { Vec::new() } else { vec![insert_members(t, s, &own)?] });
    }
    Ok((Plan { edits: remove_members(text, base, names), other: Vec::new(), warnings }, per))
}

/// Extract Superclass: `Name: a, b` as typed.
pub fn parse_extract(q: &str) -> (String, Vec<String>) {
    let (name, rest) = q.split_once(':').unwrap_or((q, ""));
    (name.trim().to_string(), parse_members(rest))
}

/// Extract Superclass: a new class `name` above `c` with the members `names` (possibly none)
/// and `c`'s bases; `c` then derives from it. `taken`: names the module already uses.
pub fn extract_superclass(text: &str, c: &Class, name: &str, names: &[String], taken: &[String]) -> Result<Vec<Edit>, String> {
    if !is_identifier(name) {
        return Err(format!("'{name}' is not a class name"));
    }
    if name == c.name || taken.iter().any(|t| t == name) {
        return Err(format!("'{name}' is already used in this module"));
    }
    if let Some(n) = names.iter().find(|n| c.member(n).is_none()) {
        return Err(format!("'{n}' is not a member of '{}'", c.name));
    }
    if c.one_line && !names.is_empty() {
        return Err(format!("Put the body of '{}' on its own lines first", c.name));
    }
    let moved = blocks(text, c, names)?;
    let inner = format!("{}    ", c.indent);
    let head = if c.bases.is_empty() { format!("{}class {name}:\n", c.indent) } else { format!("{}class {name}({}):\n", c.indent, c.bases.join(", ")) };
    let body = if moved.is_empty() { format!("{inner}pass\n") } else { joined(&moved, &inner) };
    let gap = if c.indent.is_empty() { "\n\n" } else { "\n" };
    let mut edits = vec![(c.range.start..c.range.start, format!("{head}{body}{gap}"))];
    let mut args = vec![name.to_string()];
    args.extend(c.keywords.iter().cloned());
    match &c.args_range {
        Some(r) => edits.push((r.clone(), format!("({})", args.join(", ")))),
        None => edits.push((c.bases_insert..c.bases_insert, format!("({name})"))),
    }
    edits.extend(remove_members(text, c, names));
    Ok(edits)
}

/// Copy Class: a copy of `c` named `name` right after it; inside it, the class's own name
/// becomes the new one.
pub fn copy_class(tree: &Tree, text: &str, c: &Class, name: &str, taken: &[String]) -> Result<Edit, String> {
    if !is_identifier(name) {
        return Err(format!("'{name}' is not a class name"));
    }
    if name == c.name || taken.iter().any(|t| t == name) {
        return Err(format!("'{name}' is already used in this module"));
    }
    let mut reps: Vec<Range<usize>> = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        if n.end_byte() <= c.range.start || n.start_byte() >= c.range.end {
            continue;
        }
        if n.kind() == "identifier" && src(n, text) == c.name && !crate::scope::is_member(n) {
            reps.push(n.byte_range());
        }
        let mut w = n.walk();
        stack.extend(n.children(&mut w));
    }
    reps.sort_by_key(|r| std::cmp::Reverse(r.start));
    let mut copy = text[c.range.clone()].to_string();
    for r in reps {
        copy.replace_range(r.start - c.range.start..r.end - c.range.start, name);
    }
    if !copy.ends_with('\n') {
        copy.push('\n');
    }
    let gap = if c.indent.is_empty() { "\n\n" } else { "\n" };
    let nl = if c.range.end == text.len() && !text.ends_with('\n') { "\n" } else { "" };
    Ok((c.range.end..c.range.end, format!("{nl}{gap}{copy}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(s: &str) -> Tree {
        crate::parse_full(crate::Lang::Python, s, None).unwrap()
    }

    fn apply(s: &str, mut edits: Vec<Edit>) -> String {
        edits.sort_by_key(|e| std::cmp::Reverse((e.0.start, e.0.end)));
        let mut out = s.to_string();
        for (r, t) in edits {
            out.replace_range(r, &t);
        }
        out
    }

    fn class(s: &str, name: &str) -> Class {
        classes(&tree(s), s).into_iter().find(|c| c.name == name).unwrap()
    }

    const TWO: &str = "class Base:\n    \"\"\"Doc.\"\"\"\n\n    def a(self):\n        return 1\n\n\nclass Sub(Base, metaclass=M):\n    x = 1\n\n    # helper\n    def b(self):\n        return self.c()\n\n    def c(self):\n        return 2\n";

    #[test]
    fn reads_a_class() {
        let c = class(TWO, "Sub");
        assert_eq!((c.bases.clone(), c.keywords.clone(), c.body_indent.as_str()), (vec!["Base".to_string()], vec!["metaclass=M".to_string()], "    "));
        assert_eq!(c.member_names(), ["x", "b", "c"]);
        assert!(TWO[c.member("b").unwrap().range.clone()].starts_with("    # helper\n"));
        let b = class(TWO, "Base");
        assert_eq!((b.member_names(), b.placeholder.is_none(), b.statements.len()), (vec!["a".to_string()], true, 1));
        assert_eq!(class_at(&tree(TWO), TWO, TWO.find("return 2").unwrap()).unwrap().name, "Sub");
        assert_eq!(base_name("mod.Generic[T]"), "Generic");
    }

    #[test]
    fn pulls_members_up_in_one_file() {
        let (sub, base) = (class(TWO, "Sub"), class(TWO, "Base"));
        let p = pull_up(TWO, &sub, &["b".into()], TWO, &base, true).unwrap();
        assert_eq!(p.warnings, ["'b' uses 'c', which stays in 'Sub'"]);
        assert_eq!(
            apply(TWO, p.edits),
            "class Base:\n    \"\"\"Doc.\"\"\"\n\n    def a(self):\n        return 1\n\n    # helper\n    def b(self):\n        return self.c()\n\n\nclass Sub(Base, metaclass=M):\n    x = 1\n\n    def c(self):\n        return 2\n"
        );
        // Everything up: the subclass keeps `pass`.
        let p = pull_up(TWO, &sub, &["x".into(), "b".into(), "c".into()], TWO, &base, true).unwrap();
        assert!(p.warnings.is_empty());
        let out = apply(TWO, p.edits);
        assert!(out.ends_with("class Sub(Base, metaclass=M):\n    pass\n"), "{out}");
        assert!(out.contains("        return 1\n\n    x = 1\n\n    # helper\n    def b(self):"), "{out}");
        assert!(!tree(&out).root_node().has_error());
        // A member the base already has.
        let s = "class B:\n    def a(self): pass\n\nclass S(B):\n    def a(self): pass\n";
        assert!(pull_up(s, &class(s, "S"), &["a".into()], s, &class(s, "B"), true).unwrap_err().contains("already has"));
    }

    #[test]
    fn pulls_up_into_another_file_and_a_pass_body() {
        let base_text = "class Base:\n    pass\n";
        let sub_text = "from base import Base\n\n\nclass Sub(Base):\n    def run(self):\n        if True:\n            return 1\n";
        let p = pull_up(sub_text, &class(sub_text, "Sub"), &["run".into()], base_text, &class(base_text, "Base"), false).unwrap();
        assert_eq!(apply(base_text, p.other), "class Base:\n    def run(self):\n        if True:\n            return 1\n");
        assert_eq!(apply(sub_text, p.edits), "from base import Base\n\n\nclass Sub(Base):\n    pass\n");
    }

    #[test]
    fn pushes_members_down() {
        let s = "class Base:\n    def a(self):\n        return 1\n\n    def b(self):\n        return self.a()\n\n\nclass One(Base):\n    pass\n\n\nclass Two(Base):\n    def a(self):\n        return 2\n";
        let (base, one, two) = (class(s, "Base"), class(s, "One"), class(s, "Two"));
        let (plan, per) = push_down(s, &base, &["a".into()], &[(s, &one), (s, &two)]).unwrap();
        assert_eq!(plan.warnings, ["'Base.b' still uses 'a'", "'Two' keeps its own 'a'"]);
        assert!(per[1].is_empty());
        let mut edits = plan.edits;
        edits.extend(per.into_iter().flatten());
        assert_eq!(
            apply(s, edits),
            "class Base:\n    def b(self):\n        return self.a()\n\n\nclass One(Base):\n    def a(self):\n        return 1\n\n\nclass Two(Base):\n    def a(self):\n        return 2\n"
        );
        assert!(push_down(s, &base, &["a".into()], &[]).unwrap_err().contains("No subclasses"));
    }

    #[test]
    fn extracts_a_superclass() {
        let s = "import os\n\n\n@dataclass\nclass Report(Doc, metaclass=M):\n    title = ''\n\n    def save(self):\n        os.write(self.title)\n\n    def show(self):\n        print(self.title)\n";
        let c = class(s, "Report");
        let (name, names) = parse_extract("Saved: title, save");
        let out = apply(s, extract_superclass(s, &c, &name, &names, &["os".into()]).unwrap());
        assert_eq!(
            out,
            "import os\n\n\nclass Saved(Doc):\n    title = ''\n\n    def save(self):\n        os.write(self.title)\n\n\n@dataclass\nclass Report(Saved, metaclass=M):\n    def show(self):\n        print(self.title)\n"
        );
        // No members and no bases: an empty base class.
        let s = "class A:\n    x = 1\n";
        assert_eq!(apply(s, extract_superclass(s, &class(s, "A"), "Root", &[], &[]).unwrap()), "class Root:\n    pass\n\n\nclass A(Root):\n    x = 1\n");
        assert!(extract_superclass(s, &class(s, "A"), "class", &[], &[]).is_err());
        assert!(extract_superclass(s, &class(s, "A"), "os", &[], &["os".into()]).unwrap_err().contains("already used"));
    }

    #[test]
    fn copies_a_class() {
        let s = "class Node:\n    def clone(self) -> \"Node\":\n        return Node(self.Node)\n\n\nx = 1\n";
        let t = tree(s);
        let c = class(s, "Node");
        let out = apply(s, vec![copy_class(&t, s, &c, "Leaf", &[]).unwrap()]);
        assert_eq!(
            out,
            "class Node:\n    def clone(self) -> \"Node\":\n        return Node(self.Node)\n\n\nclass Leaf:\n    def clone(self) -> \"Node\":\n        return Leaf(self.Node)\n\n\nx = 1\n"
        );
        assert!(copy_class(&t, s, &c, "x", &["x".into()]).is_err());
    }

    #[test]
    fn member_lists() {
        assert_eq!(parse_members(" a, b  c,,a "), ["a", "b", "c"]);
        assert!(is_identifier("Base_2") && !is_identifier("2x") && !is_identifier("def"));
    }
}
