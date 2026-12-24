//! The rows on screen: which they are, their colors, and where the mouse is in them. Only
//! what is drawn is read, so a frame costs the same for any size of file.

use super::{secrets, BigView, Mode};
use crate::editor::line_height;
use crate::scrollbar::{self, Metrics};
use crate::theme::Theme;
use bigfile::doc::Selection;
use bigfile::rows::Row;
use bigfile::shown::Shown;
use bigfile::{lex, log, Rows, Source};
use gpui::prelude::*;
use gpui::{
    div, fill, font, point, px, size, App, Bounds, ContentMask, Context, DispatchPhase, Element, ElementId, ElementInputHandler, Entity, Focusable as _,
    GlobalElementId, Hsla, InspectorElementId, LayoutId, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollWheelEvent, ShapedLine, SharedString,
    Style, TextRun, Window,
};
use std::ops::Range;
use std::rc::Rc;
use syntax::Highlight;

/// Text before a row that says whether the row begins inside a string.
const BEFORE: usize = 4096;
/// How far up the record of a stack trace is looked for, to color its lines.
const RECORD: usize = 60;

/// The last frame's rows, for the mouse, the caret and scrolling.
pub(super) struct Laid {
    pub bounds: Bounds<Pixels>,
    pub text_x: Pixels,
    pub char_w: Pixels,
    pub columns: usize,
    pub rows: Vec<LaidRow>,
    /// Places that Hide Secrets hides.
    hidden: Vec<Range<usize>>,
    /// Where the last screenful starts, for this state of the text.
    end: (EndKey, usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct EndKey {
    version: (u64, u64, usize),
    columns: usize,
    rows: usize,
    wrap: bool,
    only: Option<usize>,
}

pub(super) struct LaidRow {
    pub row: Row,
    pub shown: Shown,
    pub line: ShapedLine,
}

impl LaidRow {
    /// Where a place of the row is drawn, from the text's left edge.
    pub fn x(&self, pos: usize) -> Pixels {
        self.line.x_for_index(self.shown.shown_at(pos.saturating_sub(self.row.start)))
    }
}

impl BigView {
    /// Whole rows that fit.
    pub(super) fn page(&self) -> usize {
        self.laid.as_ref().map_or(20, |l| (f32::from(l.bounds.size.height) / line_height()) as usize).max(1)
    }

    /// The first row starts where a row starts, and the text's end is not above the bottom.
    pub(super) fn snap_top(&mut self) {
        let page = self.page();
        let found = self.with_rows(|rows| {
            let first = rows.at(self.top)?;
            let shown = rows.from(first.start, page);
            // Too near the end: the last screenful.
            let short = shown.len() < page;
            Some((if short { rows.moved(usize::MAX, 1 - page as isize)?.start } else { first.start }, short))
        });
        if let Some((top, short)) = found {
            self.top = top;
            if short {
                self.offset = 0.;
            }
        }
    }

    /// Whether the end of the text is on screen, as of the last frame.
    pub(super) fn at_end(&self) -> bool {
        self.laid.as_ref().is_none_or(|l| self.top >= l.end.1)
    }

    /// Scrolls by pixels, down for a positive `dy`.
    pub(super) fn scroll_by(&mut self, dx: f32, dy: f32) {
        self.scroll_x = (self.scroll_x + dx).clamp(0., self.max_scroll_x());
        let lh = line_height();
        let y = self.offset + dy;
        let n = (y / lh).floor();
        let (top, page) = (self.top, self.page());
        let moved = self.with_rows(|rows| {
            let row = rows.moved(top, n as isize)?;
            let last = rows.moved(usize::MAX, 1 - page as isize)?;
            Some((row, rows.moved(top, n as isize - 1).filter(|_| n < 0.).is_some_and(|p| p.start == row.start), last))
        });
        let Some((row, at_start, last)) = moved else { return };
        (self.top, self.offset) = if row.start >= last.start {
            (last.start, 0.)
        } else if at_start && n < 0. {
            (row.start, 0.)
        } else {
            (row.start, y - n * lh)
        };
    }

    fn max_scroll_x(&self) -> f32 {
        let Some(l) = &self.laid else { return 0. };
        let widest = l.rows.iter().map(|r| f32::from(r.line.width)).fold(0., f32::max);
        let view = f32::from(l.bounds.right() - l.text_x);
        (widest + 4. * f32::from(l.char_w) - view).max(self.scroll_x.min(widest)).max(0.)
    }

    /// Brings the caret on screen; far away, to the middle.
    pub(super) fn reveal(&mut self) {
        let (head, page, top) = (self.selection().head, self.page(), self.top);
        let to = self.with_rows(|rows| {
            let row = rows.at(head)?;
            let first = rows.at(top)?;
            let seen = rows.from(first.start, page);
            if seen.iter().any(|r| r.start == row.start) {
                return None;
            }
            // Just past an edge: scroll by as little as it takes.
            let near = |r: Option<Row>| r.is_some_and(|r| r.start == row.start);
            Some(if near(rows.moved(first.start, -1)) {
                row.start
            } else if near(seen.last().and_then(|r| rows.next(r))) {
                rows.moved(first.start, 1)?.start
            } else {
                rows.moved(row.start, -(page as isize / 2))?.start
            })
        });
        if let Some(top) = to {
            (self.top, self.offset) = (top, 0.);
            self.snap_top();
        } else if self.with_rows(|rows| Some(rows.at(head)?.start == rows.at(top)?.start)).unwrap_or(false) {
            self.offset = 0.;
        }
        // Sideways, from the last frame's rows if the caret was on one; the next frame knows.
        self.reveal_x = true;
    }

    fn reveal_caret_x(&mut self) {
        if !std::mem::take(&mut self.reveal_x) {
            return;
        }
        let head = self.selection().head;
        let Some(l) = &self.laid else { return };
        let Some(r) = l.rows.iter().find(|r| holds(&r.row, head)) else { return };
        let (x, view, edge) = (f32::from(r.x(head)), f32::from(l.bounds.right() - l.text_x) - scrollbar::BAR, 4. * f32::from(l.char_w));
        if x < self.scroll_x + edge {
            self.scroll_x = (x - edge).max(0.);
        } else if x > self.scroll_x + view - edge {
            self.scroll_x = x - view + edge;
        }
    }

    /// The place in the text under a point of the window; past the edges, the nearest one.
    pub(super) fn place_at(&self, p: Point<Pixels>) -> Option<usize> {
        let l = self.laid.as_ref()?;
        let i = ((f32::from(p.y - l.bounds.top()) + self.offset) / line_height()).floor().max(0.) as usize;
        let r = l.rows.get(i).or(l.rows.last())?;
        let shown = r.line.closest_index_for_x(p.x - l.text_x + px(self.scroll_x));
        Some(r.row.start + r.shown.source_at(shown))
    }

    fn end_key(&self, columns: usize, rows: usize) -> EndKey {
        let only = self.log.as_ref().filter(|_| self.mode == Mode::Log).and_then(|l| l.shown()).map(<[usize]>::len);
        EndKey { version: self.version(), columns, rows, wrap: self.wrap, only }
    }

    /// The scrollbar's position: the share of the text above the screen.
    fn metrics(&self) -> Option<Metrics> {
        let (source, last) = (self.source()?, self.laid.as_ref()?.end.1);
        let start = source.start();
        // Shown lines of a filter are far apart: count them instead.
        let place = |pos: usize| match self.log.as_ref().filter(|_| self.mode == Mode::Log).and_then(|l| l.shown()) {
            Some(only) => only.partition_point(|l| *l < pos) as f64,
            None => (pos - start.min(pos)) as f64,
        };
        let (all, max) = (place(source.len()), place(last));
        if max <= 0. {
            return None;
        }
        let view = ((all - max) / max) as f32;
        Some(Metrics { top: (place(self.top) / max).min(1.) as f32, max: 1., view, page: view })
    }

    fn scroll_to_share(&mut self, share: f32) {
        let (Some(source), Some(last)) = (self.source(), self.laid.as_ref().map(|l| l.end.1)) else { return };
        let only = self.log.as_ref().filter(|_| self.mode == Mode::Log).and_then(|l| l.shown());
        self.top = match only {
            Some(only) => only.get((share as f64 * only.partition_point(|l| *l < last) as f64) as usize).copied().unwrap_or(last),
            None => source.start() + (share as f64 * (last - source.start().min(last)) as f64) as usize,
        };
        self.offset = 0.;
        self.snap_top();
        self.log_scrolled();
    }

    pub(super) fn render_text(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let (read, write) = (cx.entity(), cx.entity());
        div()
            .id("big-text")
            .flex_1()
            .min_h_0()
            .relative()
            .cursor_text()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_click))
            .on_scroll_wheel(cx.listener(|v, e: &ScrollWheelEvent, window, cx| {
                let d = e.delta.pixel_delta(px(line_height()));
                if e.modifiers.control {
                    settings::zoom(Some(if d.y > px(0.) { 1. } else { -1. }));
                    return window.refresh();
                }
                let (dx, dy) = if e.modifiers.shift && d.x == px(0.) { (d.y, px(0.)) } else { (d.x, d.y) };
                v.scroll_by(-f32::from(dx), -f32::from(dy));
                v.log_scrolled();
                cx.stop_propagation();
                cx.notify();
            }))
            .child(BigElement(cx.entity()))
            .child(scrollbar::scrollbar(
                scrollbar::Source::Custom {
                    metrics: Rc::new(move |cx| read.read(cx).metrics()),
                    set: Rc::new(move |share, _, cx| {
                        write.update(cx, |v, cx| {
                            v.scroll_to_share(share);
                            cx.notify();
                        })
                    }),
                },
                self.bar.clone(),
            ))
    }
}

