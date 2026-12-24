//! HTML in and out: a document written as HTML, foreign HTML (the outputs of a notebook)
//! reduced to harmless markup, and HTML read into the preview's blocks (a rendered template).

use crate::{attr, decode_entities, Align, Block, BlockKind, Builder, Document, Image, Piece, Rich, Style};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, LinkType, Tag, TagEnd};

/// Text as HTML shows it, in an attribute's quotes too.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + s.len() / 16);
    escape_to(s, &mut out);
    out
}

fn escape_to(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\0' => {}
            c => out.push(c),
        }
    }
}

/// Whether a link may stay a link: the web, mail, or a place in the same document.
fn safe_link(url: &str) -> bool {
    let u = url.trim();
    let lower = u.to_ascii_lowercase();
    !u.chars().any(char::is_control) && (["http://", "https://", "mailto:"].iter().any(|s| lower.starts_with(s)) || u.starts_with('#'))
}

// --- Reading -------------------------------------------------------------------------------

enum Token<'a> {
    Text(&'a str),
    /// A tag's name, and all that is between `<` and `>`.
    Open(String, &'a str),
    Close(String),
}

/// Elements whose content is not text of the page.
const HIDDEN: &[&str] =
    &["script", "style", "title", "template", "noscript", "iframe", "object", "embed", "svg", "math", "textarea", "xmp", "noembed", "noframes", "head"];

/// Reads tags leniently, in one pass. What is inside [`HIDDEN`] elements, comments and
/// declarations is skipped.
struct Tokens<'a> {
    rest: &'a str,
}

/// `needle` (lower case) in `s`, whatever its case.
fn find_ignoring_case(s: &str, needle: &str) -> Option<usize> {
    let n = needle.as_bytes();
    s.as_bytes().windows(n.len()).position(|w| w.eq_ignore_ascii_case(n))
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        loop {
            if self.rest.is_empty() {
                return None;
            }
            let after = self.rest.strip_prefix('<');
            let tag = after.filter(|r| r.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?')));
            let Some(tag) = tag else {
                // Text up to the next tag; a `<` alone is text.
                let from = usize::from(after.is_some());
                let end = self.rest[from..].find('<').map_or(self.rest.len(), |i| i + from);
                let (text, rest) = self.rest.split_at(end);
                self.rest = rest;
                return Some(Token::Text(text));
            };
            if let Some(comment) = tag.strip_prefix("!--") {
                self.rest = comment.find("-->").map_or("", |i| &comment[i + 3..]);
                continue;
            }
            // `>` in a quoted attribute does not end the tag.
            let mut quote = None;
            let end = tag.bytes().position(|b| match (quote, b) {
                (Some(q), b) if b == q => {
                    quote = None;
                    false
                }
                (None, b'"' | b'\'') => {
                    quote = Some(b);
                    false
                }
                (None, b'>') => true,
                _ => false,
            });
            let (inside, rest) = match end.or_else(|| tag.find('>')) {
                Some(e) => (&tag[..e], &tag[e + 1..]),
                None => (tag, ""),
            };
            self.rest = rest;
            if inside.starts_with(['!', '?']) {
                continue;
            }
            let (close, name) = match inside.strip_prefix('/') {
                Some(n) => (true, n),
                None => (false, inside),
            };
            let name = name.split(|c: char| c.is_ascii_whitespace() || c == '/').next().unwrap_or("").to_ascii_lowercase();
            if close {
                return Some(Token::Close(name));
            }
            if HIDDEN.contains(&name.as_str()) {
                if !inside.ends_with('/') && name != "embed" {
                    let close = format!("</{name}");
                    let at = find_ignoring_case(rest, &close);
                    self.rest = at.map_or("", |i| rest[i..].find('>').map_or("", |e| &rest[i + e + 1..]));
                }
                continue;
            }
            return Some(Token::Open(name, inside));
        }
    }
}

