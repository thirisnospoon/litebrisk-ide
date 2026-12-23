//! Rich Text Format: the text with its styles, lists, tables, links and pictures. Written by
//! many programs, each in its own way; what is not known is passed over, as the format asks.

use crate::flow::{Flow, Inline};
use crate::package::{Pictures, PART};
use crate::{Error, Text};
use encoding_rs::Encoding;
use markdown::{Rich, Style};
use std::collections::HashMap;
use std::path::Path;

/// Where the text of a group goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum To {
    Text,
    Nowhere,
    Fonts,
    Stylesheet,
    /// The number or bullet of a list's item, as text for programs without lists.
    ListMark,
    /// What a field is: `HYPERLINK "…"`.
    Field,
    Picture,
}

#[derive(Clone)]
struct State {
    to: To,
    bold: bool,
    italic: bool,
    strike: bool,
    hidden: bool,
    /// Bytes that follow a `\u` for programs without Unicode.
    skip: usize,
    font: i32,
    link: Option<String>,
}

/// What the paragraph being read is.
#[derive(Clone, Default)]
struct Paragraph {
    outline: Option<u8>,
    style: i32,
    list: bool,
    level: usize,
    in_table: bool,
}

pub fn read(path: &Path) -> Result<Text, Error> {
    let size = std::fs::metadata(path)?.len();
    if size > 2 * PART {
        return Err(Error::TooLarge);
    }
    parse(&std::fs::read(path)?)
}

pub(crate) fn parse(bytes: &[u8]) -> Result<Text, Error> {
    if !bytes.trim_ascii_start().starts_with(b"{\\rtf") {
        return Err(Error::Broken("not an RTF file".into()));
    }
    Ok(Reader::new(bytes).read())
}

/// The encoding of a Windows code page.
fn code_page(n: i32) -> &'static Encoding {
    let label = match n {
        932 => "shift_jis",
        936 => "gbk",
        949 => "euc-kr",
        950 => "big5",
        874 => "windows-874",
        10000 => "macintosh",
        1250..=1258 => return Encoding::for_label(format!("windows-{n}").as_bytes()).unwrap_or(encoding_rs::WINDOWS_1252),
        65001 => "utf-8",
        _ => "windows-1252",
    };
    Encoding::for_label(label.as_bytes()).unwrap_or(encoding_rs::WINDOWS_1252)
}

/// The code page of a font's character set.
fn charset(n: i32) -> Option<&'static Encoding> {
    Some(code_page(match n {
        0 => 1252,
        77 => 10000,
        128 => 932,
        129 => 949,
        134 => 936,
        136 => 950,
        161 => 1253,
        162 => 1254,
        163 => 1258,
        177 => 1255,
        178 => 1256,
        186 => 1257,
        204 => 1251,
        222 => 874,
        238 => 1250,
        _ => return None,
    }))
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
    state: State,
    stack: Vec<State>,
    /// Groups inside groups past the limit: counted, not kept.
    deep: usize,
    encoding: &'static Encoding,
    fonts: HashMap<i32, &'static Encoding>,
    /// Bytes of the text not decoded yet: a character may be two `\'hh`.
    bytes: Vec<u8>,
    skip_left: usize,
    high: Option<u16>,
    /// The heading level of a style, and the one being read.
    headings: HashMap<i32, u8>,
    style: (i32, String),
    field: String,
    mark: String,
    picture: Vec<u8>,
    paragraph: Paragraph,
    line: Inline,
    cells: Vec<Rich>,
    rows: Vec<Vec<Rich>>,
    flow: Flow,
    pictures: Pictures,
}

const MAX_GROUPS: usize = 2000;

impl<'a> Reader<'a> {
    fn new(b: &'a [u8]) -> Self {
        let state = State { to: To::Text, bold: false, italic: false, strike: false, hidden: false, skip: 1, font: 0, link: None };
        Reader {
            b,
            at: 0,
            state,
            stack: Vec::new(),
            deep: 0,
            encoding: encoding_rs::WINDOWS_1252,
            fonts: HashMap::new(),
            bytes: Vec::new(),
            skip_left: 0,
            high: None,
            headings: HashMap::new(),
            style: (0, String::new()),
            field: String::new(),
            mark: String::new(),
            picture: Vec::new(),
            paragraph: Paragraph::default(),
            line: Inline::default(),
            cells: Vec::new(),
            rows: Vec::new(),
            flow: Flow::default(),
            pictures: Pictures::default(),
        }
    }

    fn read(mut self) -> Text {
        while let Some(&c) = self.b.get(self.at) {
            self.at += 1;
            match c {
                b'{' => {
                    self.flush();
                    self.skip_left = 0;
                    if self.stack.len() < MAX_GROUPS {
                        self.stack.push(self.state.clone());
                    } else {
                        self.deep += 1;
                    }
                }
                b'}' => self.end_group(),
                b'\\' => self.control(),
                b'\r' | b'\n' => {}
                c => self.byte(c),
            }
        }
        self.end_paragraph();
        self.end_table();
        self.flow.finish(self.pictures.list)
    }