/// Whether the caret at `pos` is drawn on this row.
fn holds(r: &Row, pos: usize) -> bool {
    r.start <= pos && (pos < r.end || (pos == r.end && r.last()))
}

struct BigElement(Entity<BigView>);

pub(super) struct Drawn {
    numbers: Vec<ShapedLine>,
    gutter: Pixels,
}

impl IntoElement for BigElement {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

/// Colors of a part of a row, over what was there.
fn paint_over(colors: &mut Vec<(Range<usize>, Hsla, bool)>, r: Range<usize>, color: Hsla, bold: bool) {
    if !r.is_empty() {
        colors.push((r, color, bold));
    }
}

/// The level of the record that the line at `line` belongs to.
fn record_level(source: &Source, line: usize) -> Option<log::Level> {
    let mut at = line;
    for _ in 0..RECORD {
        let end = source.line_end(at);
        let text = source.text(at..source.floor(end.min(at + log::HEAD)));
        if let Some(l) = log::level(&text) {
            return Some(l);
        }
        if !log::continues(&text) || at <= source.start() {
            return None;
        }
        at = source.line_start(at - source.unit());
    }
    None
}

pub(super) fn level_color(l: log::Level) -> Hsla {
    match l {
        log::Level::Fatal | log::Level::Error => Theme::error(),
        log::Level::Warn => Theme::warning(),
        log::Level::Info => Theme::text(),
        log::Level::Debug | log::Level::Trace => Theme::text_muted(),
    }
}

fn token_color(t: lex::Token) -> Hsla {
    Theme::syntax(match t {
        lex::Token::Key => Highlight::Property,
        lex::Token::Str => Highlight::String,
        lex::Token::Number => Highlight::Number,
        lex::Token::Word => Highlight::Keyword,
        lex::Token::Comment => Highlight::Comment,
    })
}

fn ansi_color(c: u8) -> Hsla {
    let h = Theme::hues();
    match c % 8 {
        0 | 7 => Theme::text_muted(),
        1 => h.red,
        2 => h.green,
        3 => h.yellow,
        4 => h.blue,
        5 => h.purple,
        _ => h.teal,
    }
}

impl BigView {
    /// The parts of a row in colors of their own, in order; the base color of the rest.
    fn colors(&self, source: &Source, row: &Row, shown: &Shown, level: Option<log::Level>) -> (Hsla, Vec<(Range<usize>, Hsla, bool)>) {
        let mut out = Vec::new();
        if self.mode == Mode::Log {
            let base = level.map_or(Theme::text(), level_color);
            for (i, (at, a)) in shown.ansi.iter().enumerate() {
                let end = shown.ansi.get(i + 1).map_or(shown.text.len(), |n| n.0);
                if a.color.is_some() || a.bold {
                    paint_over(&mut out, *at..end, a.color.map_or(base, ansi_color), a.bold);
                }
            }
            return (base, out);
        }
        if let Some(lang) = lex::Lang::of(&self.path) {
            let inside = lang == lex::Lang::Json && !row.first() && {
                let from = source.floor(row.start.saturating_sub(BEFORE).max(row.line));
                lex::in_string(&source.text(from..row.start))
            };
            for (r, t) in lex::tokens(lang, &shown.text, inside) {
                paint_over(&mut out, r, token_color(t), false);
            }
        }
        (Theme::text(), out)
    }