/// The markup that a foreign fragment keeps.
const ALLOWED: &[&str] = &[
    "table", "thead", "tbody", "tfoot", "tr", "th", "td", "caption", "p", "div", "span", "b", "strong", "i", "em", "u", "s", "sub", "sup", "small", "code",
    "pre", "ul", "ol", "li", "dl", "dt", "dd", "blockquote", "h1", "h2", "h3", "h4", "h5", "h6", "a", "br", "hr",
];

/// Foreign HTML with only text, tables, lists and simple styles left. It is written anew, tag
/// by tag: no scripts, styles, pictures, forms or attributes other than a table's spans and
/// links to the web, and every element closed.
pub fn sanitize(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut open: Vec<String> = Vec::new();
    for t in (Tokens { rest: html }) {
        match t {
            Token::Text(s) => escape_to(&decode_entities(s), &mut out),
            Token::Open(name, inside) => {
                if !ALLOWED.contains(&name.as_str()) || open.len() >= 200 {
                    continue;
                }
                out.push('<');
                out.push_str(&name);
                if matches!(name.as_str(), "td" | "th") {
                    for a in ["colspan", "rowspan"] {
                        if let Some(n) = attr(inside, a).and_then(|v| v.trim().parse::<u16>().ok()).filter(|n| (1..=1000).contains(n)) {
                            out.push_str(&format!(" {a}=\"{n}\""));
                        }
                    }
                }
                if let Some(url) = attr(inside, "href").filter(|u| name == "a" && safe_link(u)) {
                    out.push_str(&format!(" href=\"{}\" rel=\"noopener noreferrer\"", escape(url.trim())));
                }
                out.push('>');
                if !matches!(name.as_str(), "br" | "hr") {
                    open.push(name);
                }
            }
            Token::Close(name) => {
                if let Some(i) = open.iter().rposition(|o| *o == name) {
                    for o in open.drain(i..).rev() {
                        out.push_str(&format!("</{o}>"));
                    }
                }
            }
        }
    }
    for o in open.into_iter().rev() {
        out.push_str(&format!("</{o}>"));
    }
    out
}

/// What closes an element that [`Reader`] opened.
enum Ending {
    Block,
    Tag(TagEnd),
    Pre,
    Cell,
    None,
}

struct Reader {
    b: Builder,
    /// With the place that held before each.
    open: Vec<(String, Ending, usize)>,
    /// The places the elements were marked with; the first is none.
    places: Vec<(usize, usize)>,
    /// The one of the innermost marked element.
    place: usize,
    /// Inside `<pre>`: its text so far.
    pre: Option<String>,
    /// Tables inside a table are read as text of its cell.
    tables: usize,
    in_cell: bool,
    /// The text so far ends in a space (or a block starts).
    spaced: bool,
}

impl Reader {
    fn event(&mut self, e: Event) {
        self.b.event(e, self.place..self.place);
    }

    /// The place an element is marked with, else that of the element around it.
    fn place_of(&mut self, inside: &str) -> usize {
        let Some(at) = attr(inside, MARK).and_then(|v| v.split_once(':').and_then(|(f, l)| Some((f.parse().ok()?, l.parse().ok()?)))) else { return self.place };
        self.places.push(at);
        // A place is an offset for the builder, and the number of its block's line.
        self.b.line_starts.push(self.places.len() - 1);
        self.places.len() - 1
    }

    /// The end of a paragraph; in a table's cell, a space.
    fn break_block(&mut self) {
        if self.in_cell {
            self.text(" ");
        } else if self.b.table.is_none() {
            self.b.end_paragraph();
            self.spaced = true;
        }
    }

