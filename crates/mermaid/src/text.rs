//! The text of a diagram: comments and front matter taken out, labels cleaned and wrapped.

use crate::{Error, Measure};

pub const BODY: f32 = 14.;
pub const SMALL: f32 = 12.5;
pub const TITLE: f32 = 17.;
/// Labels are wrapped at about this width.
const WRAP: f32 = 220.;
/// A longer label is not a label.
const MAX_LABEL: usize = 2000;
/// A word longer than this is broken.
const MAX_WORD: usize = 60;

/// `source` without its front matter, comments and directives (their lines stay, empty, so
/// line numbers hold), and the title of the front matter.
pub fn prepare(source: &str) -> Result<(String, Option<String>), Error> {
    let mut out = String::with_capacity(source.len());
    let mut title = None;
    let mut front = None;
    let mut directive = false;
    for (n, line) in source.lines().enumerate() {
        let t = line.trim();
        if t == "---" && (front == Some(true) || (front.is_none() && out.trim().is_empty())) {
            front = Some(front.is_none());
        } else if front == Some(true) {
            if let Some(v) = t.strip_prefix("title:") {
                title = Some(clean(v.trim().trim_matches(['"', '\'']))).filter(|t| !t.is_empty());
            }
        } else if directive || t.starts_with("%%{") {
            directive = !t.contains("}%%");
            if !directive && !t.ends_with("}%%") {
                return Err(Error::Line(n + 1));
            }
        } else if !t.starts_with("%%") {
            out.push_str(line);
        }
        out.push('\n');
    }
    Ok((out, title))
}

/// The 1-based line of byte `at`.
pub fn line_of(text: &str, at: usize) -> usize {
    text.as_bytes()[..at.min(text.len())].iter().filter(|c| **c == b'\n').count() + 1
}

/// The rest of a source, for the diagrams read line by line.
#[derive(Clone, Copy)]
pub struct Lines<'a> {
    pub text: &'a str,
    pub at: usize,
}

impl<'a> Lines<'a> {
    /// The statements that are not empty, trimmed, with their line numbers. A `;` ends one
    /// too, unless it closes an entity (`#quot;`).
    pub fn statements(self) -> impl Iterator<Item = (usize, &'a str)> {
        let first = line_of(self.text, self.at);
        self.text[self.at..].split('\n').enumerate().flat_map(move |(n, line)| split_statements(line).map(move |s| (first + n, s))).filter(|(_, s)| !s.is_empty())
    }
}

fn split_statements(line: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(line);
    std::iter::from_fn(move || {
        let s = rest?;
        let mut entity = false;
        for (i, c) in s.char_indices() {
            match c {
                '#' | '&' => entity = true,
                ';' if entity => entity = false,
                ';' => {
                    rest = Some(&s[i + 1..]);
                    return Some(s[..i].trim());
                }
                c if !c.is_ascii_alphanumeric() => entity = false,
                _ => {}
            }
        }
        rest = None;
        Some(s.trim())
    })
}

/// A label as it reads: `<br>` is a line break, other HTML tags, Markdown marks of a
/// "`string`" and icon names go, entities are decoded.
pub fn clean(raw: &str) -> String {
    let mut s = raw.trim();
    let markdown = s.len() >= 2 && s.starts_with('`') && s.ends_with('`');
    if markdown {
        s = &s[1..s.len() - 1];
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        let mut skip = c.len_utf8();
        match c {
            '<' => match tag(rest) {
                Some(("br", len)) => {
                    out.push('\n');
                    skip = len;
                }
                Some((_, len)) => skip = len,
                None => out.push('<'),
            },
            '&' | '#' => match entity(rest) {
                Some((c, len)) => {
                    out.push(c);
                    skip = len;
                }
                None => out.push(c),
            },
            '\\' if rest.starts_with("\\n") => {
                out.push('\n');
                skip = 2;
            }
            '*' if markdown => {}
            'f' if rest.starts_with("fa:fa-") => skip = rest.find(char::is_whitespace).unwrap_or(rest.len()),
            c => out.push(c),
        }
        rest = &rest[skip..];
    }
    out.lines().map(str::trim).collect::<Vec<_>>().join("\n").trim().to_string()
}

/// An HTML tag of text formatting at the start of `s`: its name and length.
fn tag(s: &str) -> Option<(&str, usize)> {
    const NAMES: &[&str] = &["br", "b", "i", "u", "s", "em", "strong", "span", "div", "p", "small", "sub", "sup", "code", "font", "center", "a", "img"];
    let end = s.char_indices().take(300).find(|(_, c)| *c == '>')?.0;
    let inner = s[1..end].trim_start_matches('/');
    let name = &inner[..inner.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(inner.len())];
    NAMES.iter().find(|n| n.eq_ignore_ascii_case(name)).map(|n| (*n, end + 1))
}

/// `&amp;`, `#quot;`, `#35;`, `&#x41;` at the start of `s`: the character and the length.
fn entity(s: &str) -> Option<(char, usize)> {
    let end = s.char_indices().take(12).find(|(_, c)| *c == ';')?.0;
    let name = s[..end].trim_start_matches(['&', '#']);
    let c = match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "semi" => ';',
        "colon" => ':',
        "num" => '#',
        _ => {
            let n = match name.strip_prefix('x') {
                Some(h) => u32::from_str_radix(h, 16).ok()?,
                None => name.parse().ok()?,
            };
            char::from_u32(n).filter(|c| !c.is_control())?
        }
    };
    Some((c, end + 1))
}

/// Text cut into lines and measured.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Label {
    pub lines: Vec<String>,
    pub w: f32,
    pub h: f32,
    pub size: f32,
    pub bold: bool,
}

impl Label {
    /// `text` (cleaned) in lines of at most about [`WRAP`].
    pub fn new(text: &str, size: f32, bold: bool, measure: Measure) -> Label {
        let mut lines: Vec<String> = Vec::new();
        let mut w: f32 = 0.;
        let space = measure(" ", size, bold);
        for line in text.lines() {
            let (mut cur, mut cur_w) = (String::new(), 0.);
            for word in line.split_whitespace().flat_map(pieces) {
                let word_w = measure(word, size, bold);
                if !cur.is_empty() && cur_w + space + word_w > WRAP {
                    w = w.max(cur_w);
                    lines.push(std::mem::take(&mut cur));
                    cur_w = 0.;
                }
                if !cur.is_empty() {
                    cur.push(' ');
                    cur_w += space;
                }
                cur.push_str(word);
                cur_w += word_w;
            }
            w = w.max(cur_w);
            lines.push(cur);
        }
        let mut label = Label { lines, w: w.ceil(), h: 0., size, bold };
        label.h = label.lines.len() as f32 * label.line_height();
        label
    }

    /// The label of raw text from the source, or an error for a text too long to be one.
    pub fn of(raw: &str, size: f32, measure: Measure) -> Result<Label, Error> {
        if raw.len() > MAX_LABEL {
            return Err(Error::TooBig);
        }
        Ok(Label::new(&clean(raw), size, false, measure))
    }

    pub fn line_height(&self) -> f32 {
        (self.size * 1.4).round()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.iter().all(String::is_empty)
    }
}

/// `word` in pieces of at most [`MAX_WORD`] characters.
fn pieces(word: &str) -> impl Iterator<Item = &str> {
    let mut rest = word;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let cut = rest.char_indices().nth(MAX_WORD).map_or(rest.len(), |(i, _)| i);
        let (a, b) = rest.split_at(cut);
        rest = b;
        Some(a)
    })
}
