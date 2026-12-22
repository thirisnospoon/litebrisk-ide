//! A curl command pasted into an `.http` / `.rest` file becomes the request it stands for.

use super::Editor;

impl Editor {
    /// Runs `paste`, which puts `text` at the caret as its own undo step; a curl command in an
    /// `.http` file then turns into a request in a second step, so one undo gives back the
    /// command.
    pub(super) fn paste_with_curl(&mut self, text: &str, paste: impl FnOnce(&mut text::Buffer)) {
        let http = self.path.as_deref().is_some_and(http_client::is_http_path) && self.buffer.selections.len() == 1;
        let request = if http { http_client::curl::convert(text) } else { None };
        let before = self.buffer.len_chars() - self.buffer.primary().range().len();
        self.buffer.own_undo_step(paste);
        let Some(request) = request else { return };
        let b = &mut self.buffer;
        // The caret is at the end of what was pasted.
        let end = b.primary().head;
        let start = end.saturating_sub(b.len_chars() - before);
        let request = http_client::curl::placed(&b.slice(0..start), &b.slice(end..b.len_chars()), &request);
        // An empty rest of the line the command was on is not needed after the request.
        let end = if end < b.len_chars() && b.slice(end..end + 1) == "\n" { end + 1 } else { end };
        b.own_undo_step(|b| {
            b.replace_ranges(vec![(start..end, request.clone())]);
            b.set_caret(start + request.trim_end().chars().count(), false);
        });
    }
}