    fn text(&mut self, raw: &str) {
        let s = decode_entities(raw);
        if let Some(pre) = &mut self.pre {
            pre.push_str(&s);
            return;
        }
        // Between the rows of a table there is nothing but line breaks.
        if self.b.table.is_some() && !self.in_cell {
            return;
        }
        let mut out = String::new();
        for c in s.chars() {
            if matches!(c, ' ' | '\n' | '\t' | '\r') {
                if !self.spaced {
                    out.push(' ');
                }
                self.spaced = true;
            } else {
                out.push(c);
                self.spaced = false;
            }
        }
        if out.is_empty() {
            return;
        }
        if self.place == 0 || out == " " {
            return self.event(Event::Text(out.into()));
        }
        let place = self.place;
        let b = self.b.inline_buf(place);
        let start = b.cur.text.len();
        b.push_text(&out);
        let end = b.cur.text.len();
        b.cur.spans.push((start..end, Style::Place(place)));
    }

    fn start(&mut self, name: String, inside: &str) {
        if name == "li" && self.pre.is_none() && self.b.table.is_none() {
            // `<li>` closes the one before it.
            self.close_until("li", &["ul", "ol"]);
        }
        let around = self.place;
        self.place = self.place_of(inside);
        if !self.enter(name, inside, around) {
            self.place = around;
        }
    }

    /// Whether the element stays open.
    fn enter(&mut self, name: String, inside: &str, around: usize) -> bool {
        if self.pre.is_some() {
            if name == "br" {
                self.text("\n");
            }
            return false;
        }
        let style = |t: Tag<'static>| (t.to_end(), t);
        let level = |n: &str| match n.as_bytes()[1] {
            b'1' => HeadingLevel::H1,
            b'2' => HeadingLevel::H2,
            b'3' => HeadingLevel::H3,
            b'4' => HeadingLevel::H4,
            b'5' => HeadingLevel::H5,
            _ => HeadingLevel::H6,
        };
        let ending = match name.as_str() {
            "br" => {
                self.event(Event::HardBreak);
                self.spaced = true;
                return false;
            }
            "hr" => {
                self.break_block();
                if self.b.table.is_none() {
                    self.event(Event::Rule);
                }
                return false;
            }
            "img" => {
                let alt = attr(inside, "alt").or_else(|| attr(inside, "src")).unwrap_or_default();
                if self.b.table.is_none() || self.in_cell {
                    self.event(Event::Start(Tag::Image {
                        link_type: LinkType::Inline,
                        dest_url: attr(inside, "src").unwrap_or_default().into(),
                        title: "".into(),
                        id: "".into(),
                    }));
                    self.event(Event::Text(alt.into()));
                    self.event(Event::End(TagEnd::Image));
                }
                return false;
            }
            "input" => {
                let kind = attr(inside, "type").unwrap_or_default().to_ascii_lowercase();
                let value = attr(inside, "value").or_else(|| attr(inside, "placeholder")).unwrap_or_default();
                match kind.as_str() {
                    "hidden" => {}
                    "checkbox" | "radio" => self.text("☐ "),
                    _ => self.text(&format!("[ {} ] ", escape(&value))),
                }
                return false;
            }
            "b" | "strong" => {
                let (end, tag) = style(Tag::Strong);
                self.event(Event::Start(tag));
                Ending::Tag(end)
            }
            "i" | "em" => {
                let (end, tag) = style(Tag::Emphasis);
                self.event(Event::Start(tag));
                Ending::Tag(end)
            }
            "s" | "del" | "strike" => {
                let (end, tag) = style(Tag::Strikethrough);
                self.event(Event::Start(tag));
                Ending::Tag(end)
            }
            "a" => match attr(inside, "href") {
                Some(url) => {
                    let (end, tag) = style(Tag::Link { link_type: LinkType::Inline, dest_url: url.into(), title: "".into(), id: "".into() });
                    self.event(Event::Start(tag));
                    Ending::Tag(end)
                }
                None => Ending::None,
            },
            "table" => {
                self.tables += 1;
                if self.tables == 1 {
                    self.b.end_paragraph();
                    self.event(Event::Start(Tag::Table(Vec::<Alignment>::new())));
                }
                Ending::None
            }
            "tr" if self.tables == 1 => {
                self.close_cell();
                self.close_row();
                self.event(Event::Start(Tag::TableRow));
                Ending::None
            }
            "td" | "th" if self.tables == 1 => {
                self.close_cell();
                self.event(Event::Start(Tag::TableCell));
                self.in_cell = true;
                self.spaced = true;
                Ending::Cell
            }
            // Everything below makes blocks, which a table's cell has none of.
            _ if self.b.table.is_some() => {
                if BLOCKS.contains(&name.as_str()) || name.starts_with('h') && name.len() == 2 || matches!(name.as_str(), "li" | "tr" | "td" | "th") {
                    self.break_block();
                }
                Ending::None
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.break_block();
                self.event(Event::Start(Tag::Heading { level: level(&name), id: None, classes: Vec::new(), attrs: Vec::new() }));
                Ending::Tag(TagEnd::Heading(level(&name)))
            }
            "ul" | "ol" => {
                let start = (name == "ol").then(|| attr(inside, "start").and_then(|s| s.trim().parse().ok()).unwrap_or(1));
                self.event(Event::Start(Tag::List(start)));
                Ending::Tag(TagEnd::List(start.is_some()))
            }
            "li" => {
                // Without a list around there is one.
                if !self.open.iter().rev().any(|(n, ..)| n == "ul" || n == "ol") {
                    self.event(Event::Start(Tag::List(None)));
                    self.open.push(("ul".into(), Ending::Tag(TagEnd::List(false)), around));
                }
                self.event(Event::Start(Tag::Item));
                self.spaced = true;
                Ending::Tag(TagEnd::Item)
            }
            "blockquote" => {
                self.event(Event::Start(Tag::BlockQuote(None)));
                Ending::Tag(TagEnd::BlockQuote(None))
            }
            "pre" => {
                self.break_block();
                self.pre = Some(String::new());
                Ending::Pre
            }
            "button" => {
                self.text("[ ");
                Ending::None
            }
            n if BLOCKS.contains(&n) => {
                self.break_block();
                Ending::Block
            }
            _ => Ending::None,
        };
        self.open.push((name, ending, around));
        true
    }

