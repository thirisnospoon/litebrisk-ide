//! Presentations: every slide's title, text, tables and pictures, one after another.

use crate::flow::{append, Flow, Inline};
use crate::package::{attr, child, main_part, relations, tree, Node, Package, Pictures, Relations};
use crate::{Error, Names, Text};
use markdown::{Rich, Style};
use std::path::Path;

/// Slides read; a presentation of more is cut.
const MAX_SLIDES: usize = 2000;

pub fn read(path: &Path, names: &Names) -> Result<Text, Error> {
    let mut package = Package::open(path)?;
    let main = main_part(&mut package, "ppt/presentation.xml")?;
    let rels = relations(&mut package, &main)?;
    let text = package.text(&main)?;
    let doc = tree(&text)?;
    let list = child(doc.root_element(), "sldIdLst");
    let mut flow = Flow::default();
    let mut pictures = Pictures::default();
    for (i, s) in list.into_iter().flat_map(|l| l.children()).filter(|s| s.is_element()).take(MAX_SLIDES).enumerate() {
        let id = s.attributes().find(|a| a.name() == "id" && a.namespace().is_some()).map(|a| a.value());
        let Some((part, _)) = id.and_then(|id| rels.get(id)).filter(|(part, outside)| !outside && package.has(part)) else { continue };
        let rels = relations(&mut package, part)?;
        let text = package.text(part)?;
        let doc = tree(&text)?;
        let root = doc.root_element();
        let hidden = attr(root, "show") == Some("0");
        let mut slide = Slide { package: &mut package, relations: &rels, pictures: &mut pictures, flow: &mut flow };
        slide.title(root, if hidden { &names.hidden_slide } else { &names.slide }, i + 1);
        if let Some(t) = child(root, "cSld").and_then(|c| child(c, "spTree")) {
            slide.shapes(t);
        }
        let notes = rels.values().map(|(p, _)| p).find(|p| p.contains("notesSlides/")).cloned();
        if let Some(notes) = notes.filter(|n| package.has(n)) {
            let text = package.text(&notes)?;
            notes_of(tree(&text)?.root_element(), names, &mut flow);
        }
    }
    Ok(flow.finish(pictures.list))
}

/// The speaker's notes: the body of the notes page.
fn notes_of(root: Node, names: &Names, flow: &mut Flow) {
    let body = root.descendants().find(|n| n.tag_name().name() == "sp" && placeholder(*n) == Some("body"));
    let mut text = Rich::default();
    for p in body.and_then(|b| child(b, "txBody")).into_iter().flat_map(|b| b.children()).filter(|p| p.tag_name().name() == "p") {
        append(&mut text, line(p, &Relations::new()).into_rich(), "\n");
    }
    if !text.text.is_empty() {
        let mut out = Inline::default();
        out.text(&format!("{} ", names.notes), &[Style::Bold]);
        out.rich(text);
        flow.paragraph(out);
    }
}

/// What a shape stands for in the slide's layout.
fn placeholder<'a>(sp: Node<'a, '_>) -> Option<&'a str> {
    let ph = child(sp, "nvSpPr").and_then(|n| child(n, "nvPr")).and_then(|n| child(n, "ph"))?;
    Some(attr(ph, "type").unwrap_or("body"))
}

fn is_title(sp: Node) -> bool {
    matches!(placeholder(sp), Some("title" | "ctrTitle"))
}

fn line(p: Node, relations: &Relations) -> Inline {
    let mut out = Inline::default();
    for n in p.children().filter(|n| n.is_element()) {
        match n.tag_name().name() {
            "r" | "fld" => {
                let props = child(n, "rPr");
                let mut styles = Vec::new();
                for (name, style) in [("b", Style::Bold), ("i", Style::Italic)] {
                    if props.and_then(|p| attr(p, name)).is_some_and(|v| matches!(v, "1" | "true")) {
                        styles.push(style);
                    }
                }
                if props.and_then(|p| attr(p, "strike")).is_some_and(|v| v != "noStrike") {
                    styles.push(Style::Strike);
                }
                let link = props.and_then(|p| child(p, "hlinkClick")).and_then(|h| attr(h, "id")).and_then(|id| relations.get(id));
                if let Some((url, true)) = link {
                    styles.push(Style::Link(url.clone()));
                }
                out.text(child(n, "t").and_then(|t| t.text()).unwrap_or_default(), &styles);
            }
            "br" => out.text("\n", &[]),
            _ => {}
        }
    }
    out
}