    fn end_group(&mut self) {
        self.flush();
        self.skip_left = 0;
        if self.deep > 0 {
            self.deep -= 1;
            return;
        }
        let Some(outer) = self.stack.pop() else { return };
        match self.state.to {
            To::Stylesheet => {
                let name = self.style.1.trim().trim_end_matches(';').to_lowercase();
                let level = name.strip_prefix("heading ").and_then(|n| n.trim().parse().ok()).or((name == "title").then_some(1));
                if let Some(level) = level {
                    self.headings.insert(self.style.0, level);
                }
                self.style = (0, String::new());
            }
            To::Picture if outer.to != To::Picture => {
                let bytes = std::mem::take(&mut self.picture);
                let key = format!("picture {}", self.pictures.list.len() + 1);
                if let Some(key) = self.pictures.add_bytes(&key, bytes) {
                    self.line.image(key, String::new());
                }
            }
            To::Field if outer.to != To::Field => {
                let field = std::mem::take(&mut self.field);
                // `HYPERLINK \l "name"` is a place in the document.
                let address = field.trim().strip_prefix("HYPERLINK").map(str::trim).filter(|u| !u.starts_with('\\'));
                self.state = outer;
                // The text of the link is the next group inside the field's one.
                self.state.link = address.and_then(|u| u.trim_start_matches('"').split('"').next()).filter(|u| !u.is_empty()).map(str::to_string);
                return;
            }
            _ => {}
        }
        self.state = outer;
    }

    fn control(&mut self) {
        let Some(&c) = self.b.get(self.at) else { return };
        if !c.is_ascii_alphabetic() {
            self.at += 1;
            match c {
                b'\'' => {
                    let hex = self.b.get(self.at..self.at + 2).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
                    if let Some(b) = hex {
                        self.at += 2;
                        self.byte(b);
                    }
                }
                b'*' => {
                    // `{\*\name …}`: may be ignored by who does not know it.
                    let known: [&[u8]; 2] = [b"\\fldinst", b"\\shppict"];
                    if !known.iter().any(|k| self.b[self.at..].starts_with(k)) && self.state.to != To::Stylesheet {
                        self.state.to = To::Nowhere;
                    }
                }
                b'~' => self.text("\u{a0}"),
                b'_' => self.text("\u{2011}"),
                b'\r' | b'\n' => self.end_paragraph(),
                b'\\' | b'{' | b'}' => self.byte(c),
                _ => {}
            }
            return;
        }
        let start = self.at;
        while self.b.get(self.at).is_some_and(u8::is_ascii_alphabetic) && self.at - start < 40 {
            self.at += 1;
        }
        let word = std::str::from_utf8(&self.b[start..self.at]).unwrap_or_default();
        let digits = self.at;
        if self.b.get(self.at) == Some(&b'-') {
            self.at += 1;
        }
        while self.b.get(self.at).is_some_and(u8::is_ascii_digit) {
            self.at += 1;
        }
        let number: Option<i32> = std::str::from_utf8(&self.b[digits..self.at]).ok().and_then(|n| n.parse().ok());
        if self.b.get(self.at) == Some(&b' ') {
            self.at += 1;
        }
        self.word(word, number);
    }