    fn close_cell(&mut self) {
        if std::mem::take(&mut self.in_cell) {
            // Styles opened in the cell end with it.
            self.event(Event::End(TagEnd::TableCell));
        }
    }

    fn close_row(&mut self) {
        let row = self.b.table.as_ref().is_some_and(|t| !t.4.is_empty());
        if row {
            // The first row is the header, as the preview's tables have one.
            let head = self.b.table.as_ref().is_some_and(|t| t.2.is_empty());
            self.event(Event::End(if head { TagEnd::TableHead } else { TagEnd::TableRow }));
        }
    }

    /// Closes the innermost `name`, unless one of `stop` is inside it.
    fn close_until(&mut self, name: &str, stop: &[&str]) {
        let at = self.open.iter().rposition(|(n, ..)| n == name || stop.contains(&n.as_str()));
        if let Some(i) = at.filter(|&i| self.open[i].0 == name) {
            while self.open.len() > i {
                self.close_last();
            }
        }
    }

    fn close_last(&mut self) {
        let Some((name, ending, around)) = self.open.pop() else { return };
        match ending {
            Ending::Block => self.break_block(),
            Ending::Tag(end) => {
                self.event(Event::End(end));
                if matches!(end, TagEnd::Heading(_) | TagEnd::Item | TagEnd::List(_) | TagEnd::BlockQuote(_)) {
                    self.spaced = true;
                }
            }
            Ending::Pre => {
                let text = self.pre.take().unwrap_or_default();
                self.event(Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced("".into()))));
                self.event(Event::Text(text.strip_prefix('\n').map_or_else(|| text.clone(), str::to_string).into()));
                self.event(Event::End(TagEnd::CodeBlock));
            }
            Ending::Cell => self.close_cell(),
            Ending::None => {}
        }
        match name.as_str() {
            "table" => {
                self.tables = self.tables.saturating_sub(1);
                if self.tables == 0 {
                    self.close_cell();
                    self.close_row();
                    self.event(Event::End(TagEnd::Table));
                    self.spaced = true;
                }
            }
            "button" => self.text(" ] "),
            _ => {}
        }
        self.place = around;
    }
}

