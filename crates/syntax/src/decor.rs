//! Colours on top of the highlighting: brackets by nesting depth and comments that begin with
//! a mark. Both come from one walk over the tree's nodes in view, so the cost does not grow
//! with the file; brackets in strings and comments are not tokens and never appear.

use crate::SyntaxTree;
use std::ops::Range;
use tree_sitter::Node;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommentMark {
    /// `# ! ...`
    Important,
    /// `# ? ...`
    Question,
    /// `# TODO ...`, `# FIXME ...`
    Todo,
}

/// What to colour in a byte range; both lists are sorted and in bytes of the text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Decorations {
    /// Brackets that have a partner, with the number of pairs around them.
    pub brackets: Vec<(Range<usize>, usize)>,
    pub comments: Vec<(Range<usize>, CommentMark)>,
}

/// Nodes with more children (a long file's root, a big JSON array) are not listed whole: only
/// the children in view and [`EDGE`] at each end, where such nodes have their brackets.
const WIDE: usize = 256;
const EDGE: usize = 8;
/// More nodes than any view has. An unclosed bracket can nest the rest of a long file tens of
/// thousands of levels deep; nothing is coloured until it parses again.
const MAX_NODES: usize = 10_000;

impl SyntaxTree {
    /// The brackets and marked comments that intersect `bytes`.
    pub fn decorations(&self, text: &str, bytes: Range<usize>) -> Decorations {
        self.decor_cache.get(self.generation, bytes, text.len(), |bytes| self.decorations_uncached(text, bytes))
    }

    fn decorations_uncached(&self, text: &str, bytes: Range<usize>) -> Decorations {
        let mut out = Decorations::default();
        let (tree, bytes) = match (&self.tree, &self.preview) {
            (Some(t), _) => (t, bytes),
            (None, Some((n, t))) => (t, bytes.start..bytes.end.min(*n)),
            _ => return out,
        };
        if bytes.is_empty() {
            return out;
        }
        let mut stack = vec![(tree.root_node(), 0)];
        let mut visited = 0;
        while let Some((node, depth)) = stack.pop() {
            visited += 1;
            if visited > MAX_NODES {
                return Decorations::default();
            }
            if node.kind().ends_with("comment") {
                let r = node.byte_range();
                if let Some(mark) = text.get(r.clone()).and_then(comment_mark) {
                    out.comments.push((r, mark));
                }
                continue;
            }
            if node.child_count() == 0 {
                continue;
            }
            let kids = children(node, &bytes);
            let pairs = if holds_brackets(node.kind()) { pairs(&kids, text) } else { Vec::new() };
            // How many of the node's own pairs open and close before each child.
            let mut step = vec![0isize; kids.len() + 1];
            for (open, close) in &pairs {
                step[open.0 + 1] += 1;
                step[close.0] -= 1;
            }
            let mut inside = depth as isize;
            for (kid, step) in kids.iter().zip(&step) {
                inside += step;
                if kid.start_byte() < bytes.end && kid.end_byte() > bytes.start {
                    stack.push((*kid, inside as usize));
                }
            }
            let mut inside = depth as isize;
            let mut own = pairs.iter().flat_map(|(o, c)| [o, c]).collect::<Vec<_>>();
            own.sort_by_key(|b| b.0);
            let mut own = own.into_iter().peekable();
            for (i, step) in step.iter().enumerate() {
                inside += step;
                if let Some((_, r)) = own.next_if(|b| b.0 == i) {
                    if r.start < bytes.end && r.end > bytes.start {
                        out.brackets.push((r.clone(), inside as usize));
                    }
                }
            }
        }
        out.brackets.sort_by_key(|b| b.0.start);
        out.comments.sort_by_key(|c| c.0.start);
        out
    }
}

/// The braces around code in a string (`f"{x}"`, `${x}`) belong to the string.
fn holds_brackets(kind: &str) -> bool {
    !matches!(kind, "interpolation" | "template_substitution" | "format_specifier" | "expansion")
}

