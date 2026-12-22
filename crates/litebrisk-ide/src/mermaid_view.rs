//! Draws the diagrams of the `mermaid` crate in the Markdown preview: the shapes with colors
//! of the theme, scaled down when the preview is narrower than the diagram.

use crate::theme::{ui_font, ui_scale, Theme};
use gpui::prelude::*;
use gpui::{
    font, px, quad, AnyElement, App, AvailableSpace, Bounds, ElementId, Font, FontWeight, GlobalElementId, Hsla, InspectorElementId, LayoutId, PathBuilder, Pixels,
    Point, SharedString, TextRun, TextSystem, Window,
};
use i18n::{tr, trf};
use mermaid::{Align, Diagram, Error, Ink, Segment, Shape, Stroke};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

/// A diagram ready to draw, or why its source is shown instead.
pub type Outcome = Result<Arc<Diagram>, Error>;

fn text_font(bold: bool) -> Font {
    let mut f = font(ui_font());
    if bold {
        f.weight = FontWeight::SEMIBOLD;
    }
    f
}

/// Lays out diagrams, measuring their texts with the UI font. Works on any thread.
pub struct Layouter {
    fonts: Arc<TextSystem>,
    /// Widths of characters at size 1, regular and bold.
    widths: RefCell<HashMap<(char, bool), f32>>,
}

impl Layouter {
    pub fn new(fonts: Arc<TextSystem>) -> Self {
        Layouter { fonts, widths: RefCell::default() }
    }

    pub fn layout(&self, source: &str) -> Outcome {
        mermaid::render(source, &|text, size, bold| text.chars().map(|c| self.char_width(c, bold)).sum::<f32>() * size).map(Arc::new)
    }

    fn char_width(&self, c: char, bold: bool) -> f32 {
        *self.widths.borrow_mut().entry((c, bold)).or_insert_with(|| {
            let id = self.fonts.resolve_font(&text_font(bold));
            // A character of another font (an ideograph, an emoji) is about as wide as high.
            self.fonts.advance(id, px(100.), c).map_or(1.1, |s| f32::from(s.width) / 100.)
        })
    }
}

/// One quiet line under the source of a diagram that is not drawn.
pub fn why_not(e: &Error) -> String {
    match e {
        Error::Kind(kind) => trf("Shown as source: {kind} diagrams are not drawn yet", &[("kind", kind)]),
        Error::Line(n) => trf("Shown as source: line {n} is not understood", &[("n", &n.to_string())]),
        Error::TooBig => tr("Shown as source: the diagram is too big to draw").into(),
        Error::Empty => tr("Shown as source: the diagram is empty").into(),
    }
}

pub fn diagram(d: Arc<Diagram>) -> AnyElement {
    DiagramElement(d).into_any_element()
}

/// `b` over `a` at `t`: opaque, so what is behind a shape does not show through.
fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    a.blend(b.opacity(t))
}

fn color(ink: Ink) -> Hsla {
    let paper = Theme::editor_bg();
    match ink {
        Ink::Text => Theme::text(),
        Ink::Muted => Theme::text_muted(),
        Ink::Line => mix(paper, Theme::text(), 0.62),
        Ink::NodeFill => mix(paper, Theme::accent(), 0.13),
        Ink::NodeStroke => mix(paper, Theme::accent(), 0.7),
        Ink::GroupFill => mix(paper, Theme::text(), 0.045),
        Ink::GroupStroke => mix(paper, Theme::text(), 0.25),
        Ink::Paper => paper,
        Ink::NoteFill => mix(paper, Theme::warning(), 0.16),
        Ink::NoteStroke => mix(paper, Theme::warning(), 0.5),
        Ink::Series(i) => Theme::graph_lane(i),
    }
}

struct DiagramElement(Arc<Diagram>);

