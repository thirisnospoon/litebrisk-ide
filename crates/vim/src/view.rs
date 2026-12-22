//! The text as Vim sees it: lines without the empty one after a final newline, characters
//! with their combining marks, columns on screen, character classes.

use std::ops::Range;
use text::{Buffer, TextRope};

/// Columns between tab stops, as the editor draws them.
pub const TAB: usize = 4;

/// A combining mark: it belongs to the character before it, so no caret stops at it.
pub fn is_mark(c: char) -> bool {
    matches!(c as u32,
        0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x05BF | 0x05C1..=0x05C2 | 0x05C4..=0x05C5 | 0x05C7
        | 0x0610..=0x061A | 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06DC | 0x06DF..=0x06E4 | 0x06E7..=0x06E8 | 0x06EA..=0x06ED
        | 0x093C | 0x0941..=0x0948 | 0x094D | 0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E
        | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x200D | 0x20D0..=0x20FF | 0x3099..=0x309A | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F)
}

/// Drawn two columns wide: CJK and emoji.
fn is_wide(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115F | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xA000..=0xA4CF
        | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE6F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F | 0x1F900..=0x1F9FF | 0x20000..=0x3FFFD)
}

/// The class of a character for the word motions: 0 blank, 1 punctuation, 2 a word, more for
/// the scripts that are written without spaces. A `big` word (`W`) is anything not blank.
pub fn class(c: char, big: bool) -> u8 {
    if c.is_whitespace() {
        return 0;
    }
    if big {
        return 1;
    }
    match c as u32 {
        0x3041..=0x309F => 3,
        0x30A0..=0x30FF => 4,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFD => 5,
        0xAC00..=0xD7A3 => 6,
        _ if c.is_alphanumeric() || c == '_' || is_mark(c) => 2,
        _ => 1,
    }
}

pub fn is_word(c: char) -> bool {
    class(c, false) > 1
}

/// A text with Vim's idea of lines and characters. Positions are char indices.
#[derive(Clone, Copy)]
pub struct View<'a> {
    pub rope: &'a TextRope,
    empty_last: bool,
}

impl<'a> View<'a> {
    pub fn new(b: &'a Buffer) -> Self {
        Self { rope: b.rope(), empty_last: b.open_end }
    }

    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    /// The last line: the empty one after a final newline does not count, unless the text is
    /// one without a final newline.
    pub fn last_line(&self) -> usize {
        let n = self.rope.len_lines() - 1;
        if n > 0 && !self.empty_last && self.rope.line(n).len_chars() == 0 {
            n - 1
        } else {
            n
        }
    }

    /// The end of the last line.
    pub fn end(&self) -> usize {
        self.eol(self.last_line())
    }

    /// The last line has no line break.
    pub fn is_open(&self) -> bool {
        self.end() == self.len_chars()
    }

    /// The character at `p`; a line break at the end of the text.
    pub fn ch(&self, p: usize) -> char {
        if p < self.len_chars() {
            self.rope.char(p)
        } else {
            '\n'
        }
    }

    pub fn line_of(&self, p: usize) -> usize {
        self.rope.char_to_line(p.min(self.len_chars())).min(self.last_line())
    }

    pub fn start(&self, line: usize) -> usize {
        self.rope.line_to_char(line)
    }

    /// The end of a line, before its line break.
    pub fn eol(&self, line: usize) -> usize {
        let l = self.rope.line(line);
        let n = l.len_chars();
        self.start(line) + if n > 0 && l.char(n - 1) == '\n' { n - 1 } else { n }
    }

    /// A line with its line break.
    pub fn whole(&self, line: usize) -> Range<usize> {
        self.start(line)..(self.eol(line) + 1).min(self.len_chars())
    }

    pub fn is_empty_line(&self, line: usize) -> bool {
        self.rope.line(line).chars().next().is_none_or(|c| c == '\n')
    }