fn children<'a>(node: Node<'a>, bytes: &Range<usize>) -> Vec<Node<'a>> {
    let n = node.child_count();
    let mut cursor = node.walk();
    if n <= WIDE {
        return node.children(&mut cursor).collect();
    }
    // An unclosed bracket can turn the rest of a long file into one error node. It has no pair
    // of its own around its children, and they are a flat list: finding one by its index walks it.
    let edge = if node.is_error() { 0 } else { EDGE };
    let mut kids: Vec<Node> = (0..edge).chain(n - edge..n).filter_map(|i| node.child(i as _)).collect();
    if cursor.goto_first_child_for_byte(bytes.start).is_some() {
        loop {
            let kid = cursor.node();
            if kid.start_byte() >= bytes.end {
                break;
            }
            kids.push(kid);
            if !cursor.goto_next_sibling() {
                break;
            }
        }
    }
    kids.sort_by_key(|k| (k.start_byte(), k.end_byte()));
    kids.dedup_by_key(|k| k.id());
    kids
}

/// A bracket: its index among the listed children, and its bytes.
type Bracket = (usize, Range<usize>);

/// The matching brackets directly among `kids`. One without a partner is left out.
fn pairs(kids: &[Node], text: &str) -> Vec<(Bracket, Bracket)> {
    let mut open: Vec<(&'static str, Bracket)> = Vec::new();
    let mut out = Vec::new();
    for (i, kid) in kids.iter().enumerate() {
        if kid.is_named() || kid.is_missing() || kid.child_count() != 0 {
            continue;
        }
        // `$(` in a shell: the bracket itself is coloured.
        let kind = kid.kind().trim_start_matches('$');
        let r = kid.end_byte() - kind.len()..kid.end_byte();
        let closer = match kind {
            "(" => Some(")"),
            "[" => Some("]"),
            "{" => Some("}"),
            "((" => Some("))"),
            "[[" => Some("]]"),
            ")" | "]" | "}" | "))" | "]]" => None,
            _ => continue,
        };
        // A tree that waits for its reparse can be off around the edit.
        if text.get(r.clone()) != Some(kind) {
            continue;
        }
        match closer {
            Some(closer) => open.push((closer, (i, r))),
            None => {
                if let Some(at) = open.iter().rposition(|o| o.0 == kind) {
                    let (_, opener) = open.swap_remove(at);
                    open.truncate(at);
                    out.push((opener, (i, r)));
                }
            }
        }
    }
    out
}

/// What a comment begins with. The comment's own signs do not count: a shebang (`#!`), Rust's
/// inner docs (`//!`), a licence comment (`/*!`) and Sphinx's `#:` are plain comments.
fn comment_mark(comment: &str) -> Option<CommentMark> {
    let signs = ["<!--", "/**", "/*", "//", "--", "#"].into_iter().find(|s| comment.starts_with(s))?;
    let rest = comment[signs.len()..].trim_start_matches(['#', '/']);
    let body = rest.trim_start();
    if let Some(after) = body.strip_prefix('!') {
        return (body.len() < rest.len() && !after.starts_with('=')).then_some(CommentMark::Important);
    }
    if body.starts_with('?') {
        return Some(CommentMark::Question);
    }
    let word = body.split(|c: char| !(c.is_alphanumeric() || c == '_')).next()?;
    (word.eq_ignore_ascii_case("todo") || word.eq_ignore_ascii_case("fixme")).then_some(CommentMark::Todo)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Lang;

    fn decorations(lang: Lang, text: &str) -> Decorations {
        let mut t = SyntaxTree::new(lang);
        t.parse(text);
        t.decorations(text, 0..text.len())
    }

    /// The brackets as "(0 [1 ]1 )0".
    fn shown(lang: Lang, text: &str) -> String {
        decorations(lang, text).brackets.iter().map(|(r, d)| format!("{}{d}", &text[r.clone()])).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn depth_counts_every_kind_of_bracket() {
        assert_eq!(shown(Lang::Python, "f(a[{1: (2)}])\ng()\n"), "(0 [1 {2 (3 )3 }2 ]1 )0 (0 )0");
        assert_eq!(shown(Lang::JavaScript, "function f(a) { return [a(1)]; }"), "(0 )0 {0 [1 (2 )2 ]1 }0");
        assert_eq!(shown(Lang::Json, "{\"a\": [1, {}]}"), "{0 [1 {2 }2 ]1 }0");
        assert_eq!(shown(Lang::Shell, "x=$(ls)\n"), "(0 )0");
    }

    #[test]
    fn strings_and_comments_have_none() {
        assert_eq!(shown(Lang::Python, "s = '([{'  # ([{\n"), "");
        // The braces of an f-string are its own; the code in them is code.
        assert_eq!(shown(Lang::Python, "s = f'{g(1)} (x)'\n"), "(0 )0");
        assert_eq!(shown(Lang::JavaScript, "s = `${g(1)} (x)`;"), "(0 )0");
    }

    #[test]
    fn unmatched_brackets_are_left_out() {
        for text in ["x = (1, 2\n", "x = 1)\n", "x = [1, 2\ny = 3\n", "f(]\n"] {
            let all = decorations(Lang::Python, text).brackets;
            let opens = all.iter().filter(|(r, _)| "([{".contains(&text[r.clone()])).count();
            assert_eq!(opens * 2, all.len(), "{text}: {all:?}");
        }
        assert_eq!(shown(Lang::Python, "x = 1)\n"), "");
    }

    #[test]
    fn a_part_of_a_wide_node_keeps_its_depth() {
        let text = format!("[{}]", "[1], ".repeat(1000).trim_end_matches(", "));
        let mut t = SyntaxTree::new(Lang::Json);
        t.parse(&text);
        let all = t.decorations(&text, 0..text.len()).brackets;
        assert_eq!(all.len(), 2_002);
        let view = 2_400..2_450;
        let part = t.decorations(&text, view.clone()).brackets;
        let expected: Vec<_> = all.iter().filter(|(r, _)| r.start < view.end && r.end > view.start).cloned().collect();
        assert_eq!(part, expected);
        assert!(!part.is_empty() && part.iter().all(|b| b.1 == 1));
        assert_eq!(t.decorations(&text, 0..1).brackets, vec![(0..1, 0)]);
    }

    #[test]
    fn too_deep_a_tree_is_left_alone() {
        let nested = |n: usize| format!("{}{}", "[".repeat(n), "]".repeat(n));
        assert_eq!(decorations(Lang::Json, &nested(100)).brackets.len(), 200);
        assert_eq!(decorations(Lang::Json, &nested(MAX_NODES)), Decorations::default());
    }

    #[test]
    fn brackets_in_a_long_broken_file() {
        let text = format!("x = f(\n{}", "def f(a):\n  return (a[0])\n\n".repeat(5000));
        let mut t = SyntaxTree::new(Lang::Python);
        t.parse(&text);
        let at = text.len() / 2 + text[text.len() / 2..].find("(a[0])").unwrap();
        let part = t.decorations(&text, at..at + 6).brackets;
        assert_eq!(part.iter().map(|b| &text[b.0.clone()]).collect::<String>(), "([])");
    }

    #[test]
    fn marks_of_comments() {
        use CommentMark::*;
        for (comment, mark) in [
            ("# ! careful", Some(Important)),
            ("// !careful", Some(Important)),
            ("/* ! careful */", Some(Important)),
            ("<!-- ! careful -->", Some(Important)),
            ("# ? why", Some(Question)),
            ("#? why", Some(Question)),
            ("# TODO: later", Some(Todo)),
            ("#todo later", Some(Todo)),
            ("/** FIXME(me) */", Some(Todo)),
            ("## TODO", Some(Todo)),
            ("#!/usr/bin/env python", None),
            ("//! docs", None),
            ("/*! licence */", None),
            ("#: docs", None),
            ("# != 3", None),
            ("# todos", None),
            ("# see TODO", None),
            ("#", None),
            ("", None),
        ] {
            assert_eq!(comment_mark(comment), mark, "{comment}");
        }
    }

    #[test]
    fn marked_comments_in_code() {
        let text = "#!/bin/python\nx = 1  # ! careful\ns = '# ? no'\n# ? why\n";
        let got: Vec<_> = decorations(Lang::Python, text).comments.into_iter().map(|(r, m)| (text[r].to_string(), m)).collect();
        assert_eq!(got, vec![("# ! careful".to_string(), CommentMark::Important), ("# ? why".to_string(), CommentMark::Question)]);
    }
}