struct Slide<'a> {
    package: &'a mut Package,
    relations: &'a Relations,
    pictures: &'a mut Pictures,
    flow: &'a mut Flow,
}

impl Slide<'_> {
    fn title(&mut self, root: Node, name: &str, number: usize) {
        let mut text = Rich { text: name.replace("{n}", &number.to_string()), spans: Vec::new() };
        let shape = root.descendants().find(|n| n.tag_name().name() == "sp" && is_title(*n));
        let mut title = Rich::default();
        for p in shape.and_then(|s| child(s, "txBody")).into_iter().flat_map(|b| b.children()).filter(|p| p.tag_name().name() == "p") {
            append(&mut title, line(p, self.relations).into_rich(), " ");
        }
        // Its line breaks are for the slide's width.
        title.text = title.text.replace(['\n', '\u{b}'], " ");
        append(&mut text, title, ". ");
        self.flow.heading_text(2, text);
    }

    fn shapes(&mut self, parent: Node) {
        for n in parent.children().filter(|n| n.is_element()) {
            match n.tag_name().name() {
                "sp" if !is_title(n) && !matches!(placeholder(n), Some("sldNum" | "dt" | "ftr")) => {
                    let body = placeholder(n).is_some_and(|p| p != "subTitle");
                    for p in child(n, "txBody").into_iter().flat_map(|b| b.children()).filter(|p| p.tag_name().name() == "p") {
                        self.paragraph(p, body);
                    }
                }
                "grpSp" => self.shapes(n),
                "graphicFrame" => {
                    if let Some(t) = n.descendants().find(|d| d.tag_name().name() == "tbl") {
                        self.table(t);
                    }
                }
                "pic" => self.picture(n),
                "AlternateContent" => {
                    if let Some(c) = child(n, "Choice").or_else(|| child(n, "Fallback")) {
                        self.shapes(c);
                    }
                }
                _ => {}
            }
        }
    }

    /// The text of a layout's body is a list unless a paragraph has no bullet; other shapes'
    /// is, when it has one.
    fn paragraph(&mut self, p: Node, body: bool) {
        let props = child(p, "pPr");
        let has = |name| props.is_some_and(|p| child(p, name).is_some());
        let level = props.and_then(|p| attr(p, "lvl")).and_then(|v| v.parse().ok()).unwrap_or(0usize).min(8);
        let text = line(p, self.relations);
        if has("buAutoNum") {
            self.flow.item(level, Some(1), text);
        } else if has("buChar") || has("buBlip") || body && !has("buNone") {
            self.flow.item(level, None, text);
        } else {
            self.flow.paragraph(text);
        }
    }

    fn table(&mut self, t: Node) {
        let mut rows = Vec::new();
        for r in t.children().filter(|r| r.tag_name().name() == "tr") {
            let mut row = Vec::new();
            for c in r.children().filter(|c| c.tag_name().name() == "tc") {
                let mut cell = Rich::default();
                for p in child(c, "txBody").into_iter().flat_map(|b| b.children()).filter(|p| p.tag_name().name() == "p") {
                    append(&mut cell, line(p, self.relations).into_rich(), "\n");
                }
                row.push(cell);
            }
            rows.push(row);
        }
        self.flow.table(rows);
    }

    fn picture(&mut self, n: Node) {
        let alt = child(n, "nvPicPr").and_then(|p| child(p, "cNvPr")).and_then(|p| attr(p, "descr").or_else(|| attr(p, "name"))).unwrap_or_default();
        let id = n.descendants().find(|d| d.tag_name().name() == "blip").and_then(|b| attr(b, "embed"));
        let part = id.and_then(|id| self.relations.get(id)).filter(|(_, outside)| !outside).map(|(p, _)| p.clone());
        let key = part.and_then(|p| self.pictures.add(self.package, &p));
        let mut out = Inline::default();
        out.image(key.unwrap_or_default(), alt.to_string());
        self.flow.paragraph(out);
    }
}