/// Elements that stand on lines of their own.
const BLOCKS: &[&str] = &[
    "p", "div", "section", "article", "header", "footer", "main", "nav", "aside", "form", "fieldset", "figure", "figcaption", "address", "dl", "dt", "dd",
    "option", "label", "details", "summary", "legend", "body", "ul", "ol",
];

/// The blocks of an HTML page: its text with headings, lists, tables, links and simple
/// styles. No CSS is applied and nothing is loaded.
pub fn parse(html: &str) -> Document {
    parse_marked(html).0
}

/// The attribute that says where an element was written: a file's number and a line.
pub const MARK: &str = "data-litebrisk-at";

/// `html` without the marks of its elements.
pub fn without_marks(html: &str) -> String {
    let mark = format!(" {MARK}=");
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(i) = rest.find(&mark) {
        out.push_str(&rest[..i]);
        rest = &rest[i + mark.len()..];
        rest = rest.trim_start_matches(|c: char| c.is_ascii_digit() || c == ':');
    }
    out.push_str(rest);
    out
}

/// [`parse`] of a page whose elements are marked with [`MARK`], and those marks. Text has the
/// number of its innermost element's mark as [`Style::Place`], a code block as its line; 0 is
/// no mark.
pub fn parse_marked(html: &str) -> (Document, Vec<(usize, usize)>) {
    let mut r = Reader { b: Builder::new(vec![0]), open: Vec::new(), places: vec![(0, 0)], place: 0, pre: None, tables: 0, in_cell: false, spaced: true };
    // `head` hides its title; without a closing tag it must not hide the page.
    let body = find_ignoring_case(html, "<body").map_or(html, |i| &html[i..]);
    for t in (Tokens { rest: body }) {
        match t {
            Token::Text(s) => r.text(s),
            Token::Open(name, inside) => r.start(name, inside),
            // A row and a cell end with their table at the latest.
            Token::Close(name) => match name.as_str() {
                "td" | "th" | "tr" if r.tables != 1 => {}
                "tr" => {
                    r.close_cell();
                    r.close_row();
                }
                n => r.close_until(n, if matches!(n, "table") { &[] } else { &["table"] }),
            },
        }
    }
    while !r.open.is_empty() {
        r.close_last();
    }
    (r.b.finish(), r.places)
}

// --- Writing -------------------------------------------------------------------------------

/// What a writer needs from outside to write a document as HTML.
pub struct Writer<'a> {
    /// A code block's language and text as HTML (escaped, with its colors).
    pub code: &'a dyn Fn(&str, &str) -> String,
    /// The address for a picture's source; None: its description is written instead.
    pub picture: &'a dyn Fn(&str) -> Option<String>,
}

