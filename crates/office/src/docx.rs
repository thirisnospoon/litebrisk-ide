//! Word documents: the text in its order with headings, lists, tables, links and pictures.
//! Accepted as they stand: insertions are text, deletions are not shown.

use crate::flow::{append, Flow, Inline};
use crate::package::{attr, child, main_part, on, relations, tree, val, Node, Package, Pictures, Relations};
use crate::{Error, Text};
use markdown::{Rich, Style};
use std::collections::HashMap;
use std::path::Path;

/// What a paragraph's style says.
#[derive(Clone, Copy, Default)]
struct ParagraphStyle {
    heading: Option<u8>,
    list: Option<(u32, usize)>,
}

struct Reader<'a> {
    package: Package,
    relations: &'a Relations,
    styles: HashMap<String, ParagraphStyle>,
    /// Whether a list's level is numbered, by the list and the level.
    numbered: HashMap<(u32, usize), bool>,
    counts: HashMap<(u32, usize), u64>,
    pictures: Pictures,
    /// Footnotes in the order of their marks: their id, in the endnotes or not.
    notes: Vec<(String, bool)>,
}

/// Text boxes found in a paragraph: they come after it.
type Boxes<'a, 'i> = Vec<Node<'a, 'i>>;

pub fn read(path: &Path) -> Result<Text, Error> {
    let mut package = Package::open(path)?;
    let main = main_part(&mut package, "word/document.xml")?;
    let relations = relations(&mut package, &main)?;
    let dir = main.rsplit_once('/').map_or(String::new(), |(d, _)| format!("{d}/"));
    let styles = styles(&package.text_or_empty(&format!("{dir}styles.xml"))?)?;
    let numbered = numbering(&package.text_or_empty(&format!("{dir}numbering.xml"))?)?;
    let text = package.text(&main)?;
    let doc = tree(&text)?;
    let body = child(doc.root_element(), "body").ok_or_else(|| Error::Broken("no document body".into()))?;
    let mut r =
        Reader { package, relations: &relations, styles, numbered, counts: HashMap::new(), pictures: Pictures::default(), notes: Vec::new() };
    let mut flow = Flow::default();
    r.blocks(body, &mut flow);
    r.footnotes(&dir, &mut flow)?;
    Ok(flow.finish(r.pictures.list))
}

fn styles(text: &str) -> Result<HashMap<String, ParagraphStyle>, Error> {
    let doc = tree(text)?;
    let mut raw = HashMap::new();
    for s in doc.root_element().children().filter(|s| s.tag_name().name() == "style") {
        let Some(id) = attr(s, "styleId") else { continue };
        let p = child(s, "pPr");
        let name = val(s, "name").unwrap_or_default().to_lowercase();
        let heading = match name.as_str() {
            "title" => Some(1),
            n => n
                .strip_prefix("heading ")
                .and_then(|n| n.trim().parse().ok())
                .or_else(|| p.and_then(|p| val(p, "outlineLvl")).and_then(|v| v.parse::<u8>().ok()).filter(|v| *v < 9).map(|v| v + 1)),
        };
        let own = ParagraphStyle { heading, list: p.and_then(list_of) };
        raw.insert(id.to_string(), (own, val(s, "basedOn").map(str::to_string)));
    }
    Ok(raw
        .keys()
        .map(|id| {
            let mut out = ParagraphStyle::default();
            let mut at = Some(id);
            // A chain longer than this is a loop.
            for _ in 0..20 {
                let Some((own, base)) = at.and_then(|id| raw.get(id)) else { break };
                out.heading = out.heading.or(own.heading);
                out.list = out.list.or(own.list);
                at = base.as_ref();
            }
            (id.clone(), out)
        })
        .collect())
}

/// The list and the level of a paragraph's properties. List 0 takes a paragraph out of the
/// list of its style.
fn list_of(p: Node) -> Option<(u32, usize)> {
    let n = child(p, "numPr")?;
    Some((val(n, "numId")?.parse().ok()?, val(n, "ilvl").and_then(|v| v.parse().ok()).unwrap_or(0).min(8)))
}