    fn lay_out(&mut self, bounds: Bounds<Pixels>, window: &mut Window) -> Option<Drawn> {
        let font_size = px(settings::font_size());
        let mono = font(settings::editor_font());
        let run = |len: usize, color: Hsla| TextRun { len, font: mono.clone(), color, background_color: None, underline: None, strikethrough: None };
        let shape = |t: String, color: Hsla| {
            let r = run(t.len(), color);
            window.text_system().shape_line(SharedString::from(t), font_size, &[r], None)
        };
        let char_w = shape("0".into(), Theme::text()).width;
        let source = self.source()?;
        let digits = source.lines().0.to_string().len().max(4);
        let gutter = px(f32::from(char_w) * digits as f32 + 20.);
        let text_x = bounds.left() + gutter + px(8.);
        let columns = ((f32::from(bounds.right() - text_x) - scrollbar::BAR) / f32::from(char_w)).floor().max(20.) as usize;
        let lh = line_height();
        let page = (f32::from(bounds.size.height) / lh).floor().max(1.) as usize;
        let ansi = self.mode == Mode::Log;

        let old = self.laid.take();
        let resized = old.as_ref().is_none_or(|l| l.columns != columns || l.bounds.size.height != bounds.size.height);
        let key = self.end_key(columns, page);
        self.laid = Some(Laid { bounds, text_x, char_w, columns, rows: Vec::new(), hidden: Vec::new(), end: (key, 0) });
        let end = match old.as_ref().map(|l| l.end).filter(|e| e.0 == key) {
            Some(e) => e.1,
            None => self.with_rows(|rows| rows.moved(usize::MAX, 1 - page as isize)).map_or(source.start(), |r| r.start),
        };
        if let Some(l) = &mut self.laid {
            l.end.1 = end;
        }
        if resized || self.top > end {
            self.snap_top();
        }
        let top = self.top;
        let rows: Vec<Row> = self.with_rows(|rows: Rows| Some(rows.from(top, page + 2))).unwrap_or_default();
        let mut level = rows.first().filter(|_| ansi).and_then(|r| record_level(&source, r.line));
        let mut laid = Vec::with_capacity(rows.len());
        let mut numbers = Vec::with_capacity(rows.len());
        let head = self.selection().head;
        let caret = self.selection().is_empty().then_some(head);
        let hidden = secrets::hidden(&source, &rows, &self.path, ansi, caret);
        for row in rows {
            let shown = source.show(row.start..row.end, ansi);
            if ansi && row.first() {
                let own = log::level(&shown.text);
                if own.is_some() || !log::continues(&shown.text) {
                    level = own;
                }
            }
            let (base, colors) = self.colors(&source, &row, &shown, level);
            let mut runs = Vec::with_capacity(colors.len() * 2 + 1);
            let mut at = 0;
            for (r, color, bold) in colors {
                if r.start < at || r.end > shown.text.len() {
                    continue;
                }
                if r.start > at {
                    runs.push(run(r.start - at, base));
                }
                let mut part = run(r.len(), color);
                if bold {
                    part.font.weight = gpui::FontWeight::BOLD;
                }
                at = r.end;
                runs.push(part);
            }
            if at < shown.text.len() {
                runs.push(run(shown.text.len() - at, base));
            }
            let number = if row.first() { source.line_number(row.line).map(|n| (n + 1).to_string()).unwrap_or_default() } else { String::new() };
            numbers.push(shape(number, if holds(&row, head) { Theme::gutter_fg_active() } else { Theme::gutter_fg() }));
            let line = window.text_system().shape_line(SharedString::from(shown.text.clone()), font_size, &runs, None);
            laid.push(LaidRow { row, shown, line });
        }
        if let Some(l) = &mut self.laid {
            (l.rows, l.hidden) = (laid, hidden);
        }
        self.reveal_caret_x();
        self.scroll_x = self.scroll_x.min(self.max_scroll_x());
        Some(Drawn { numbers, gutter })
    }
}

impl Element for BigElement {
    type RequestLayoutState = ();
    type PrepaintState = Option<Drawn>;

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = gpui::relative(1.).into();
        style.size.height = gpui::relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Drawn> {
        let _s = crate::stall::span("big.layout");
        self.0.update(cx, |v, _| {
            let version = v.version().1;
            let drawn = v.lay_out(bounds, window);
            crate::stall::editor_drawn(version);
            drawn
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        drawn: &mut Option<Drawn>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let _s = crate::stall::span("big.paint");
        let focus = self.0.read(cx).focus_handle(cx);
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.0.clone()), cx);
        let v = self.0.read(cx);
        let (Some(drawn), Some(l)) = (drawn, &v.laid) else { return };
        let lh = px(line_height());
        let y = |i: usize| bounds.top() + lh * i as f32 - px(v.offset);
        let x0 = l.text_x - px(v.scroll_x);
        let selection = v.selection();
        let focused = focus.is_focused(window);
        let mut under = Vec::new();
        for (i, r) in l.rows.iter().enumerate() {
            if selection.is_empty() && holds(&r.row, selection.head) {
                under.push(fill(Bounds::new(point(bounds.left(), y(i)), size(bounds.size.width, lh)), Theme::current_line()));
            }
            let part = |range: &Range<usize>, color: Hsla| {
                let (a, b) = (range.start.max(r.row.start), range.end.min(r.row.end));
                // A selected line break shows as a little space after the text.
                let tail = if range.end > r.row.end && r.row.last() && range.start <= r.row.end { l.char_w * 0.5 } else { px(0.) };
                (a < b || tail > px(0.)).then(|| {
                    let (xa, xb) = (r.x(a), r.x(b.max(a)) + tail);
                    fill(Bounds::new(point(x0 + xa, y(i)), size(xb - xa, lh)), color)
                })
            };
            for m in v.matches_in(&r.row, &r.shown) {
                let current = m == selection.range();
                under.extend(part(&m, if current { Theme::search_current() } else { Theme::search_hit() }));
            }
            if !selection.is_empty() {
                under.extend(part(&selection.range(), Theme::selection()));
            }
        }
        let mut over = Vec::new();
        for h in &l.hidden {
            for (i, r) in l.rows.iter().enumerate() {
                let (a, b) = (h.start.max(r.row.start), h.end.min(r.row.end));
                if a < b {
                    over.extend(secrets::cover(Bounds::new(point(x0 + r.x(a), y(i)), size(r.x(b) - r.x(a), lh))));
                }
            }
        }
        let mask = Bounds::from_corners(point(bounds.left() + drawn.gutter, bounds.top()), bounds.bottom_right());
        let caret = focused
            .then(|| l.rows.iter().position(|r| holds(&r.row, selection.head)))
            .flatten()
            .map(|i| fill(Bounds::new(point(x0 + l.rows[i].x(selection.head), y(i)), size(px(2.), lh)), Theme::caret()));
        let texts: Vec<(ShapedLine, Point<Pixels>)> = l.rows.iter().enumerate().map(|(i, r)| (r.line.clone(), point(x0, y(i)))).collect();
        let numbers: Vec<(ShapedLine, Point<Pixels>)> =
            drawn.numbers.drain(..).enumerate().map(|(i, n)| (n.clone(), point(bounds.left() + drawn.gutter - px(8.) - n.width, y(i)))).collect();
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for (n, at) in &numbers {
                // Errors here mean a glyph could not be drawn: the rest of the row is.
                let _ = n.paint(*at, lh, window, cx);
            }
            window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
                under.into_iter().for_each(|q| window.paint_quad(q));
                for (t, at) in &texts {
                    let _ = t.paint(*at, lh, window, cx);
                }
                over.into_iter().for_each(|q| window.paint_quad(q));
                caret.into_iter().for_each(|q| window.paint_quad(q));
            });
        });
        if self.0.read(cx).dragging {
            // Dragging goes on outside the text, and scrolls it.
            let view = self.0.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble {
                    view.update(cx, |v, cx| v.drag_to(e, cx));
                }
            });
            let view = self.0.clone();
            window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                    view.update(cx, |v, _| v.dragging = false);
                }
            });
        }
    }
}

impl BigView {
    fn drag_to(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !e.dragging() {
            self.dragging = false;
            return;
        }
        let Some(b) = self.laid.as_ref().map(|l| l.bounds) else { return };
        if e.position.y < b.top() {
            self.scroll_by(0., -line_height());
        } else if e.position.y > b.bottom() {
            self.scroll_by(0., line_height());
        }
        if let Some(at) = self.place_at(e.position) {
            self.select(Selection { anchor: self.selection().anchor, head: at });
            cx.notify();
        }
    }
}
