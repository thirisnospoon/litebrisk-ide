//! What a laid out diagram is made of: shapes in the diagram's own coordinates (pixels at
//! 100%, y down), with the role of each color instead of a color.

use crate::text::{Label, TITLE};
use crate::Measure;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

pub(crate) fn pt(x: f32, y: f32) -> Point {
    Point { x, y }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub(crate) fn around(c: Point, w: f32, h: f32) -> Rect {
        Rect { x: c.x - w / 2., y: c.y - h / 2., w, h }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub(crate) fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x <= self.right() && p.y >= self.y && p.y <= self.bottom()
    }
}

/// The role of a color; the theme gives the color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Text,
    /// Titles of groups, notes on edges.
    Muted,
    /// Edges, arrows, life lines.
    Line,
    NodeFill,
    NodeStroke,
    GroupFill,
    GroupStroke,
    /// What is behind the diagram: under a label it interrupts the line it sits on.
    Paper,
    NoteFill,
    NoteStroke,
    /// What is wrong: import cycles.
    Alert,
    AlertFill,
    /// One of a series of distinct colors (the slices of a pie).
    Series(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stroke {
    pub ink: Ink,
    pub width: f32,
    pub dashed: bool,
}

impl Stroke {
    pub(crate) fn new(ink: Ink, width: f32) -> Option<Stroke> {
        Some(Stroke { ink, width, dashed: false })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Segment {
    Move(Point),
    Line(Point),
    /// A cubic curve: two control points and the end.
    Curve(Point, Point, Point),
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Rect { rect: Rect, radius: f32, fill: Option<Ink>, stroke: Option<Stroke> },
    Path { path: Vec<Segment>, fill: Option<Ink>, stroke: Option<Stroke> },
    /// One line of text, vertically centered on `at.y`.
    Text { at: Point, align: Align, text: String, size: f32, bold: bool, ink: Ink },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Diagram {
    pub width: f32,
    pub height: f32,
    /// In painting order.
    pub shapes: Vec<Shape>,
}

impl Diagram {
    pub(crate) fn rect(&mut self, rect: Rect, radius: f32, fill: Option<Ink>, stroke: Option<Stroke>) {
        self.shapes.push(Shape::Rect { rect, radius, fill, stroke });
    }

    pub(crate) fn path(&mut self, path: Vec<Segment>, fill: Option<Ink>, stroke: Option<Stroke>) {
        self.shapes.push(Shape::Path { path, fill, stroke });
    }

    pub(crate) fn line(&mut self, a: Point, b: Point, stroke: Option<Stroke>) {
        self.path(vec![Segment::Move(a), Segment::Line(b)], None, stroke);
    }

    pub(crate) fn polygon(&mut self, points: &[Point], fill: Option<Ink>, stroke: Option<Stroke>) {
        let Some((first, rest)) = points.split_first() else { return };
        let path = std::iter::once(Segment::Move(*first)).chain(rest.iter().map(|p| Segment::Line(*p))).chain([Segment::Close]).collect();
        self.path(path, fill, stroke);
    }

    pub(crate) fn circle(&mut self, c: Point, r: f32, fill: Option<Ink>, stroke: Option<Stroke>) {
        self.rect(Rect::around(c, r * 2., r * 2.), r, fill, stroke);
    }

    /// The lines of `label`, centered on `c`.
    pub(crate) fn label(&mut self, label: &Label, c: Point, ink: Ink) {
        let top = c.y - label.h / 2.;
        for (i, l) in label.lines.iter().enumerate() {
            let at = pt(c.x, top + (i as f32 + 0.5) * label.line_height());
            self.shapes.push(Shape::Text { at, align: Align::Center, text: l.clone(), size: label.size, bold: label.bold, ink });
        }
    }

    /// A solid arrow head whose tip is `tip`, pointing along (`dx`, `dy`), a unit vector.
    pub(crate) fn arrow(&mut self, tip: Point, dx: f32, dy: f32, ink: Ink) {
        let base = pt(tip.x - dx * ARROW, tip.y - dy * ARROW);
        let side = ARROW * 0.48;
        self.polygon(&[tip, pt(base.x - dy * side, base.y + dx * side), pt(base.x + dy * side, base.y - dx * side)], Some(ink), None);
    }

    /// The diagram's title above it; everything moves down.
    pub(crate) fn add_title(&mut self, title: &str, measure: Measure) {
        let label = Label::new(title, TITLE, true, measure);
        let down = label.h + 14.;
        let right = ((label.w + 16. - self.width) / 2.).max(0.);
        let shift = |p: &mut Point| *p = pt(p.x + right, p.y + down);
        for s in &mut self.shapes {
            match s {
                Shape::Rect { rect, .. } => (rect.x, rect.y) = (rect.x + right, rect.y + down),
                Shape::Text { at, .. } => shift(at),
                Shape::Path { path, .. } => {
                    for seg in path {
                        match seg {
                            Segment::Move(p) | Segment::Line(p) => shift(p),
                            Segment::Curve(a, b, c) => [a, b, c].into_iter().for_each(shift),
                            Segment::Close => {}
                        }
                    }
                }
            }
        }
        self.width += right * 2.;
        self.height += down;
        self.label(&label, pt(self.width / 2., 4. + label.h / 2.), Ink::Text);
    }
}

/// The length of an arrow head.
pub(crate) const ARROW: f32 = 9.;
