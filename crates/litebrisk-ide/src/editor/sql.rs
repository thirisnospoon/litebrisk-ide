//! SQL under the caret: a `.sql` file, or a query in a Python string.

use super::Editor;
use gpui::Context;
use lsp::CompletionItem;
use std::sync::Arc;

// The two crates know nothing of each other; what one puts in, the other reads.
const _: () = assert!(syntax::SQL_HOLE == db::HOLE);

/// The SQL the caret is in, and the caret's byte in it.
pub enum SqlAt {
    File(Arc<str>, usize),
    Python(Box<syntax::SqlString>, usize),
}

impl Editor {
    /// Adds a statement on lines of its own at the end of a console, with the caret after it.
    pub fn append_statement(&mut self, sql: &str, end: &str, cx: &mut Context<Self>) {
        let text = self.buffer.text();
        let gap = match text.trim_end() {
            "" => "",
            _ if text.ends_with("\n\n") => "",
            _ if text.ends_with('\n') => "\n",
            _ => "\n\n",
        };
        let all = self.buffer.len_chars();
        self.buffer.set_caret(all, false);
        self.buffer.insert(&format!("{gap}{sql}{end}\n"));
        let caret = self.buffer.len_chars() - 1 - end.len();
        self.buffer.set_caret(caret, false);
        self.ensure_caret_visible();
        cx.notify();
    }

    pub fn sql_at_caret(&mut self) -> Option<SqlAt> {
        if self.is_field || self.read_error.is_some() || self.buffer.selections.len() > 1 {
            return None;
        }
        let byte = |e: &Self| e.buffer.rope().char_to_byte(e.buffer.primary().head);
        if self.is_sql() {
            self.text();
            return Some(SqlAt::File(self.text_cache.1.clone(), byte(self)));
        }
        if !self.is_python() || !settings::sql_in_strings() {
            return None;
        }
        self.reparse();
        let at = byte(self);
        let s = syntax::sql_at(self.syntax.as_ref()?.tree()?, &self.text_cache.1, at)?;
        let caret = s.to_sql(at)?;
        Some(SqlAt::Python(Box::new(s), caret))
    }

    /// Names and words of SQL for the word that starts at `start`.
    pub fn show_sql_completion(&mut self, items: Vec<CompletionItem>, start: usize, cx: &mut Context<Self>) -> bool {
        // Inside a quoted name everything but its quote belongs to it.
        let quoted = start > 0 && matches!(self.buffer.rope().char(start - 1), '"' | '`' | '[');
        self.show_punct_completion(items, start, if quoted { " -.$/:" } else { "$" }, cx)
    }
}
