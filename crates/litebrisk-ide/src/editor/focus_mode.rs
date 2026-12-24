//! Focus Mode: everything but the function or class around the caret is dimmed.

use super::{scope, Editor};
use syntax::{OutlineItem, OutlineKind};

/// How much of the background goes over what is dimmed.
pub(super) const DIM: f32 = 0.62;

/// The outermost function around `line`, with a class only when it is in none of its methods:
/// a function inside another is read together with it.
fn around(outline: &[OutlineItem], line: usize) -> Option<(usize, usize)> {
    let chain = scope::enclosing(outline, line);
    let function = chain.iter().find(|&&i| matches!(outline[i].kind, OutlineKind::Function | OutlineKind::Method));
    let o = &outline[*function.or(chain.last())?];
    Some((o.line, o.end_line))
}

impl Editor {
    /// The first and the last line of the function or class around the caret, its decorators
    /// included.
    pub fn scope_lines(&mut self) -> Option<(usize, usize)> {
        if self.is_field || self.lang().is_some_and(|l| l == syntax::Lang::Markdown) {
            return None;
        }
        let line = self.caret_line_col().0;
        let outline = self.outline_view();
        // A decorator belongs to what comes after it.
        let mut below = line;
        while self.buffer.line(below).trim_start().starts_with('@') && below + 1 < self.buffer.len_lines() {
            below += 1;
        }
        let (mut first, last) = around(&outline, below)?;
        while first > 0 && self.buffer.line(first - 1).trim_start().starts_with('@') {
            first -= 1;
        }
        Some((first, last))
    }

    /// Before laying out a frame: what stays bright. None: everything.
    pub(super) fn update_focus_mode(&mut self) {
        self.bright = if settings::focus_mode() && self.show_gutter { self.scope_lines() } else { None };
    }

    /// For smokes: the lines that are not dimmed.
    #[cfg(feature = "smoke")]
    pub fn bright_lines(&self) -> Option<(usize, usize)> {
        self.bright
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_stays_bright() {
        let text = "import os\n\nclass A:\n    x = 1\n\n    def go(self):\n        def inner():\n            pass\n        return inner\n\n\ndef f():\n    pass\n";
        let mut t = syntax::SyntaxTree::new(syntax::Lang::Python);
        t.parse(text);
        let o = t.outline(text);
        assert_eq!(around(&o, 0), None);
        assert_eq!(around(&o, 3), Some((2, 8)), "in a class but in no method");
        assert_eq!(around(&o, 7), Some((5, 8)), "a function in a method");
        assert_eq!(around(&o, 12), Some((11, 12)));
    }
}
