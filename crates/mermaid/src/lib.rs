//! Mermaid diagrams for the Markdown preview: the source is parsed and laid out here into a
//! [`Diagram`], a list of shapes in its own coordinates, and the UI only paints them.
//!
//! Flowcharts, state diagrams, sequence diagrams and pie charts are drawn. Anything else, and
//! any line that is not understood, is an [`Error`]: the preview then shows the source,
//! because a diagram with a part missing would be worse than none. What only changes the look
//! or needs a browser (styles, classes, links, click actions, themes) is skipped.
//!
//! The source is untrusted: its size, the number of nodes and edges and the nesting are
//! limited, nothing recurses on the input, and the layout works on a bounded number of items.
//!
//! The IDE's own pictures (a database's tables, a project's imports) come as [`BoxGraph`]s and
//! share the layout and the shapes; [`svg()`] writes any diagram to a file.

mod boxes;
mod flow;
mod graph;
mod layout;
mod pie;
mod scene;
mod sequence;
mod shapes;
mod state;
mod svg;
mod text;

pub use boxes::{boxes, BoxEdge, BoxGraph, BoxNode, BoxPicture, BoxRow, Mark, EDGE_WIDTH};
pub use scene::{Align, Diagram, Ink, Point, Rect, Segment, Shape, Stroke};
pub use svg::svg;

/// Longer sources are not drawn.
const MAX_SOURCE: usize = 64 * 1024;
const MAX_NODES: usize = 500;
const MAX_EDGES: usize = 1000;
const MAX_DEPTH: usize = 16;

/// The width of a line of text: (text, font size, bold).
pub type Measure<'a> = &'a dyn Fn(&str, f32, bool) -> f32;

/// Why a diagram is not drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// A kind of diagram that is not drawn, by its keyword (`gantt`).
    Kind(String),
    /// The line (1-based, of the block) that is not understood.
    Line(usize),
    TooBig,
    Empty,
}

/// Whether a code block with this language is a diagram.
pub fn is_mermaid(lang: &str) -> bool {
    lang.eq_ignore_ascii_case("mermaid")
}

/// Parses and lays out `source`. Linear in the source and in the (limited) number of items;
/// meant for a background thread.
pub fn render(source: &str, measure: Measure) -> Result<Diagram, Error> {
    if source.len() > MAX_SOURCE {
        return Err(Error::TooBig);
    }
    let (text, title) = text::prepare(source)?;
    let start = text.find(|c: char| !c.is_whitespace() && c != ';').ok_or(Error::Empty)?;
    let line = text::line_of(&text, start);
    let head_end = text[start..].find(['\n', ';']).map_or(text.len(), |n| start + n);
    let head = text[start..head_end].trim();
    let (kind, options) = head.split_once(char::is_whitespace).unwrap_or((head, ""));
    let body = text::Lines { text: &text, at: head_end };
    let mut diagram = match kind {
        "graph" | "flowchart" | "flowchart-elk" => {
            let direction = match options.trim() {
                "" => graph::Direction::Down,
                o => graph::Direction::parse(o).ok_or(Error::Line(line))?,
            };
            shapes::draw(&flow::parse(body, direction, measure)?)?
        }
        "stateDiagram" | "stateDiagram-v2" if options.trim().is_empty() => shapes::draw(&state::parse(body, measure)?)?,
        "sequenceDiagram" if options.trim().is_empty() => sequence::render(body, measure)?,
        "pie" => pie::render(body, options, measure)?,
        "graph;" | "flowchart;" | "stateDiagram" | "stateDiagram-v2" | "sequenceDiagram" => return Err(Error::Line(line)),
        other => return Err(Error::Kind(other.chars().take(40).collect())),
    };
    if let Some(t) = title {
        diagram.add_title(&t, measure);
    }
    Ok(diagram)
}

#[cfg(test)]
mod tests;
