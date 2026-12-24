//! Replacing the matches of a pattern: the code found for the placeholders goes into the new
//! text as it was written, in brackets where it would otherwise be read differently, and with
//! its lines indented for the place. Everything outside the matches stays byte for byte. A match
//! that cannot be replaced without harm is left alone, with the reason.

use super::{each, hole_of, kids, slot, Code, Hit, Pattern, PatternError};
use crate::intentions::{indent_at, line_start};
use std::ops::Range;
use tree_sitter::{Node, Tree};

/// Stands for a placeholder that found nothing, until the commas around it are gone too.
const NOTHING: char = '\0';

pub struct Replacement {
    /// None: the match is deleted.
    code: Option<Code>,
}

/// Why a match stays as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Left {
    /// Statements cannot stand inside an expression.
    Expression,
    /// Something else is on the same line.
    NotAlone,
    /// There is a comment in it that would be lost.
    Comment,
    /// The file has syntax errors already.
    Broken,
    /// The file would not parse afterwards.
    WouldBreak,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rewrite {
    /// In the order of the text, none inside another.
    pub edits: Vec<(Range<usize>, String)>,
    /// How many matches they replace: some may be inside others.
    pub done: usize,
    pub left: Vec<(Range<usize>, Left)>,
}

impl Rewrite {
    pub fn apply(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut from = 0;
        for (r, new) in &self.edits {
            out.push_str(&text[from..r.start]);
            out.push_str(new);
            from = r.end;
        }
        out.push_str(&text[from..]);
        out
    }
}

impl Replacement {
    pub fn new(text: &str, pattern: &Pattern) -> Result<Replacement, PatternError> {
        match Code::read(text, Some(&pattern.code.holes)) {
            Ok(code) if code.statements().is_empty() => Err(PatternError::Syntax(1)),
            Ok(code) => Ok(Replacement { code: Some(code) }),
            Err(PatternError::Empty) => Ok(Replacement { code: None }),
            Err(e) => Err(e),
        }
    }
}

/// How tightly an expression holds together, loosest first; [`ATOM`] needs no brackets anywhere.
fn strength(n: Node, text: &str) -> i8 {
    match n.kind() {
        "yield" | "expression_list" | "pattern_list" => -1,
        "named_expression" => 0,
        "lambda" | "as_pattern" => 1,
        "conditional_expression" => 2,
        "boolean_operator" => if operator(n, text) == "or" { 3 } else { 4 },
        "not_operator" => 5,
        "comparison_operator" => 6,
        "binary_operator" => binary(operator(n, text)),
        "unary_operator" => 13,
        "await" => 15,
        _ => ATOM,
    }
}

const ATOM: i8 = 16;

fn operator<'a>(n: Node, text: &'a str) -> &'a str {
    n.child_by_field_name("operator").and_then(|o| text.get(o.byte_range())).unwrap_or("")
}

fn binary(op: &str) -> i8 {
    match op {
        "|" => 7,
        "^" => 8,
        "&" => 9,
        "<<" | ">>" => 10,
        "+" | "-" => 11,
        "**" => 14,
        _ => 12,
    }
}

/// How strong an expression has to be to stand where `n` does without brackets.
fn needed(n: Node, text: &str) -> i8 {
    let Some(p) = n.parent() else { return -1 };
    let field = |name: &str| p.child_by_field_name(name).is_some_and(|c| c.id() == n.id());
    match p.kind() {
        "module" | "block" | "expression_statement" | "return_statement" => -1,
        "assignment" | "augmented_assignment" if field("right") => -1,
        "parenthesized_expression" => -1,
        "argument_list" | "list" | "set" | "tuple" | "if_statement" | "elif_clause" | "while_statement" | "subscript" if !field("value") => 0,
        "binary_operator" => {
            let own = binary(operator(p, text));
            match (own, field("left")) {
                (14, true) => 15,
                (14, false) => 13,
                (_, true) => own,
                (_, false) => own + 1,
            }
        }
        "boolean_operator" => strength(p, text),
        "not_operator" => 5,
        "comparison_operator" => 7,
        "unary_operator" => 13,
        "attribute" | "call" | "subscript" | "await" => ATOM,
        "conditional_expression" => if kids(p).last().is_some_and(|l| l.id() == n.id()) { 2 } else { 3 },
        "list_splat" | "dictionary_splat" => 7,
        "for_in_clause" | "if_clause" => 3,
        "interpolation" => 2,
        _ => 1,
    }
}

