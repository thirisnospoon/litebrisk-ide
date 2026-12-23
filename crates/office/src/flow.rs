//! Blocks put together from paragraphs in the order they are read: list items by their level,
//! tables in parts that a list of blocks can draw one at a time.

use crate::Text;
use markdown::{slug, Align, Block, BlockKind, Document, Image, Item, Piece, Rich, Style};

/// Rows of a table in one block.
const TABLE_PART: usize = 40;
const MAX_COLUMNS: usize = 64;

/// The text of a paragraph being read.
#[derive(Clone, Debug, Default)]
pub struct Inline {
    pieces: Vec<Piece>,
    run: Rich,
}

impl Inline {
    pub fn text(&mut self, s: &str, styles: &[Style]) {
        if s.is_empty() {
            return;
        }
        let start = self.run.text.len();
        self.run.text.push_str(s);
        let end = self.run.text.len();
        for style in styles {
            match self.run.spans.iter_mut().find(|(r, x)| r.end == start && x == style) {
                Some((r, _)) => r.end = end,
                None => self.run.spans.push((start..end, style.clone())),
            }
        }
    }

    pub fn rich(&mut self, r: Rich) {
        append(&mut self.run, r, "");
    }

    pub fn image(&mut self, src: String, alt: String) {
        self.cut();
        self.pieces.push(Piece::Image(Image { src, alt, link: None }));
    }

    fn cut(&mut self) {
        let run = std::mem::take(&mut self.run);
        if !run.text.trim().is_empty() {
            self.pieces.push(Piece::Text(run));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty() && self.run.text.trim().is_empty()
    }

    /// Everything as text on its lines, for a cell of a table or a heading.
    pub fn into_rich(mut self) -> Rich {
        self.cut();
        let mut out = Rich::default();
        for p in self.pieces {
            let Piece::Text(r) = p else { continue };
            append(&mut out, r, " ");
        }
        out
    }

    fn into_pieces(mut self) -> Vec<Piece> {
        self.cut();
        self.pieces
    }
}

/// Adds `r` after `out` with `between` them.
pub fn append(out: &mut Rich, r: Rich, between: &str) {
    if r.text.trim().is_empty() {
        return;
    }
    if !out.text.is_empty() {
        out.text.push_str(between);
    }
    let base = out.text.len();
    out.text.push_str(&r.text);
    out.spans.extend(r.spans.into_iter().map(|(s, x)| (s.start + base..s.end + base, x)));
}

struct List {
    level: usize,
    start: Option<u64>,
    items: Vec<Item>,
}

#[derive(Default)]
pub struct Flow {
    blocks: Vec<Block>,
    lists: Vec<List>,
}

fn block(kind: BlockKind) -> Block {
    Block { line: 0, kind }
}

impl Flow {
    fn close_lists(&mut self, above: usize) {
        while self.lists.last().is_some_and(|l| l.level >= above) {
            let Some(l) = self.lists.pop() else { return };
            let b = block(BlockKind::List { start: l.start, items: l.items });
            match self.lists.last_mut().and_then(|p| p.items.last_mut()) {
                Some(i) => i.blocks.push(b),
                None => self.blocks.push(b),
            }
        }
    }

    fn push(&mut self, kind: BlockKind) {
        self.close_lists(0);
        self.blocks.push(block(kind));
    }

    pub fn heading(&mut self, level: u8, text: Inline) {
        self.heading_text(level, text.into_rich());
    }

    pub fn heading_text(&mut self, level: u8, text: Rich) {
        if !text.text.trim().is_empty() {
            let anchor = slug(&text.text);
            self.push(BlockKind::Heading { level: level.clamp(1, 6), text, anchor });
        }
    }

    pub fn paragraph(&mut self, text: Inline) {
        if !text.is_empty() {
            self.push(BlockKind::Paragraph(text.into_pieces()));
        }
    }

    /// A paragraph that is an item of a list at `level`, from 0; `number` in a numbered one.
    pub fn item(&mut self, level: usize, number: Option<u64>, text: Inline) {
        if text.is_empty() {
            return;
        }
        self.close_lists(level + 1);
        // A bulleted list does not go on as a numbered one.
        if self.lists.last().is_some_and(|l| l.level == level && l.start.is_some() != number.is_some()) {
            self.close_lists(level);
        }
        if self.lists.last().is_none_or(|l| l.level < level) {
            self.lists.push(List { level, start: number, items: Vec::new() });
        }
        if let Some(l) = self.lists.last_mut() {
            l.items.push(Item { task: None, blocks: vec![block(BlockKind::Paragraph(text.into_pieces()))] });
        }
    }

    /// One more paragraph of the last item.
    pub fn more_of_item(&mut self, text: Inline) {
        if text.is_empty() {
            return;
        }
        match self.lists.last_mut().and_then(|l| l.items.last_mut()) {
            Some(i) => i.blocks.push(block(BlockKind::Paragraph(text.into_pieces()))),
            None => self.paragraph(text),
        }
    }

    /// The first row is drawn as the header.
    pub fn table(&mut self, mut rows: Vec<Vec<Rich>>) {
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0).min(MAX_COLUMNS);
        if columns == 0 {
            return;
        }
        rows.iter_mut().for_each(|r| r.resize(columns, Rich::default()));
        let mut rows = rows.into_iter();
        let mut head = rows.next().unwrap_or_default();
        loop {
            let part: Vec<Vec<Rich>> = rows.by_ref().take(TABLE_PART).collect();
            if part.is_empty() && head.is_empty() {
                return;
            }
            self.push(BlockKind::Table { aligns: vec![Align::None; columns], head: std::mem::take(&mut head), rows: part });
        }
    }

    pub fn finish(mut self, pictures: Vec<crate::Picture>) -> Text {
        self.close_lists(0);
        Text { document: Document::new(self.blocks), pictures }
    }
}