    fn word(&mut self, word: &str, number: Option<i32>) {
        let on = number != Some(0);
        let n = number.unwrap_or(0);
        if word != "u" {
            self.flush();
        }
        if self.state.to == To::Nowhere && word != "bin" {
            return;
        }
        match word {
            "u" => {
                self.flush_bytes();
                self.unit(n as u16);
                self.skip_left = self.state.skip;
            }
            "uc" => self.state.skip = n.clamp(0, 16) as usize,
            "bin" => self.at = self.at.saturating_add(n.max(0) as usize).min(self.b.len()),
            "ansicpg" => self.encoding = code_page(n),
            "mac" => self.encoding = encoding_rs::MACINTOSH,
            "f" => self.state.font = n,
            "fcharset" if self.state.to == To::Fonts => {
                if let Some(e) = charset(n) {
                    self.fonts.insert(self.state.font, e);
                }
            }
            "fonttbl" => self.state.to = To::Fonts,
            "stylesheet" => self.state.to = To::Stylesheet,
            "colortbl" | "info" | "header" | "footer" | "headerl" | "headerr" | "headerf" | "footerl" | "footerr" | "footerf" | "object" | "nonshppict"
            | "listtable" | "listoverridetable" | "xe" | "tc" | "footnote" | "annotation" | "themedata" | "datastore" => self.state.to = To::Nowhere,
            "listtext" | "pntext" => {
                self.state.to = To::ListMark;
                self.mark.clear();
                self.paragraph.list = true;
            }
            "fldinst" => self.state.to = To::Field,
            "pict" if self.state.to == To::Text => {
                self.state.to = To::Picture;
                self.picture.clear();
            }
            "b" => self.state.bold = on,
            "i" => self.state.italic = on,
            "strike" | "striked" => self.state.strike = on,
            "v" => self.state.hidden = on,
            "plain" => (self.state.bold, self.state.italic, self.state.strike, self.state.hidden) = (false, false, false, false),
            "s" if self.state.to == To::Stylesheet => self.style.0 = n,
            "s" => self.paragraph.style = n,
            "pard" => self.paragraph = Paragraph::default(),
            "outlinelevel" if self.state.to == To::Text => self.paragraph.outline = u8::try_from(n + 1).ok().filter(|l| *l <= 9),
            "outlinelevel" if self.state.to == To::Stylesheet && (0..9).contains(&n) => {
                self.headings.insert(self.style.0, n as u8 + 1);
            }
            "ls" => self.paragraph.list = true,
            "ilvl" => self.paragraph.level = n.clamp(0, 8) as usize,
            "intbl" => self.paragraph.in_table = true,
            _ if self.state.to != To::Text && !matches!(word, "tab" | "emdash" | "endash" | "bullet") => {}
            "par" | "sect" | "page" => self.end_paragraph(),
            "line" => self.text("\n"),
            "tab" => self.text("\t"),
            "cell" | "nestcell" => {
                let line = std::mem::take(&mut self.line);
                self.cells.push(line.into_rich());
                self.paragraph.in_table = true;
            }
            "row" => {
                let cells = std::mem::take(&mut self.cells);
                self.rows.push(cells);
            }
            "emdash" => self.text("—"),
            "endash" => self.text("–"),
            "bullet" => self.text("•"),
            "lquote" => self.text("‘"),
            "rquote" => self.text("’"),
            "ldblquote" => self.text("“"),
            "rdblquote" => self.text("”"),
            _ => {}
        }
    }

    fn unit(&mut self, u: u16) {
        let pair = match self.high.take() {
            Some(h) => vec![h, u],
            None if (0xd800..0xdc00).contains(&u) => {
                self.high = Some(u);
                return;
            }
            None => vec![u],
        };
        let s = String::from_utf16_lossy(&pair);
        self.text(&s);
    }

    fn byte(&mut self, b: u8) {
        if self.skip_left > 0 {
            self.skip_left -= 1;
        } else if self.state.to == To::Picture {
            // Two hexadecimal digits a byte; the first waits in `bytes`.
            if let Some(d) = (b as char).to_digit(16) {
                match self.bytes.pop() {
                    Some(h) => self.picture.push(h << 4 | d as u8),
                    None => self.bytes.push(d as u8),
                }
            }
        } else if self.state.to != To::Nowhere {
            self.bytes.push(b);
        }
    }

    fn flush(&mut self) {
        self.flush_bytes();
        if self.high.take().is_some() {
            self.text("\u{fffd}");
        }
    }

    fn flush_bytes(&mut self) {
        let bytes = std::mem::take(&mut self.bytes);
        if bytes.is_empty() || self.state.to == To::Picture {
            return;
        }
        let encoding = self.fonts.get(&self.state.font).copied().unwrap_or(self.encoding);
        let (text, _) = encoding.decode_without_bom_handling(&bytes);
        self.text(&text);
    }

    fn text(&mut self, s: &str) {
        match self.state.to {
            To::Text if !self.state.hidden => {
                // A paragraph outside the table after one in it.
                if !self.rows.is_empty() && self.cells.is_empty() && !self.paragraph.in_table {
                    self.end_table();
                }
                let mut styles = Vec::new();
                for (on, style) in [(self.state.bold, Style::Bold), (self.state.italic, Style::Italic), (self.state.strike, Style::Strike)] {
                    if on {
                        styles.push(style);
                    }
                }
                styles.extend(self.state.link.clone().map(Style::Link));
                self.line.text(s, &styles);
            }
            To::ListMark => self.mark.push_str(s),
            To::Field => self.field.push_str(s),
            To::Stylesheet => self.style.1.push_str(s),
            _ => {}
        }
    }

    fn end_table(&mut self) {
        let rows = std::mem::take(&mut self.rows);
        self.flow.table(rows);
    }

    fn end_paragraph(&mut self) {
        self.flush();
        if self.paragraph.in_table {
            // A line of a cell; its end is `\cell`.
            self.line.text("\n", &[]);
            return;
        }
        let line = std::mem::take(&mut self.line);
        if !line.is_empty() {
            self.end_table();
        }
        let p = &self.paragraph;
        let heading = p.outline.or_else(|| self.headings.get(&p.style).copied());
        if let Some(level) = heading {
            self.flow.heading(level, line);
        } else if p.list {
            let digits: String = self.mark.chars().filter(char::is_ascii_digit).collect();
            let number = (!digits.is_empty()).then(|| digits.parse().unwrap_or(1));
            self.flow.item(p.level, number, line);
        } else {
            self.flow.paragraph(line);
        }
        self.mark.clear();
    }
}