impl IntoElement for DiagramElement {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for DiagramElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, _: &mut App) -> (LayoutId, ()) {
        let (w, h) = (self.0.width * ui_scale(), self.0.height * ui_scale());
        let style = gpui::Style { max_size: gpui::size(gpui::relative(1.).into(), gpui::Length::Auto), ..Default::default() };
        let id = window.request_measured_layout(style, move |known, available, _, _| {
            let room = known.width.map(f32::from).unwrap_or(match available.width {
                AvailableSpace::Definite(w) => f32::from(w),
                _ => w,
            });
            let scale = (room / w).min(1.);
            gpui::size(px(w * scale), px(h * scale))
        });
        (id, ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut Window, _: &mut App) {}

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let scale = f32::from(bounds.size.width) / self.0.width;
        let mask = window.content_mask().bounds;
        let place = Place { origin: bounds.origin, scale };
        // Only what is in view: a diagram may be much higher than the preview.
        let view = (f32::from(mask.top() - bounds.top()) / scale - 40., f32::from(mask.bottom() - bounds.top()) / scale + 40.);
        for s in &self.0.shapes {
            let (top, bottom) = extent(s);
            if bottom >= view.0 && top <= view.1 {
                place.paint(s, window, cx);
            }
        }
    }
}

/// The y a shape starts and ends at.
fn extent(s: &Shape) -> (f32, f32) {
    match s {
        Shape::Rect { rect, .. } => (rect.y, rect.bottom()),
        Shape::Text { at, .. } => (at.y, at.y),
        Shape::Path { path, .. } => path.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), seg| match seg {
            Segment::Move(p) | Segment::Line(p) | Segment::Curve(_, _, p) => (a.min(p.y), b.max(p.y)),
            Segment::Close => (a, b),
        }),
    }
}

/// Where the diagram is on the screen.
struct Place {
    origin: Point<Pixels>,
    scale: f32,
}

impl Place {
    fn at(&self, p: mermaid::Point) -> Point<Pixels> {
        self.origin + gpui::point(px(p.x * self.scale), px(p.y * self.scale))
    }

    fn paint(&self, shape: &Shape, window: &mut Window, cx: &mut App) {
        match shape {
            Shape::Rect { rect, radius, fill, stroke } => {
                let bounds = Bounds::new(self.at(mermaid::Point { x: rect.x, y: rect.y }), gpui::size(px(rect.w * self.scale), px(rect.h * self.scale)));
                let (width, line) = stroke.map_or((0., gpui::transparent_black()), |s| (s.width * self.scale, color(s.ink)));
                let fill = fill.map_or(gpui::transparent_black(), color);
                window.paint_quad(quad(bounds, px(radius * self.scale), fill, px(width), line, gpui::BorderStyle::Solid));
            }
            Shape::Path { path, fill, stroke } => {
                if let Some(f) = fill {
                    self.path(path, PathBuilder::fill(), color(*f), window);
                }
                if let Some(Stroke { ink, width, dashed }) = stroke {
                    let mut b = PathBuilder::stroke(px(width * self.scale));
                    if *dashed {
                        b = b.dash_array(&[px(4. * self.scale), px(4. * self.scale)]);
                    }
                    self.path(path, b, color(*ink), window);
                }
            }
            Shape::Text { at, align, text, size, bold, ink } => {
                let size = px(size * self.scale);
                let run = TextRun { len: text.len(), font: text_font(*bold), color: color(*ink), background_color: None, underline: None, strikethrough: None };
                let line = window.text_system().shape_line(SharedString::from(text.clone()), size, &[run], None);
                let height = size * 1.4;
                let at = self.at(*at);
                let left = if *align == Align::Center { at.x - line.width / 2. } else { at.x };
                // Nothing to do about a glyph that cannot be drawn.
                let _ = line.paint(gpui::point(left, at.y - height / 2.), height, window, cx);
            }
        }
    }

    fn path(&self, path: &[Segment], mut b: PathBuilder, color: Hsla, window: &mut Window) {
        for s in path {
            match s {
                Segment::Move(p) => b.move_to(self.at(*p)),
                Segment::Line(p) => b.line_to(self.at(*p)),
                Segment::Curve(c, d, p) => b.cubic_bezier_to(self.at(*p), self.at(*c), self.at(*d)),
                Segment::Close => b.close(),
            }
        }
        if let Ok(p) = b.build() {
            window.paint_path(p, color);
        }
    }
}
