//! Hide Secrets here: the keys and passwords on screen are found in the text around the rows
//! that are drawn, and covered.

use crate::editor::hidden_secrets;
use crate::theme::Theme;
use bigfile::rows::Row;
use bigfile::Source;
use gpui::{fill, px, Bounds, PaintQuad, Pixels};
use std::ops::Range;
use std::path::Path;

/// Text of a cut line before and after its rows that a key on their edge may reach into.
const AROUND: usize = 2048;
/// How far above the screen the start of a private key is looked for.
const KEY: usize = 8192;

/// The hidden places of these rows, in the source. `caret`: a secret around it is revealed.
pub(super) fn hidden(source: &Source, rows: &[Row], path: &Path, ansi: bool, caret: Option<usize>) -> Vec<Range<usize>> {
    let Some(top) = rows.first().filter(|_| settings::hide_secrets()) else { return Vec::new() };
    const MARK: &str = "PRIVATE KEY-----";
    let mut key = source.text(source.floor(top.start.saturating_sub(KEY))..top.start).contains(MARK);
    let mut out = Vec::new();
    for line in rows.chunk_by(|a, b| a.line == b.line) {
        let (first, last) = (line[0], line[line.len() - 1]);
        let from = if first.start - first.line <= AROUND { first.line } else { source.floor(first.start - AROUND) };
        let to = if last.line_text_end - last.end <= AROUND { last.line_text_end } else { source.floor(last.end + AROUND) };
        let shown = source.show(from..to, ansi);
        key |= shown.text.contains(MARK);
        let caret = caret.filter(|c| (from..=to).contains(c)).map(|c| shown.shown_at(c - from));
        out.extend(hidden_secrets(&shown.text, Some(path), key, caret).into_iter().map(|r| from + shown.source_at(r.start)..from + shown.source_at(r.end)));
    }
    out
}

/// What is painted over a hidden place: nothing of the text under it is left.
pub(crate) fn cover(at: Bounds<Pixels>) -> [PaintQuad; 2] {
    let inner = Bounds::from_corners(at.origin + gpui::point(px(0.), px(3.)), at.bottom_right() - gpui::point(px(0.), px(3.)));
    [fill(at, Theme::editor_bg()), fill(inner, Theme::text_dim().opacity(0.35)).corner_radii(px(4.))]
}

#[cfg(test)]
mod tests {
    use super::*;
    use bigfile::Rows;
    use text::TextRope;

    fn found(t: &str, pos: usize, n: usize, caret: Option<usize>) -> Vec<String> {
        let source = Source::Text(TextRope::from_str(t));
        let rows = Rows { source: &source, columns: 40, wrap: false, only: None }.from(pos, n);
        hidden(&source, &rows, Path::new("a.json"), false, caret).into_iter().map(|r| t[r].to_string()).collect()
    }

    #[test]
    fn keys_on_the_screen() {
        // Built here, so that no scanner takes this file for a leak.
        let key = format!("ghp_{}", "a1B2c3D4e5F6g7H8i9J0".repeat(2));
        let t = format!("{{\"ї\": 1}}\n{{\"k\": \"{key}\"}}\n");
        assert_eq!(found(&t, 0, 9, None), [key.as_str()]);
        assert!(found(&t, 0, 1, None).is_empty());
        // Over the edge of two rows of one long line, whichever of them is on screen.
        let long = format!("[\"{}\", \"{key}\", {}]", "ї ".repeat(1500), "1, ".repeat(3000));
        let at = long.find(&key).unwrap();
        for pos in [at + 2, at + key.len() - 2] {
            assert_eq!(found(&long, pos, 1, None), [key.as_str()]);
        }
        let pem = format!("-----BEGIN PRIVATE KEY-----\n{}\n", "MIIabcdefgh0123456789+/ABCDEFGHIJKLMNOPQR\n".repeat(20));
        assert_eq!(found(&pem, 200, 3, None).len(), 3);
        // The caret in it shows it, here and in the editor.
        assert!(found(&t, 0, 9, Some(t.find(&key).unwrap() + 3)).is_empty());
        assert!(found(&t, 0, 9, None).is_empty());
    }
}