/// Inside brackets a line may end anywhere.
fn in_brackets(n: Node) -> bool {
    let mut at = n;
    while let Some(p) = at.parent() {
        match p.kind() {
            "argument_list" | "list" | "set" | "tuple" | "dictionary" | "parenthesized_expression" | "parameters" | "list_comprehension" | "set_comprehension"
            | "dictionary_comprehension" | "generator_expression" | "interpolation" => return true,
            "subscript" => return p.child_by_field_name("value").is_none_or(|v| v.id() != at.id()),
            "block" | "module" => return false,
            _ => at = p,
        }
    }
    false
}

/// Whether a line of `n` ends where only brackets around `n` allow it.
fn open_line(n: Node, text: &str) -> bool {
    let mut depth = 0usize;
    let mut last: Option<Range<usize>> = None;
    let mut open = false;
    let mut string_end = 0;
    each(n, |k| {
        if k.kind() == "string" {
            string_end = string_end.max(k.end_byte());
        }
        if k.child_count() > 0 || k.is_extra() {
            return;
        }
        let r = k.byte_range();
        if let Some(l) = last.replace(r.clone()) {
            let gap = text.get(l.end..r.start).unwrap_or("");
            let inside = l.end < string_end && r.start < string_end;
            open |= depth == 0 && !inside && gap.contains('\n') && !gap.contains("\\\n") && !gap.contains("\\\r\n");
        }
        if !k.is_named() {
            match k.kind() {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    });
    open
}

fn above(n: Node, kind: &str) -> bool {
    let mut at = n;
    while let Some(p) = at.parent() {
        if p.kind() == kind {
            return true;
        }
        at = p;
    }
    false
}

fn is_expression(n: Node) -> bool {
    !n.kind().ends_with("_statement") && !n.kind().ends_with("_definition") && !matches!(n.kind(), "assignment" | "augmented_assignment")
}

/// The rows (0-based) that begin inside a string: their spaces are part of it.
fn string_rows(nodes: &[Node]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    for n in nodes {
        each(*n, |k| {
            let (a, b) = (k.start_position().row, k.end_position().row);
            if k.kind() == "string" && b > a {
                out.push(a + 1..b + 1);
            }
        });
    }
    out
}

/// `text`, whose first line stood at the indentation `from`, with its other lines moved to `to`.
fn move_lines(text: &str, first_row: usize, strings: &[Range<usize>], from: &str, to: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split_inclusive('\n').enumerate() {
        let own = i == 0 || strings.iter().any(|r| r.contains(&(first_row + i)));
        match line.strip_prefix(from).filter(|l| !own && !l.trim().is_empty()) {
            Some(rest) => {
                out.push_str(to);
                out.push_str(rest);
            }
            None => out.push_str(line),
        }
    }
    out
}

/// The indentation a file uses for a block: that of its first one.
fn file_unit(tree: &Tree, text: &str) -> String {
    let mut unit = None;
    let mut c = tree.walk();
    loop {
        let n = c.node();
        if n.kind() == "block" {
            if let Some(p) = n.parent().filter(|p| p.start_position().row < n.start_position().row) {
                let (outer, inner) = (indent_at(text, p.start_byte()), indent_at(text, n.start_byte()));
                unit = inner.strip_prefix(outer).filter(|u| !u.is_empty()).map(String::from);
            }
        }
        if unit.is_some() {
            break;
        }
        if c.goto_first_child() {
            continue;
        }
        let mut up = false;
        while !c.goto_next_sibling() {
            if !c.goto_parent() {
                up = true;
                break;
            }
        }
        if up {
            break;
        }
    }
    unit.unwrap_or_else(|| "    ".into())
}

/// The placeholders of the new code in their order, and what each row of it begins with.
struct Slots<'c> {
    holes: Vec<(Node<'c>, usize)>,
    /// The indentation of each row, in steps, and what is left of it.
    rows: Vec<(usize, String)>,
    strings: Vec<Range<usize>>,
}

impl<'c> Slots<'c> {
    fn of(code: &'c Code) -> Slots<'c> {
        let mut holes = Vec::new();
        each(code.tree.root_node(), |n| holes.extend(hole_of(n, &code.text).map(|h| (n, h))));
        let step = file_unit(&code.tree, &code.text);
        let rows = code.text.lines().map(|l| {
            let mut blank = &l[..l.len() - l.trim_start_matches([' ', '\t']).len()];
            let mut steps = 0;
            while let Some(rest) = blank.strip_prefix(step.as_str()) {
                steps += 1;
                blank = rest;
            }
            (steps, blank.to_string())
        });
        Slots { holes, rows: rows.collect(), strings: string_rows(&[code.tree.root_node()]) }
    }
}

struct Writer<'a, 't> {
    text: &'a str,
    slots: Option<&'a Slots<'a>>,
    code: Option<&'a Code>,
    unit: &'a str,
    eol: &'a str,
    hits: &'a [Hit<'t>],
    /// The new text of the matches handled so far, by their index: the inner ones come first.
    new: Vec<Option<String>>,
    /// The matches directly inside each one.
    inner: Vec<Vec<usize>>,
}

impl Writer<'_, '_> {
    /// `range` of the file with the matches directly inside match `i` already replaced.
    fn kept(&self, i: usize, range: Range<usize>) -> String {
        let mut out = String::new();
        let mut from = range.start;
        for &k in &self.inner[i] {
            let r = self.hits[k].range();
            if let Some(new) = self.new[k].as_ref().filter(|_| r.start >= from && r.end <= range.end) {
                out.push_str(&self.text[from..r.start]);
                out.push_str(new);
                from = r.end;
            }
        }
        out.push_str(&self.text[from..range.end]);
        out
    }

    fn write(&self, i: usize) -> Result<String, Left> {
        let hit = &self.hits[i];
        let range = hit.range();
        let first = hit.nodes[0];
        // The match is all of its statement.
        let whole = |n: Node| n.parent().is_none_or(|p| matches!(p.kind(), "module" | "block") || p.kind() == "expression_statement" && p.child_count() == 1);
        let statement = whole(first);
        let before = &self.text[line_start(self.text, range.start)..range.start];
        let after = self.text[range.end..].split('\n').next().unwrap_or("").trim();
        let alone = before.trim().is_empty() && (after.is_empty() || after.starts_with('#'));
        let indent = indent_at(self.text, range.start);
        self.comments(hit)?;
        let (Some(code), Some(slots)) = (self.code, self.slots) else {
            // Deleted: what is left must still be a block.
            return if statement && alone { Ok("pass".into()) } else { Err(if statement { Left::NotAlone } else { Left::Expression }) };
        };
        let single = code.single().filter(|n| is_expression(*n));
        if single.is_none() && !statement {
            return Err(Left::Expression);
        }
        if (single.is_none() || hit.nodes.len() > 1) && !alone && (code.text.trim_end().contains('\n') || code.text.trim_end().ends_with(':') || hit.nodes.len() > 1) {
            return Err(Left::NotAlone);
        }
        let mut out = String::new();
        let mut from = 0;
        let mut row = 0;
        // A row of the new code begins: with the indentation of the match and the file's step.
        let line = |row: usize| {
            let (steps, rest) = &slots.rows[row.min(slots.rows.len() - 1)];
            format!("{indent}{}{rest}", self.unit.repeat(*steps))
        };
        let literal = |out: &mut String, s: &str, row: &mut usize| {
            for (k, part) in s.split('\n').enumerate() {
                if k == 0 {
                    out.push_str(part);
                    continue;
                }
                *row += 1;
                out.push_str(self.eol);
                if slots.strings.iter().any(|r| r.contains(row)) {
                    out.push_str(part);
                } else if !part.trim().is_empty() {
                    out.push_str(&line(*row));
                    out.push_str(part.trim_start_matches([' ', '\t']));
                }
            }
        };
        for (n, hole) in &slots.holes {
            // The spaces before a placeholder that begins a row belong to the row.
            let piece = &code.text[from..n.start_byte()];
            let fresh = piece.rfind('\n').filter(|at| piece[*at..].trim().is_empty());
            match fresh {
                Some(at) => {
                    literal(&mut out, &piece[..at], &mut row);
                    row += 1;
                    out.push_str(self.eol);
                    out.push_str(&line(row));
                }
                None => literal(&mut out, piece, &mut row),
            }
            from = n.end_byte();
            let bound = hit.binds.get(*hole).and_then(Option::as_ref).ok_or(Left::WouldBreak)?;
            let (Some(a), Some(_)) = (bound.nodes.first(), bound.nodes.last()) else {
                out.push(NOTHING);
                continue;
            };
            let mut new = self.kept(i, bound.range());
            let one = (bound.nodes.len() == 1 && is_expression(*a)).then_some(*a);
            let own_line = n.parent().is_some_and(|p| p.kind() == "expression_statement");
            if own_line && one.is_none() && (fresh.is_some() || n.start_byte() == 0) {
                let was = indent_at(self.text, a.start_byte());
                let strings = string_rows(&bound.nodes);
                // Which lines are inside strings is known only while the lines are the same.
                if !strings.is_empty() && new.matches('\n').count() != self.text[bound.range()].matches('\n').count() {
                    return Err(Left::WouldBreak);
                }
                new = move_lines(&new, a.start_position().row, &strings, was, &line(row));
            }
            if let Some(a) = one {
                let mut need = needed(*n, &code.text);
                let mut brackets = in_brackets(*n);
                // The placeholder is all of the new expression: the place of the match counts.
                if single.is_some_and(|s| s.id() == n.id()) {
                    need = needed(first, self.text);
                    brackets = in_brackets(first);
                }
                brackets |= single.is_some() && in_brackets(first);
                let number = a.kind() == "integer" && n.parent().is_some_and(|p| p.kind() == "attribute");
                if strength(a, self.text) < need || number || !brackets && open_line(a, self.text) {
                    new = format!("({new})");
                }
            }
            if above(*n, "interpolation") && new.contains(['\'', '"', '\\', '\n']) {
                return Err(Left::WouldBreak);
            }
            out.push_str(&new);
        }
        literal(&mut out, code.text[from..].trim_end_matches('\n'), &mut row);
        if out.contains(NOTHING) {
            out = without_nothing(&out, statement);
        }
        if let Some(s) = single.filter(|s| slot(*s, &code.text).is_none()) {
            if strength(s, &code.text) < needed(first, self.text) {
                out = format!("({out})");
            }
        }
        // Before Python 3.12 the quotes of an f-string end it wherever they are.
        if above(first, "interpolation") && ['\'', '"', '\\'].iter().any(|q| out.contains(*q) && !self.text[range.clone()].contains(*q)) {
            return Err(Left::WouldBreak);
        }
        Ok(out)
    }

    /// A comment of the match has to be in something that is written again.
    fn comments(&self, hit: &Hit) -> Result<(), Left> {
        let holes = self.slots.map_or(&[][..], |s| &s.holes);
        let kept: Vec<Range<usize>> = holes.iter().filter_map(|(_, h)| Some(hit.binds.get(*h)?.as_ref()?.range())).collect();
        let mut lost = false;
        let all = hit.range();
        let root = hit.nodes[0].parent().unwrap_or(hit.nodes[0]);
        each(root, |k| {
            let r = k.byte_range();
            lost |= k.kind() == "comment" && all.start <= r.start && r.end <= all.end && !kept.iter().any(|b| b.start <= r.start && r.end <= b.end);
        });
        if lost { Err(Left::Comment) } else { Ok(()) }
    }
}

/// Takes the empty placeholders out, each with one comma; a block that is left without
/// statements gets a `pass`.
fn without_nothing(s: &str, statement: bool) -> String {
    let mut out = s.to_string();
    while let Some(at) = out.find(NOTHING) {
        let (before, after) = (&out[..at], &out[at + 1..]);
        let row = before.rfind('\n').map_or(0, |i| i + 1);
        let line_end = after.find('\n').unwrap_or(after.len());
        if statement && before[row..].trim().is_empty() && after[..line_end].trim().is_empty() {
            let opens = before[..row].trim_end().ends_with(':');
            let deeper = |l: &str| l.len() - l.trim_start().len() >= at - row;
            let more = after[line_end..].lines().find(|l| !l.trim().is_empty()).is_some_and(deeper);
            if opens && !more || before.trim().is_empty() && after.trim().is_empty() {
                out.replace_range(at..at + 1, "pass");
            } else {
                let end = at + 1 + line_end + 1;
                let last = end > out.len();
                out.replace_range(row..end.min(out.len()), "");
                if last {
                    out.truncate(out.trim_end().len());
                }
            }
            continue;
        }
        let next = after.trim_start();
        if let Some(rest) = next.strip_prefix(',') {
            let gone = after.len() - rest.trim_start().len();
            out.replace_range(at..at + 1 + gone, "");
        } else if let Some(head) = before.trim_end().strip_suffix(',') {
            let from = head.len();
            out.replace_range(from..at + 1, "");
        } else {
            out.replace_range(at..at + 1, "");
        }
    }
    out
}

impl Pattern {
    /// Replaces the matches that `pick` agrees to (asked for each, with its bytes). The result
    /// parses, or nothing is replaced.
    pub fn rewrite(&self, tree: &Tree, text: &str, with: &Replacement, pick: impl Fn(&Range<usize>) -> bool) -> Rewrite {
        let mut hits = self.hits(tree, text, usize::MAX);
        hits.retain(|h| pick(&h.range()));
        let ranges: Vec<Range<usize>> = hits.iter().map(Hit::range).collect();
        if tree.root_node().has_error() {
            return Rewrite { left: ranges.into_iter().map(|r| (r, Left::Broken)).collect(), ..Default::default() };
        }
        // The matches are sorted, an outer one before those inside it.
        let mut inner: Vec<Vec<usize>> = vec![Vec::new(); hits.len()];
        let mut outer = Vec::new();
        let mut stack: Vec<usize> = Vec::new();
        for (i, r) in ranges.iter().enumerate() {
            while stack.last().is_some_and(|&o| ranges[o].end <= r.start) {
                stack.pop();
            }
            match stack.last() {
                Some(&o) => inner[o].push(i),
                None => outer.push(i),
            }
            stack.push(i);
        }
        let slots = with.code.as_ref().map(Slots::of);
        let unit = file_unit(tree, text);
        let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let mut w = Writer { text, slots: slots.as_ref(), code: with.code.as_ref(), unit: &unit, eol, hits: &hits, new: vec![None; hits.len()], inner };
        let mut left = Vec::new();
        for i in (0..hits.len()).rev() {
            match w.write(i) {
                Ok(new) => w.new[i] = Some(new),
                Err(why) => {
                    left.push((ranges[i].clone(), why));
                    // What is inside it can still be replaced.
                    if !w.inner[i].is_empty() {
                        w.new[i] = Some(w.kept(i, ranges[i].clone()));
                    }
                }
            }
        }
        left.reverse();
        let mut edits: Vec<(Range<usize>, String)> = outer.into_iter().filter_map(|i| Some((ranges[i].clone(), w.new[i].take()?))).collect();
        if with.code.is_none() {
            let gone: Vec<Range<usize>> = edits.iter().map(|e| e.0.clone()).collect();
            edits = edits.into_iter().map(|e| deleted(tree, text, e, &gone)).collect();
        }
        edits.retain(|(r, new)| text[r.clone()] != *new);
        let out = Rewrite { done: ranges.len() - left.len(), edits, left };
        let broken = !out.edits.is_empty() && crate::parse_full(crate::Lang::Python, &out.apply(text), None).is_none_or(|t| t.root_node().has_error());
        if broken {
            return Rewrite { left: ranges.into_iter().map(|r| (r, Left::WouldBreak)).collect(), ..Default::default() };
        }
        out
    }
}

/// A deleted statement takes its line along. In a block that loses all of its statements (`gone`
/// are all that are deleted) the first one becomes a `pass`.
fn deleted(tree: &Tree, text: &str, (r, new): (Range<usize>, String), gone: &[Range<usize>]) -> (Range<usize>, String) {
    let mut at = tree.root_node().descendant_for_byte_range(r.start, r.end);
    while let Some(p) = at.and_then(|n| n.parent()).filter(|p| !matches!(p.kind(), "module" | "block")) {
        at = Some(p);
    }
    let goes = |n: &Node| gone.iter().any(|g| g.start <= n.start_byte() && n.end_byte() <= g.end);
    let block = at.and_then(|n| n.parent()).filter(|b| b.kind() == "block").map(kids);
    let last_of_block = block.is_some_and(|b| b.first().is_some_and(|f| f.start_byte() == r.start) && b.iter().all(goes));
    let end = text[r.end..].find('\n').map_or(text.len(), |i| r.end + i + 1);
    if last_of_block || !text[r.end..end].trim().is_empty() {
        return (r, new);
    }
    (line_start(text, r.start)..end, String::new())
}
