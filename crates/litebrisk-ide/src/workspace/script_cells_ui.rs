//! Code of an open script run in the Python Console without leaving the editor: a `# %%`
//! cell (Ctrl+Enter or its ▶ in the gutter), the selection or the caret's line
//! (Alt+Shift+E). The namespace stays between runs.

use super::console_ui::Snippet;
use super::Workspace;
use crate::editor::run_marks::cell_lines;
use crate::editor::Editor;
use gpui::{Context, Entity};
use i18n::tr;

/// `code` without the indentation all its lines share, so a part of a block runs on its own.
pub(super) fn dedent(code: &str) -> String {
    let indent = |l: &str| l.len() - l.trim_start_matches([' ', '\t']).len();
    let Some(first) = code.lines().find(|l| !l.trim().is_empty()) else { return String::new() };
    let mut common = &first[..indent(first)];
    for l in code.lines().filter(|l| !l.trim().is_empty()) {
        let same = common.bytes().zip(l.bytes()).take_while(|(a, b)| a == b).count();
        common = &common[..same];
    }
    code.lines().map(|l| l.strip_prefix(common).unwrap_or_else(|| l.trim_start())).collect::<Vec<_>>().join("\n")
}

impl Workspace {
    /// Run Cell: the `# %%` cell the caret is in.
    pub(super) fn run_cell(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor().filter(|e| e.read(cx).is_python()).cloned() else { return };
        let line = ed.read(cx).caret_line_col().0;
        self.run_cell_at(&ed, line, cx);
    }

    /// The `# %%` cell that has `line`.
    pub(super) fn run_cell_at(&mut self, ed: &Entity<Editor>, line: usize, cx: &mut Context<Self>) {
        let text = ed.read(cx).text_string();
        let Some(lines) = cell_lines(&text, line) else {
            self.status = tr("No cells in this file: start one with a # %% line").into();
            cx.notify();
            return;
        };
        let code = text.lines().skip(lines.start).take(lines.len()).collect::<Vec<_>>().join("\n");
        self.send_lines(ed, code, lines.start, cx);
    }

    /// The selection, or the caret's line and the caret to the next one.
    pub(super) fn execute_selection(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor().filter(|e| e.read(cx).is_python()).cloned() else { return };
        let b = &ed.read(cx).buffer;
        let range = b.primary().range();
        let (line, col) = b.pos_to_line_col(range.start);
        if range.is_empty() {
            let code = b.line(line);
            ed.update(cx, |e, cx| e.move_to_line(line + 1, cx));
            return self.send_lines(&ed, code, line, cx);
        }
        // A selection that starts after the first line's indentation has it back.
        let start = if b.line(line).chars().take(col).all(char::is_whitespace) { range.start - col } else { range.start };
        let code = b.slice(start..range.end);
        self.send_lines(&ed, code, line, cx);
    }

    fn send_lines(&mut self, ed: &Entity<Editor>, code: String, line: usize, cx: &mut Context<Self>) {
        // Empty lines in front would only move the echo down.
        let skipped = code.lines().take_while(|l| l.trim().is_empty()).count();
        let code = dedent(&code.lines().skip(skipped).collect::<Vec<_>>().join("\n"));
        let code = code.trim_end();
        if code.is_empty() {
            return;
        }
        let file = match &ed.read(cx).path {
            Some(p) => p.strip_prefix(&self.root).unwrap_or(p).to_string_lossy().replace('\\', "/"),
            None => "<console>".into(),
        };
        self.python_console_send(Snippet { code: code.to_string(), file, line: line + skipped, value: None }, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::dedent;

    #[test]
    fn dedent_takes_the_shared_indentation() {
        assert_eq!(dedent("    if a:\n        b()\n\n    c()"), "if a:\n    b()\n\nc()");
        assert_eq!(dedent("a\n  b"), "a\n  b");
        assert_eq!(dedent("\ta\n    b"), "\ta\n    b");
        assert_eq!(dedent("  \n\n"), "");
    }
}