impl Writer<'_> {
    pub fn write(&self, doc: &Document) -> String {
        let mut out = String::new();
        self.blocks(&doc.blocks, &mut out);
        out
    }

    fn blocks(&self, blocks: &[Block], out: &mut String) {
        for b in blocks {
            self.block(b, out);
            out.push('\n');
        }
    }

    fn block(&self, b: &Block, out: &mut String) {
        match &b.kind {
            BlockKind::Heading { level, text, anchor } => {
                out.push_str(&format!("<h{level} id=\"{}\">", escape(anchor)));
                self.rich(text, out);
                out.push_str(&format!("</h{level}>"));
            }
            BlockKind::Paragraph(pieces) => {
                out.push_str("<p>");
                for p in pieces {
                    match p {
                        Piece::Text(r) => self.rich(r, out),
                        Piece::Image(i) => self.image(i, out),
                    }
                    out.push(' ');
                }
                out.push_str("</p>");
            }
            BlockKind::List { start, items } => {
                match start {
                    Some(n) => out.push_str(&format!("<ol start=\"{n}\">")),
                    None => out.push_str("<ul>"),
                }
                for i in items {
                    out.push_str(if i.task.is_some() { "<li class=\"task\">" } else { "<li>" });
                    out.push_str(match i.task {
                        Some(true) => "☑ ",
                        Some(false) => "☐ ",
                        None => "",
                    });
                    match i.blocks.as_slice() {
                        // A tight item has no paragraph of its own.
                        [Block { kind: BlockKind::Paragraph(p), .. }, rest @ ..] if p.len() == 1 => {
                            if let Piece::Text(r) = &p[0] {
                                self.rich(r, out);
                            } else if let Piece::Image(i) = &p[0] {
                                self.image(i, out);
                            }
                            self.blocks(rest, out);
                        }
                        blocks => self.blocks(blocks, out),
                    }
                    out.push_str("</li>");
                }
                out.push_str(if start.is_some() { "</ol>" } else { "</ul>" });
            }
            BlockKind::Quote(b) => {
                out.push_str("<blockquote>");
                self.blocks(b, out);
                out.push_str("</blockquote>");
            }
            BlockKind::Code { lang, text } => {
                out.push_str("<pre><code>");
                out.push_str(&(self.code)(lang, text));
                out.push_str("</code></pre>");
            }
            BlockKind::Table { aligns, head, rows } => {
                let row = |cells: &[Rich], tag: &str, out: &mut String| {
                    out.push_str("<tr>");
                    for (c, r) in cells.iter().enumerate() {
                        let class = match aligns.get(c) {
                            Some(Align::Center) => " class=\"center\"",
                            Some(Align::Right) => " class=\"right\"",
                            _ => "",
                        };
                        out.push_str(&format!("<{tag}{class}>"));
                        self.rich(r, out);
                        out.push_str(&format!("</{tag}>"));
                    }
                    out.push_str("</tr>");
                };
                out.push_str("<table>");
                if !head.is_empty() {
                    out.push_str("<thead>");
                    row(head, "th", out);
                    out.push_str("</thead>");
                }
                out.push_str("<tbody>");
                rows.iter().for_each(|r| row(r, "td", out));
                out.push_str("</tbody></table>");
            }
            BlockKind::Rule => out.push_str("<hr>"),
        }
    }

    fn image(&self, i: &Image, out: &mut String) {
        match (self.picture)(&i.src) {
            Some(src) => out.push_str(&format!("<img src=\"{}\" alt=\"{}\">", escape(&src), escape(&i.alt))),
            None => out.push_str(&format!("<span class=\"missing\">[{}]</span>", escape(if i.alt.is_empty() { &i.src } else { &i.alt }))),
        }
    }

    /// Text with its styles; overlapping ones are cut at each other's edges.
    fn rich(&self, r: &Rich, out: &mut String) {
        let mut cuts: Vec<usize> = r.spans.iter().flat_map(|(s, _)| [s.start, s.end]).chain([0, r.text.len()]).collect();
        cuts.sort_unstable();
        cuts.dedup();
        for w in cuts.windows(2) {
            let Some(text) = r.text.get(w[0]..w[1]) else { continue };
            let mut close: Vec<&str> = Vec::new();
            for (s, style) in &r.spans {
                if s.start > w[0] || s.end < w[1] {
                    continue;
                }
                let (open, end) = match style {
                    Style::Bold => ("<strong>".to_string(), "</strong>"),
                    Style::Italic => ("<em>".to_string(), "</em>"),
                    Style::Code => ("<code>".to_string(), "</code>"),
                    Style::Strike => ("<s>".to_string(), "</s>"),
                    Style::Link(url) if safe_link(url) => (format!("<a href=\"{}\">", escape(url.trim())), "</a>"),
                    // A file of the project is not there for who reads the page.
                    Style::Link(_) | Style::Place(_) => continue,
                };
                out.push_str(&open);
                close.push(end);
            }
            out.push_str(&escape(text).replace('\n', "<br>"));
            close.iter().rev().for_each(|c| out.push_str(c));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(d: &Document) -> String {
        fn one(b: &Block, out: &mut Vec<String>) {
            let cells = |r: &[Rich]| r.iter().map(|c| c.text.trim().to_string()).collect::<Vec<_>>().join("|");
            match &b.kind {
                BlockKind::Heading { level, text, .. } => out.push(format!("h{level} {}", text.text)),
                BlockKind::Paragraph(p) => out.push(
                    p.iter()
                        .map(|p| match p {
                            Piece::Text(r) => r.text.clone(),
                            Piece::Image(i) => format!("<{}>", i.alt),
                        })
                        .collect::<Vec<_>>()
                        .join(" "),
                ),
                BlockKind::List { items, .. } => {
                    for i in items {
                        out.push("-".into());
                        i.blocks.iter().for_each(|b| one(b, out));
                    }
                }
                BlockKind::Quote(b) => b.iter().for_each(|b| one(b, out)),
                BlockKind::Code { text, .. } => out.push(format!("code {text}")),
                BlockKind::Table { head, rows, .. } => {
                    out.push(cells(head));
                    rows.iter().for_each(|r| out.push(cells(r)));
                }
                BlockKind::Rule => out.push("---".into()),
            }
        }
        let mut out = Vec::new();
        d.blocks.iter().for_each(|b| one(b, &mut out));
        out.join("\n")
    }

    #[test]
    fn a_page_becomes_blocks() {
        let page = "<!DOCTYPE html><html><head><title>T</title><style>p{}</style></head><body>\n<h1>Hi &amp; bye</h1>\n<p>One\n  <b>two</b>.<br>Three</p>\
                    <ul><li>a<li>b <ul><li>c</li></ul></li></ul><script>alert('<p>')</script>\
                    <table><thead><tr><th>N</th><th>V</th></tr></thead><tbody><tr><td><p>1</p></td><td>x</td></tr></tbody></table>\
                    <pre>\n a\n  b</pre><hr><img src=x.png alt=Logo><form><input value='q'><button>Go</button></form></body></html>";
        assert_eq!(
            plain(&parse(page)),
            "h1 Hi & bye\nOne two.\nThree\n-\na\n-\nb\n-\nc\nN|V\n1|x\ncode  a\n  b\n---\n<Logo>\n[ q ] [ Go ]"
        );
    }

    #[test]
    fn broken_pages_are_read() {
        for s in ["", "<", "<p", "</p>", "<table><td>1<td>2<tr><td>3", "<b><i>x</b></i>", "<!-- x", "<a href='", "&", "<script>", "a < b", "<li>x", "<ul></li></ul>x"] {
            let _ = parse(s);
            let _ = sanitize(s);
        }
        assert_eq!(plain(&parse("<table><tr><td>1<td>2<tr><td>3</table>after")), "1|2\n3\nafter");
        assert_eq!(plain(&parse("a < b and c > d")), "a < b and c > d");
        assert_eq!(plain(&parse("<table><tr><td>x<table><tr><td>in</td></tr></table></td><td>y</td></tr></table>")), "x in|y");
        let deep = "<div>".repeat(50_000) + "x" + &"<ul><li>".repeat(5_000);
        assert_eq!(plain(&parse(&deep)).split('\n').next(), Some("x"));
    }

    #[test]
    fn foreign_html_is_harmless() {
        let s = sanitize(
            "<div onclick=evil() style='x'><script>alert(1)</script><SCRIPT>2</SCRIPT ><img src=x onerror=alert(1)><svg><a href='javascript:x'>s</a></svg>\
             <a href=\"javascript:alert(1)\">a</a><a href='https://x.org/?a=1&amp;b=\"'>b</a><iframe src=//evil></iframe><td colspan=2 rowspan='x'>c</td>",
        );
        assert_eq!(s, "<div><a>a</a><a href=\"https://x.org/?a=1&amp;b=&quot;\" rel=\"noopener noreferrer\">b</a><td colspan=\"2\">c</td></div>");
        assert_eq!(sanitize("<b>x</i> &lt;script&gt;"), "<b>x &lt;script&gt;</b>");
        assert_eq!(sanitize("<a href=' java\nscript:x'>y</a><style>@import 'x'"), "<a>y</a>");
        assert_eq!(sanitize("<p title='>'>q</p><!--<b>-->"), "<p>q</p>");
        assert_eq!(sanitize("<meta http-equiv=refresh content=0><link rel=stylesheet href=x><base href=y>z"), "z");
    }

    #[test]
    fn a_document_is_written() {
        let d = crate::parse("# A <b>\n\nx **b *i*** [l](https://e.org) [f](a.py) ![p](a.png) ![q](b.png)\n\n- [x] t\n- u\n\n| a |\n|--:|\n| 1 |\n\n```py\n<\n```\n\n> q\n");
        let w = Writer { code: &|l, t| format!("{l}:{}", escape(t)), picture: &|s| (s == "a.png").then(|| "data:x".into()) };
        let h = w.write(&d);
        for part in [
            "<strong>b </strong><em><strong>i</strong></em>",
            "<a href=\"https://e.org\">l</a>",
            "<img src=\"data:x\" alt=\"p\">",
            "[q]",
            "<li class=\"task\">☑ t</li><li>u</li>",
            "<th class=\"right\">a</th>",
            "<pre><code>py:&lt;</code></pre>",
            "<blockquote><p>q </p>",
        ] {
            assert!(h.contains(part), "{part} in {h}");
        }
        assert!(!h.contains("a.py") && !h.contains("<b>"), "{h}");
    }

    #[test]
    fn marks_say_where_text_was_written() {
        let page = "<body data-litebrisk-at=0:1><h1 data-litebrisk-at=0:2>Hi <b data-litebrisk-at=1:7>you</b>!</h1>\n<ul><li data-litebrisk-at=0:4>one<li>two<li data-litebrisk-at=0:5>three</ul>\n<table><tr><td data-litebrisk-at=0:6>c</table><pre data-litebrisk-at=0:9>x\ny</pre>tail</body>";
        let (doc, places) = parse_marked(page);
        let clean = without_marks(page);
        assert_eq!(doc.blocks.len(), parse(&clean).blocks.len());
        assert!(!clean.contains(MARK) && clean.starts_with("<body><h1>Hi <b>you</b>!</h1>"), "{clean}");
        let at = |r: &Rich| r.spans.iter().filter_map(|(s, st)| if let Style::Place(p) = st { Some((r.text[s.clone()].to_string(), places[*p])) } else { None }).collect::<Vec<_>>();
        let BlockKind::Heading { text, .. } = &doc.blocks[0].kind else { panic!("{doc:?}") };
        assert_eq!(at(text), [("Hi ".to_string(), (0, 2)), ("you".into(), (1, 7)), ("!".into(), (0, 2))]);
        let BlockKind::List { items, .. } = &doc.blocks[1].kind else { panic!("{doc:?}") };
        let of = |i: usize| match &items[i].blocks[0].kind {
            BlockKind::Paragraph(p) => match &p[0] {
                Piece::Text(r) => at(r),
                p => panic!("{p:?}"),
            },
            b => panic!("{b:?}"),
        };
        assert_eq!(of(2), [("three".to_string(), (0, 5))]);
        assert_eq!((of(0), of(1)), (vec![("one".to_string(), (0, 4))], vec![("two".to_string(), (0, 1))]));
        let BlockKind::Table { head, .. } = &doc.blocks[2].kind else { panic!("{doc:?}") };
        assert_eq!(at(&head[0]), [("c".to_string(), (0, 6))]);
        assert_eq!(places[doc.blocks[3].line], (0, 9));
        // A page without marks has none.
        assert!(!format!("{:?}", parse("<p>a <b>b</b></p>")).contains("Place"));
    }
}