    pub fn is_blank(&self, line: usize) -> bool {
        self.rope.line(line).chars().all(char::is_whitespace)
    }

    pub fn line(&self, line: usize) -> String {
        self.slice(self.start(line)..self.eol(line))
    }

    pub fn slice(&self, r: Range<usize>) -> String {
        self.rope.slice(r).to_string()
    }

    /// The start of the character after the one at `p`.
    pub fn next(&self, p: usize) -> usize {
        let mut n = p + 1;
        while n < self.len_chars() && is_mark(self.rope.char(n)) {
            n += 1;
        }
        n.min(self.len_chars().max(p))
    }

    /// The start of the character before `p`.
    pub fn prev(&self, p: usize) -> usize {
        let mut n = p.saturating_sub(1);
        while n > 0 && is_mark(self.rope.char(n)) && self.rope.char(n - 1) != '\n' {
            n -= 1;
        }
        n
    }

    /// The last character of a line (its start when it is empty).
    pub fn last_on(&self, line: usize) -> usize {
        let (s, e) = (self.start(line), self.eol(line));
        if e > s {
            self.prev(e)
        } else {
            s
        }
    }

    /// Where the normal mode's caret can be, nearest to `p`.
    pub fn clamp(&self, p: usize) -> usize {
        let l = self.line_of(p);
        let p = p.min(self.last_on(l)).max(self.start(l));
        if p < self.len_chars() && p > self.start(l) && is_mark(self.rope.char(p)) {
            self.prev(p + 1)
        } else {
            p
        }
    }

    /// The first character of a line that is not blank, else its last.
    pub fn first_nonblank(&self, line: usize) -> usize {
        let (s, e) = (self.start(line), self.eol(line));
        (s..e).find(|&p| !self.rope.char(p).is_whitespace()).unwrap_or_else(|| self.last_on(line))
    }

    pub fn indent(&self, line: usize) -> String {
        self.rope.line(line).chars().take_while(|c| *c == ' ' || *c == '\t').collect()
    }

    fn width(c: char, col: usize) -> usize {
        match c {
            '\t' => TAB - col % TAB,
            c if is_mark(c) => 0,
            c if is_wide(c) => 2,
            _ => 1,
        }
    }

    /// The columns on screen of the character at `p` (one for a line break).
    pub fn columns(&self, p: usize) -> Range<usize> {
        let line = self.rope.char_to_line(p.min(self.len_chars()));
        let s = self.start(line);
        let mut col = 0;
        let mut it = self.rope.slice(s..).chars();
        for _ in s..p {
            col += Self::width(it.next().unwrap_or('\n'), col);
        }
        col..col + it.next().map_or(1, |c| Self::width(c, col).max(1))
    }

    pub fn column(&self, p: usize) -> usize {
        self.columns(p).start
    }

    /// The character of `line` that covers the screen column `col`; None past the line's end.
    pub fn at_column(&self, line: usize, col: usize) -> Option<usize> {
        let (s, e) = (self.start(line), self.eol(line));
        let mut c = 0;
        for (i, ch) in self.rope.slice(s..e).chars().enumerate() {
            let w = Self::width(ch, c);
            if w > 0 && col < c + w {
                return Some(s + i);
            }
            c += w;
        }
        None
    }

    /// The columns of a line's whole text.
    pub fn line_width(&self, line: usize) -> usize {
        self.rope.slice(self.start(line)..self.eol(line)).chars().fold(0, |c, ch| c + Self::width(ch, c))
    }

    /// The characters of `line` that touch the screen columns `cols`.
    pub fn block_part(&self, line: usize, cols: &Range<usize>) -> Range<usize> {
        let e = self.eol(line);
        let a = self.at_column(line, cols.start).unwrap_or(e);
        let z = match cols.end.checked_sub(1).and_then(|c| self.at_column(line, c)) {
            Some(p) => self.next(p).min(e),
            None => e,
        };
        a..z.max(a)
    }
}