fn numbering(text: &str) -> Result<HashMap<(u32, usize), bool>, Error> {
    let doc = tree(text)?;
    let root = doc.root_element();
    let named = |name: &'static str| root.children().filter(move |n| n.tag_name().name() == name);
    let mut kinds: HashMap<&str, Vec<(usize, bool)>> = HashMap::new();
    for a in named("abstractNum") {
        let levels = a.children().filter(|l| l.tag_name().name() == "lvl").filter_map(|l| {
            let number = !matches!(val(l, "numFmt"), Some("bullet" | "none"));
            Some((attr(l, "ilvl")?.parse().ok()?, number))
        });
        kinds.insert(attr(a, "abstractNumId").unwrap_or_default(), levels.collect());
    }
    let mut out = HashMap::new();
    for n in named("num") {
        let Some(id) = attr(n, "numId").and_then(|v| v.parse().ok()) else { continue };
        for (level, number) in val(n, "abstractNumId").and_then(|a| kinds.get(a)).into_iter().flatten() {
            out.insert((id, *level), *number);
        }
    }
    Ok(out)
}

impl Reader<'_> {
    fn blocks(&mut self, parent: Node, flow: &mut Flow) {
        for n in parent.children().filter(|n| n.is_element()) {
            match n.tag_name().name() {
                "p" => self.paragraph(n, flow),
                "tbl" => {
                    let rows = self.table(n);
                    flow.table(rows);
                }
                "sdt" => {
                    if let Some(c) = child(n, "sdtContent") {
                        self.blocks(c, flow);
                    }
                }
                "ins" | "smartTag" | "customXml" | "moveTo" => self.blocks(n, flow),
                _ => {}
            }
        }
    }

    fn paragraph(&mut self, p: Node, flow: &mut Flow) {
        let props = child(p, "pPr");
        let style = props.and_then(|p| val(p, "pStyle")).and_then(|s| self.styles.get(s)).copied().unwrap_or_default();
        let outline = props.and_then(|p| val(p, "outlineLvl")).and_then(|v| v.parse::<u8>().ok()).filter(|v| *v < 9).map(|v| v + 1);
        let list = props.and_then(list_of).or(style.list).filter(|(id, _)| *id != 0);
        let mut text = Inline::default();
        let mut boxes = Vec::new();
        self.inline(p, None, &mut text, &mut boxes);
        match (outline.or(style.heading), list) {
            (Some(level), _) => flow.heading(level, text),
            (None, Some((id, level))) if !text.is_empty() => {
                let number = self.numbered.get(&(id, level)).copied().unwrap_or(false).then(|| {
                    // A number starts the deeper levels anew.
                    self.counts.retain(|(i, l), _| *i != id || *l <= level);
                    let n = self.counts.entry((id, level)).or_insert(0);
                    *n += 1;
                    *n
                });
                flow.item(level, number, text);
            }
            _ => flow.paragraph(text),
        }
        for b in boxes {
            self.blocks(b, flow);
        }
    }

    fn table(&mut self, t: Node) -> Vec<Vec<Rich>> {
        let mut rows = Vec::new();
        for r in t.children().filter(|r| r.tag_name().name() == "tr") {
            let mut row = Vec::new();
            for c in r.children().filter(|c| c.tag_name().name() == "tc") {
                let props = child(c, "tcPr");
                let mut cell = Rich::default();
                // The rest of a cell that goes over several rows repeats nothing.
                let continued = props.and_then(|p| child(p, "vMerge")).is_some_and(|m| attr(m, "val") != Some("restart"));
                if !continued {
                    self.cell(c, &mut cell);
                }
                row.push(cell);
                let span = props.and_then(|p| val(p, "gridSpan")).and_then(|v| v.parse().ok()).unwrap_or(1usize);
                row.extend(std::iter::repeat_n(Rich::default(), span.clamp(1, 64) - 1));
            }
            rows.push(row);
        }
        rows
    }

    /// The paragraphs of a cell on lines; a table inside it row by row.
    fn cell(&mut self, parent: Node, out: &mut Rich) {
        for n in parent.children().filter(|n| n.is_element()) {
            match n.tag_name().name() {
                "p" => {
                    let mut text = Inline::default();
                    self.inline(n, None, &mut text, &mut Vec::new());
                    append(out, text.into_rich(), "\n");
                }
                "tbl" | "tr" | "tc" | "sdt" | "sdtContent" | "ins" => self.cell(n, out),
                _ => {}
            }
        }
    }

    fn inline<'a, 'i>(&mut self, parent: Node<'a, 'i>, link: Option<&str>, out: &mut Inline, boxes: &mut Boxes<'a, 'i>) {
        for n in parent.children().filter(|n| n.is_element()) {
            match n.tag_name().name() {
                "r" => self.run(n, link, out, boxes),
                "hyperlink" => {
                    let url = n.attributes().find(|a| a.name() == "id").and_then(|a| self.relations.get(a.value())).filter(|(_, outside)| *outside);
                    let url = url.map(|(u, _)| u.clone());
                    self.inline(n, url.as_deref().or(link), out, boxes);
                }
                "ins" | "moveTo" | "smartTag" | "sdt" | "sdtContent" | "fldSimple" | "customXml" | "dir" | "bdo" => self.inline(n, link, out, boxes),
                // Formulas: their characters in order.
                "oMath" | "oMathPara" => {
                    let text: String = n.descendants().filter(|d| d.tag_name().name() == "t").filter_map(|d| d.text()).collect();
                    out.text(&text, &[Style::Italic]);
                }
                _ => {}
            }
        }
    }

    fn run<'a, 'i>(&mut self, r: Node<'a, 'i>, link: Option<&str>, out: &mut Inline, boxes: &mut Boxes<'a, 'i>) {
        let mut styles = Vec::new();
        if let Some(p) = child(r, "rPr") {
            if on(p, "vanish") {
                return;
            }
            for (name, style) in [("b", Style::Bold), ("i", Style::Italic), ("strike", Style::Strike)] {
                if on(p, name) {
                    styles.push(style);
                }
            }
        }
        if let Some(url) = link {
            styles.push(Style::Link(url.to_string()));
        }
        for n in r.children().filter(|n| n.is_element()) {
            match n.tag_name().name() {
                "t" => out.text(n.text().unwrap_or_default(), &styles),
                "tab" => out.text("\t", &styles),
                "br" if attr(n, "type") != Some("page") => out.text("\n", &styles),
                "cr" => out.text("\n", &styles),
                "noBreakHyphen" => out.text("\u{2011}", &styles),
                name @ ("footnoteReference" | "endnoteReference") => {
                    if let Some(id) = attr(n, "id") {
                        self.notes.push((id.to_string(), name == "endnoteReference"));
                        out.text(&format!("[{}]", self.notes.len()), &[]);
                    }
                }
                "drawing" | "pict" | "object" | "AlternateContent" => self.drawing(n, out, boxes),
                _ => {}
            }
        }
    }

    fn drawing<'a, 'i>(&mut self, n: Node<'a, 'i>, out: &mut Inline, boxes: &mut Boxes<'a, 'i>) {
        match n.tag_name().name() {
            // The same thing for newer and older programs.
            "AlternateContent" => {
                if let Some(c) = child(n, "Choice").or_else(|| child(n, "Fallback")) {
                    c.children().filter(|c| c.is_element()).for_each(|c| self.drawing(c, out, boxes));
                }
            }
            "txbxContent" => boxes.push(n),
            "blip" | "imagedata" => {
                let id = n.attributes().find(|a| matches!(a.name(), "embed" | "id") && a.namespace().is_some()).map(|a| a.value());
                // Linked pictures are outside the file: they are not loaded.
                let part = id.and_then(|id| self.relations.get(id)).filter(|(_, outside)| !outside).map(|(p, _)| p.clone());
                let inline = n.ancestors().find(|a| matches!(a.tag_name().name(), "inline" | "anchor"));
                let alt = inline.and_then(|i| child(i, "docPr")).and_then(|d| attr(d, "descr").or_else(|| attr(d, "name"))).unwrap_or_default();
                let key = part.as_deref().and_then(|p| self.pictures.add(&mut self.package, p));
                out.image(key.unwrap_or_default(), alt.to_string());
            }
            _ => n.children().filter(|c| c.is_element()).for_each(|c| self.drawing(c, out, boxes)),
        }
    }

    fn footnotes(&mut self, dir: &str, flow: &mut Flow) -> Result<(), Error> {
        let notes = std::mem::take(&mut self.notes);
        if notes.is_empty() {
            return Ok(());
        }
        let (foot, end) = (self.package.text_or_empty(&format!("{dir}footnotes.xml"))?, self.package.text_or_empty(&format!("{dir}endnotes.xml"))?);
        let (foot, end) = (tree(&foot)?, tree(&end)?);
        for (i, (id, in_end)) in notes.iter().enumerate() {
            let from = if *in_end { &end } else { &foot };
            let Some(n) = from.root_element().children().find(|n| attr(*n, "id") == Some(id)) else { continue };
            let mut cell = Rich::default();
            self.cell(n, &mut cell);
            let mut line = Inline::default();
            line.text(&format!("[{}] ", i + 1), &[]);
            line.rich(cell);
            flow.paragraph(line);
        }
        Ok(())
    }
}
