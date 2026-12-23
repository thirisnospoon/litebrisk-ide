//! OpenDocument texts and presentations.

use crate::flow::{append, Flow, Inline};
use crate::package::{attr, child, tree, Node, Package, Pictures};
use crate::{Error, Names, Text};
use markdown::{Rich, Style};
use std::collections::HashMap;
use std::path::Path;

const MAX_SPACES: usize = 1000;

/// A character style's own properties and its parent.
#[derive(Clone, Default)]
struct TextStyle {
    bold: Option<bool>,
    italic: Option<bool>,
    strike: Option<bool>,
    parent: Option<String>,
}

#[derive(Default)]
struct Styles {
    text: HashMap<String, TextStyle>,
    /// Whether a list style's level is numbered.
    numbered: HashMap<(String, usize), bool>,
}

impl Styles {
    fn read(&mut self, root: Node) {
        for group in root.children().filter(|n| matches!(n.tag_name().name(), "styles" | "automatic-styles")) {
            for s in group.children().filter(|n| n.is_element()) {
                let Some(name) = attr(s, "name").map(str::to_string) else { continue };
                match s.tag_name().name() {
                    "style" => {
                        let p = child(s, "text-properties");
                        let get = |name| p.and_then(|p| attr(p, name));
                        let style = TextStyle {
                            bold: get("font-weight").map(|w| w == "bold" || w.parse::<u32>().is_ok_and(|w| w >= 600)),
                            italic: get("font-style").map(|s| s != "normal"),
                            strike: get("text-line-through-style").map(|s| s != "none"),
                            parent: attr(s, "parent-style-name").map(str::to_string),
                        };
                        self.text.insert(name, style);
                    }
                    "list-style" => {
                        for l in s.children().filter(|l| l.is_element()) {
                            let level = attr(l, "level").and_then(|v| v.parse().ok()).unwrap_or(1usize);
                            let number = l.tag_name().name() == "list-level-style-number" && attr(l, "num-format") != Some("");
                            self.numbered.insert((name.clone(), level), number);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn of(&self, name: Option<&str>) -> Vec<Style> {
        let (mut bold, mut italic, mut strike) = (None, None, None);
        let mut at = name;
        for _ in 0..20 {
            let Some(s) = at.and_then(|n| self.text.get(n)) else { break };
            bold = bold.or(s.bold);
            italic = italic.or(s.italic);
            strike = strike.or(s.strike);
            at = s.parent.as_deref();
        }
        [(bold, Style::Bold), (italic, Style::Italic), (strike, Style::Strike)].into_iter().filter(|(on, _)| *on == Some(true)).map(|(_, s)| s).collect()
    }
}

struct Reader {
    package: Package,
    styles: Styles,
    pictures: Pictures,
    notes: Vec<Rich>,
}

pub fn read(path: &Path, names: &Names) -> Result<Text, Error> {
    let mut package = Package::open(path)?;
    let mut styles = Styles::default();
    let text = package.text_or_empty("styles.xml")?;
    styles.read(tree(&text)?.root_element());
    let text = package.text("content.xml")?;
    let doc = tree(&text)?;
    let root = doc.root_element();
    styles.read(root);
    let mut r = Reader { package, styles, pictures: Pictures::default(), notes: Vec::new() };
    let mut flow = Flow::default();
    let body = child(root, "body").ok_or_else(|| Error::Broken("no document body".into()))?;
    for part in body.children().filter(|n| n.is_element()) {
        match part.tag_name().name() {
            "presentation" => {
                for (i, page) in part.children().filter(|n| n.tag_name().name() == "page").enumerate() {
                    r.slide(page, i + 1, names, &mut flow);
                }
            }
            _ => r.blocks(part, &mut flow),
        }
    }
    for (i, note) in std::mem::take(&mut r.notes).into_iter().enumerate() {
        let mut line = Inline::default();
        line.text(&format!("[{}] ", i + 1), &[]);
        line.rich(note);
        flow.paragraph(line);
    }
    Ok(flow.finish(r.pictures.list))
}

impl Reader {
    fn blocks(&mut self, parent: Node, flow: &mut Flow) {
        for n in parent.children().filter(|n| n.is_element()) {
            match n.tag_name().name() {
                "h" => {
                    let level = attr(n, "outline-level").and_then(|v| v.parse().ok()).unwrap_or(1);
                    let text = self.line(n);
                    flow.heading(level, text);
                }
                "p" => {
                    let text = self.line(n);
                    if attr(n, "style-name") == Some("Title") {
                        flow.heading(1, text);
                    } else {
                        flow.paragraph(text);
                    }
                }
                "list" => self.list(n, None, 0, flow),
                "table" => {
                    let mut rows = Vec::new();
                    self.rows(n, &mut rows);
                    flow.table(rows);
                }
                "section" | "index-body" | "table-of-content" | "illustration-index" | "alphabetical-index" | "text-box" | "g" | "frame" | "custom-shape" if !self.image(n, flow) => self.blocks(n, flow),
                _ => {}
            }
        }
    }

    /// A frame that is a picture.
    fn image(&mut self, n: Node, flow: &mut Flow) -> bool {
        let mut line = Inline::default();
        let found = n.tag_name().name() == "frame" && self.frame(n, &mut line);
        flow.paragraph(line);
        found
    }

    fn frame(&mut self, n: Node, out: &mut Inline) -> bool {
        // A chart or a formula has a picture of itself next to the object.
        let images: Vec<Node> = n.children().filter(|c| c.tag_name().name() == "image").collect();
        if images.is_empty() || child(n, "text-box").is_some() {
            return false;
        }
        let alt = child(n, "desc").or_else(|| child(n, "title")).and_then(|d| d.text()).or_else(|| attr(n, "name")).unwrap_or_default();
        let mut key = None;
        for i in images {
            let part = attr(i, "href").unwrap_or_default().trim_start_matches("./");
            // An address of the web or another file is not in the package.
            if key.is_none() && self.package.has(part) {
                key = self.pictures.add(&mut self.package, part);
            }
        }
        out.image(key.unwrap_or_default(), alt.to_string());
        true
    }

    fn list(&mut self, n: Node, style: Option<&str>, level: usize, flow: &mut Flow) {
        let style = attr(n, "style-name").or(style);
        let numbered = style.and_then(|s| self.styles.numbered.get(&(s.to_string(), level + 1))).copied().unwrap_or(false);
        let mut number = 0;
        for i in n.children().filter(|i| matches!(i.tag_name().name(), "list-item" | "list-header")) {
            let mut first = true;
            for b in i.children().filter(|b| b.is_element()) {
                match b.tag_name().name() {
                    "p" | "h" => {
                        let text = self.line(b);
                        if std::mem::take(&mut first) {
                            number += 1;
                            flow.item(level, numbered.then_some(number), text);
                        } else {
                            flow.more_of_item(text);
                        }
                    }
                    "list" if level < 9 => self.list(b, style, level + 1, flow),
                    _ => {}
                }
            }
        }
    }

    fn rows(&mut self, n: Node, out: &mut Vec<Vec<Rich>>) {
        for r in n.children().filter(|r| r.is_element()) {
            match r.tag_name().name() {
                "table-header-rows" | "table-row-group" | "table-rows" => self.rows(r, out),
                "table-row" => {
                    let mut row = Vec::new();
                    for c in r.children().filter(|c| matches!(c.tag_name().name(), "table-cell" | "covered-table-cell")) {
                        let mut cell = Rich::default();
                        self.cell(c, &mut cell);
                        let n = attr(c, "number-columns-repeated").and_then(|v| v.parse().ok()).unwrap_or(1usize).clamp(1, 64);
                        row.extend(std::iter::repeat_n(cell, n));
                    }
                    out.push(row);
                }
                _ => {}
            }
        }
    }

    fn cell(&mut self, parent: Node, out: &mut Rich) {
        for n in parent.children().filter(|n| n.is_element()) {
            match n.tag_name().name() {
                "p" | "h" => {
                    let text = self.line(n).into_rich();
                    append(out, text, "\n");
                }
                "list" | "list-item" | "table" | "table-row" | "table-cell" | "section" => self.cell(n, out),
                _ => {}
            }
        }
    }

    fn line(&mut self, p: Node) -> Inline {
        let mut out = Inline::default();
        self.inline(p, &[], &mut out);
        out
    }

    fn inline(&mut self, parent: Node, styles: &[Style], out: &mut Inline) {
        for n in parent.children() {
            if n.is_text() {
                // Spaces in the file are collapsed; those of the text are `text:s`.
                let mut text = String::new();
                for c in n.text().unwrap_or_default().chars() {
                    let space = matches!(c, ' ' | '\t' | '\n' | '\r');
                    if !(space && text.ends_with(' ')) {
                        text.push(if space { ' ' } else { c });
                    }
                }
                out.text(&text, styles);
                continue;
            }
            match n.tag_name().name() {
                "span" => {
                    let mut own = self.styles.of(attr(n, "style-name"));
                    own.extend(styles.iter().filter(|s| !own.contains(s)).cloned().collect::<Vec<_>>());
                    self.inline(n, &own, out);
                }
                "a" => {
                    let mut own = styles.to_vec();
                    own.extend(attr(n, "href").map(|h| Style::Link(h.to_string())));
                    self.inline(n, &own, out);
                }
                "s" => out.text(&" ".repeat(attr(n, "c").and_then(|c| c.parse().ok()).unwrap_or(1).min(MAX_SPACES)), styles),
                "tab" => out.text("\t", styles),
                "line-break" => out.text("\n", styles),
                "note" => {
                    let mut note = Rich::default();
                    if let Some(b) = child(n, "note-body") {
                        self.cell(b, &mut note);
                    }
                    self.notes.push(note);
                    out.text(&format!("[{}]", self.notes.len()), &[]);
                }
                "frame" => {
                    if !self.frame(n, out) {
                        let mut text = Rich::default();
                        if let Some(b) = child(n, "text-box") {
                            self.cell(b, &mut text);
                        }
                        out.rich(text);
                    }
                }
                "annotation" | "annotation-end" | "tracked-changes" | "change" | "change-start" | "change-end" => {}
                _ if n.is_element() => self.inline(n, styles, out),
                _ => {}
            }
        }
    }

    fn slide(&mut self, page: Node, number: usize, names: &Names, flow: &mut Flow) {
        let class = |n: &Node| attr(*n, "class").unwrap_or_default().to_string();
        let mut title = Rich { text: names.slide.replace("{n}", &number.to_string()), spans: Vec::new() };
        if let Some(f) = page.children().find(|n| class(n) == "title") {
            let mut text = Rich::default();
            child(f, "text-box").into_iter().for_each(|b| self.cell(b, &mut text));
            text.text = text.text.replace('\n', " ");
            append(&mut title, text, ". ");
        }
        flow.heading_text(2, title);
        for n in page.children().filter(|n| n.is_element()) {
            match n.tag_name().name() {
                "notes" => {
                    let mut text = Rich::default();
                    for f in n.children().filter(|f| class(f) == "notes") {
                        child(f, "text-box").into_iter().for_each(|b| self.cell(b, &mut text));
                    }
                    if !text.text.is_empty() {
                        let mut line = Inline::default();
                        line.text(&format!("{} ", names.notes), &[Style::Bold]);
                        line.rich(text);
                        flow.paragraph(line);
                    }
                }
                _ if class(&n) == "title" => {}
                _ => {
                    if !self.image(n, flow) {
                        self.blocks(n, flow);
                    }
                }
            }
        }
    }
}
