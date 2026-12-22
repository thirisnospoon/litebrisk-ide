//! The lines that Copy Code as Picture draws: their text and syntax colors, with hidden
//! secrets as bullets.

use super::Editor;
use std::ops::Range;
use syntax::Highlight;

/// A picture has at most this many lines, and this many characters of each.
pub const MAX_LINES: usize = 200;
pub const MAX_CHARS: usize = 160;
const TAB: usize = 4;

#[derive(Clone, Debug, PartialEq)]
pub struct PictureLine {
    pub text: String,
    /// Byte ranges of `text`, ascending; the rest is plain.
    pub colors: Vec<(Range<usize>, Highlight)>,
}

pub struct PictureCode {
    /// The number of the first line, from 1.
    pub first: usize,
    pub lines: Vec<PictureLine>,
    /// There was more: lines left out, or the ends of long ones.
    pub cut: bool,
}

impl Editor {
    /// The selected lines, or the whole file.
    pub fn picture_code(&mut self) -> PictureCode {
        self.reparse();
        self.text();
        let b = &self.buffer;
        let s = b.primary();
        let (from, to) = (s.anchor.min(s.head), s.anchor.max(s.head));
        let rope = b.rope();
        let (mut first, mut last) = if from == to { (0, b.len_lines().saturating_sub(1)) } else { (rope.char_to_line(from), rope.char_to_line(to)) };
        // A selection down to the start of a line does not take that line.
        if from != to && last > first && to == b.line_start(last) {
            last -= 1;
        }
        let blank = |l: usize| b.line(l).chars().all(char::is_whitespace);
        while first < last && blank(first) {
            first += 1;
        }
        let mut cut = last - first >= MAX_LINES;
        last = last.min(first + MAX_LINES - 1);
        while last > first && blank(last) {
            last -= 1;
        }
        let end = if last + 1 < b.len_lines() { rope.line_to_byte(last + 1) } else { rope.len_bytes() };
        let start = rope.line_to_byte(first);
        let text = self.text_cache.1.get(start..end).unwrap_or_default();
        // A long line's colors are of no use past what is drawn.
        let spans = if text.len() > MAX_LINES * 4096 { Vec::new() } else { self.highlights(start..end) };
        let hide = settings::hide_secrets();
        let pem = hide && self.text_cache.1.contains("PRIVATE KEY-----");
        let mut at = start;
        let mut si = 0;
        let mut lines: Vec<Vec<(char, Option<Highlight>)>> = Vec::new();
        for line in text.split_inclusive('\n') {
            let shown = line.trim_end_matches(['\n', '\r']);
            // Read far enough past what is drawn to know a secret that is cut.
            let head = shown.char_indices().nth(MAX_CHARS * 4).map_or(shown, |(i, _)| &shown[..i]);
            let masked = if hide { super::masked(head, self.path.as_deref(), pem) } else { head.to_string() };
            let mut out = Vec::new();
            for ((i, c), m) in head.char_indices().zip(masked.chars()) {
                let pos = at + i;
                while spans.get(si).is_some_and(|s| s.range.end <= pos) {
                    si += 1;
                }
                let kind = spans.get(si).filter(|s| s.range.contains(&pos)).map(|s| s.kind);
                match c {
                    '\t' => out.resize((out.len() / TAB + 1) * TAB, (' ', None)),
                    c if c.is_control() => {}
                    _ => out.push((m, kind)),
                }
            }
            if out.len() > MAX_CHARS || head.len() < shown.len() {
                out.truncate(MAX_CHARS);
                out.push(('…', None));
                cut = true;
            }
            lines.push(out);
            at += line.len();
        }
        PictureCode { first: first + 1, lines: dedent(lines), cut }
    }
}

/// Takes away the indent that all the lines have.
fn dedent(lines: Vec<Vec<(char, Option<Highlight>)>>) -> Vec<PictureLine> {
    let indent = lines.iter().filter_map(|l| l.iter().position(|(c, _)| *c != ' ')).min().unwrap_or(0);
    let line = |l: Vec<(char, Option<Highlight>)>| {
        let mut out = PictureLine { text: String::new(), colors: Vec::new() };
        for (c, kind) in l.into_iter().skip(indent) {
            let start = out.text.len();
            out.text.push(c);
            let Some(kind) = kind else { continue };
            match out.colors.last_mut() {
                Some((r, k)) if *k == kind && r.end == start => r.end = out.text.len(),
                _ => out.colors.push((start..out.text.len(), kind)),
            }
        }
        out.text.truncate(out.text.trim_end().len());
        out.colors.iter_mut().for_each(|(r, _)| r.end = r.end.min(out.text.len()));
        out.colors.retain(|(r, _)| !r.is_empty());
        out
    };
    lines.into_iter().map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_indent_goes() {
        let line = |s: &str| s.chars().map(|c| (c, (c == 'é').then_some(Highlight::String))).collect::<Vec<_>>();
        let out = dedent(vec![line("    aéé  "), line(""), line("      é")]);
        assert_eq!(out[0], PictureLine { text: "aéé".into(), colors: vec![(1..5, Highlight::String)] });
        assert_eq!(out[1].text, "");
        assert_eq!(out[2], PictureLine { text: "  é".into(), colors: vec![(2..4, Highlight::String)] });
    }
}
