//! A file that is not text, as bytes: addresses, 16 bytes a row and their characters. Only
//! the rows on screen are read. Bytes are selected with the mouse or the arrows and copied as
//! hex; the field at the top finds bytes or text, or goes to an address.

use crate::big_view::secrets::cover;
use crate::editor::{hidden_secrets, line_height, Editor};
use crate::scrollbar::{self, BarState, Metrics};
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use bigfile::hex::{self, ROW};
use bigfile::load::Stamp;
use bigfile::{Job, Paged, Source};
use gpui::prelude::*;
use gpui::{
    canvas, div, fill, font, point, px, size, App, Bounds, ClipboardItem, Context, Entity, FocusHandle, Focusable, Keystroke, MouseButton, MouseDownEvent,
    MouseMoveEvent, PaintQuad, Pixels, Point, ScrollWheelEvent, SharedString, TextRun, Window,
};
use i18n::{tr, trf};
use keymap::Action;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use text::encoding::TextEncoding;

const COPY_LIMIT: usize = 1 << 20;

pub struct HexView {
    pub path: PathBuf,
    pub title: String,
    focus: FocusHandle,
    file: Result<Source, String>,
    stamp: Stamp,
    /// The first row on screen.
    top: usize,
    anchor: usize,
    head: usize,
    field: Entity<Editor>,
    search: Option<Job>,
    /// "Not found", or what cannot be done.
    note: Option<String>,
    bounds: Option<(Bounds<Pixels>, Pixels)>,
    bar: BarState,
}

impl Focusable for HexView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn open(path: &std::path::Path) -> Result<Source, String> {
    Paged::open(path, TextEncoding::default()).map(|f| Source::File(Arc::new(f))).map_err(|e| e.to_string())
}

impl HexView {
    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let title = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let field = cx.new(|cx| {
            let mut e = Editor::scratch("", cx);
            e.buffer.auto_pairs = false;
            e.is_field = true;
            e
        });
        cx.observe(&field, |v: &mut Self, _, cx| {
            if v.note.take().is_some() {
                cx.notify();
            }
        })
        .detach();
        let (file, stamp) = (open(&path), bigfile::load::stamp(&path).unwrap_or_default());
        HexView {
            path,
            title,
            focus: cx.focus_handle(),
            file,
            stamp,
            top: 0,
            anchor: 0,
            head: 0,
            field,
            search: None,
            note: None,
            bounds: None,
            bar: Default::default(),
        }
    }

    /// The file has another name now.
    pub fn set_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.title = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        self.path = path;
        cx.notify();
    }

    fn len(&self) -> usize {
        self.file.as_ref().map_or(0, Source::len)
    }

    /// Reads the file again when another program changed it.
    pub fn check_disk(&mut self, cx: &mut Context<Self>) {
        let (path, known) = (self.path.clone(), self.stamp);
        let task = cx.background_executor().spawn(async move {
            let now = bigfile::load::stamp(&path).filter(|now| *now != known)?;
            Some((now, open(&path)))
        });
        cx.spawn(async move |this, cx| {
            let Some((now, file)) = task.await else { return };
            let _ = this.update(cx, |v, cx| {
                (v.stamp, v.file) = (now, file);
                let last = v.len().saturating_sub(1);
                (v.anchor, v.head) = (v.anchor.min(last), v.head.min(last));
                v.scroll_to(v.top);
                cx.notify();
            });
        })
        .detach();
    }

    fn page(&self) -> usize {
        self.bounds.map_or(20, |b| (f32::from(b.0.size.height) / line_height()) as usize).max(1)
    }
    fn last_top(&self) -> usize {
        self.len().div_ceil(ROW).saturating_sub(self.page())
    }
    fn scroll_to(&mut self, row: usize) {
        self.top = row.min(self.last_top());
    }

    /// The selected bytes; the caret's one always is.
    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.head)..(self.anchor.max(self.head) + 1).min(self.len())
    }

    pub fn go_to(&mut self, at: usize, extend: bool, cx: &mut Context<Self>) {
        self.head = at.min(self.len().saturating_sub(1));
        if !extend {
            self.anchor = self.head;
        }
        let (row, page) = (self.head / ROW, self.page());
        if row + 1 == self.top || row == self.top + page {
            self.scroll_to(if row < self.top { row } else { self.top + 1 });
        } else if row < self.top || row > self.top + page {
            self.scroll_to(row.saturating_sub(page / 2));
        }
        cx.notify();
    }

    /// Runs an action here. False: it is not for this view.
    pub fn perform(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use Action as A;
        let (at, last, page) = (self.head, self.len().saturating_sub(1), self.page() * ROW);
        let extend = matches!(
            action,
            A::SelectLeft | A::SelectRight | A::SelectUp | A::SelectDown | A::SelectLineStart | A::SelectLineEnd | A::SelectDocStart | A::SelectDocEnd
        );
        let to = match action {
            A::MoveLeft | A::SelectLeft => at.saturating_sub(1),
            A::MoveRight | A::SelectRight => at + 1,
            A::MoveUp | A::SelectUp => at.checked_sub(ROW).unwrap_or(at),
            A::MoveDown | A::SelectDown => Some(at + ROW).filter(|to| *to <= last).unwrap_or(at),
            A::MoveLineStart | A::SelectLineStart => at / ROW * ROW,
            A::MoveLineEnd | A::SelectLineEnd => at / ROW * ROW + ROW - 1,
            A::PageUp => at.saturating_sub(page),
            A::PageDown => at + page,
            A::MoveDocStart | A::SelectDocStart => 0,
            A::MoveDocEnd | A::SelectDocEnd => last,
            A::SelectAll => {
                (self.anchor, self.head) = (0, last);
                cx.notify();
                return true;
            }
            A::Copy => {
                self.copy(cx);
                return true;
            }
            A::Find | A::GotoLine => {
                self.field.update(cx, |e, _| e.buffer.select_all());
                window.focus(&self.field.focus_handle(cx));
                cx.notify();
                return true;
            }
            A::FindNext | A::FindPrevious => {
                self.find(action == A::FindNext, cx);
                return true;
            }
            _ => return false,
        };
        self.go_to(to, extend, cx);
        true
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let (Ok(s), r) = (&self.file, self.selection()) else { return };
        if r.len() > COPY_LIMIT {
            let limit = crate::file_open::size_label(COPY_LIMIT as u64);
            self.note = Some(trf("Not copied: up to {limit} can be copied", &[("limit", &limit)]));
            return cx.notify();
        }
        let hex: Vec<String> = s.bytes(r).iter().map(|b| format!("{b:02x}")).collect();
        cx.write_to_clipboard(ClipboardItem::new_string(hex.join(" ")));
    }

    /// The search field when it has the keyboard.
    pub fn focused_field(&self, window: &Window, cx: &App) -> Option<Entity<Editor>> {
        self.field.focus_handle(cx).is_focused(window).then(|| self.field.clone())
    }

    /// Keys of the field. False: it edits as usual.
    pub fn field_key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.field.focus_handle(cx).is_focused(window) || k.modifiers.control || k.modifiers.alt {
            return false;
        }
        match k.key.as_str() {
            "enter" | "f3" => self.find(!k.modifiers.shift, cx),
            "escape" | "tab" | "down" => window.focus(&self.focus),
            _ => return false,
        }
        cx.notify();
        true
    }

    /// Goes to the address in the field (`@1f0`), or to the next bytes like the ones in it.
    fn find(&mut self, forward: bool, cx: &mut Context<Self>) {
        let q = self.field.read(cx).buffer.text();
        let Ok(s) = self.file.clone() else { return };
        self.note = None;
        if let Some(address) = q.trim().strip_prefix('@') {
            match hex::offset(address).filter(|a| *a < s.len()) {
                Some(at) => self.go_to(at, false, cx),
                None => self.note = Some(tr("No such address").into()),
            }
            return cx.notify();
        }
        let needle = hex::needle(&q);
        if needle.is_empty() {
            return;
        }
        if let Some(j) = self.search.take() {
            j.cancel();
        }
        let job = Job::default();
        self.search = Some(job.clone());
        let r = self.selection();
        let at = if forward { r.start + 1 } else { r.start };
        let j = job.clone();
        let task = cx.background_executor().spawn(async move { hex::find(&s, &needle, at, forward, &j) });
        cx.spawn(async move |this, cx| {
            let hit = task.await;
            let _ = this.update(cx, |v, cx| {
                if job.cancelled() {
                    return;
                }
                v.search = None;
                match hit {
                    Some(r) => {
                        v.go_to(r.start, false, cx);
                        (v.anchor, v.head) = (r.end - 1, r.start);
                    }
                    None => v.note = Some(tr("Not found").into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    #[cfg(feature = "smoke")]
    pub fn smoke_find(&mut self, q: &str, cx: &mut Context<Self>) {
        self.field.update(cx, |e, _| e.buffer.set_text(q));
        self.find(true, cx);
    }

    /// Digits of an address.
    fn address_width(&self) -> usize {
        format!("{:x}", self.len()).len().max(8)
    }

    /// The byte under a point: in the hex columns or in the text.
    fn byte_at(&self, p: Point<Pixels>) -> Option<usize> {
        let (b, w) = self.bounds?;
        let row = self.top + (f32::from(p.y - b.top()) / line_height()).max(0.) as usize;
        let column = (f32::from(p.x - b.left()) / f32::from(w)) as usize;
        let (hex, text) = self.columns();
        let i = if column >= text { (column - text).min(ROW - 1) } else { (0..ROW).rev().find(|&i| hex + hex::hex_column(i) <= column).unwrap_or(0) };
        Some((row * ROW + i).min(self.len().saturating_sub(1)))
    }

    /// Where the bytes and the text start, in characters.
    fn columns(&self) -> (usize, usize) {
        let hex = 1 + self.address_width() + 2;
        (hex, hex + hex::hex_column(ROW) + 2)
    }

    /// The bytes on screen that Hide Secrets hides.
    fn hidden(&self, shown: Range<usize>) -> Vec<Range<usize>> {
        const AROUND: usize = 1024;
        let Ok(s) = &self.file else { return Vec::new() };
        let from = shown.start.saturating_sub(AROUND);
        // One character for each byte, so that places are the same.
        let text: String = s.bytes(from..shown.end + AROUND).iter().map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { ' ' }).collect();
        let caret = (self.anchor == self.head && self.head >= from).then(|| self.head - from);
        hidden_secrets(&text, None, false, caret).into_iter().map(|r| r.start + from..r.end + from).collect()
    }

    /// Paints what is under the text; returns the text, and what goes over it.
    fn paint(&mut self, bounds: Bounds<Pixels>, focused: bool, window: &mut Window) -> (Vec<(gpui::ShapedLine, Point<Pixels>)>, Vec<PaintQuad>) {
        let (font_size, mono) = (px(settings::font_size()), font(settings::editor_font()));
        let shape = |t: String, color| {
            let run = TextRun { len: t.len(), font: mono.clone(), color, background_color: None, underline: None, strikethrough: None };
            window.text_system().shape_line(SharedString::from(t), font_size, &[run], None)
        };
        let w = shape("0".into(), Theme::text()).width;
        self.bounds = Some((bounds, w));
        self.scroll_to(self.top);
        let Ok(s) = &self.file else { return (Vec::new(), Vec::new()) };
        let lh = line_height();
        let rows = (f32::from(bounds.size.height) / lh).ceil() as usize;
        let bytes = s.bytes(self.top * ROW..(self.top + rows) * ROW);
        let ((hex_x, text_x), digits, selected) = (self.columns(), self.address_width(), self.selection());
        let mut lines = Vec::with_capacity(rows * 3);
        let (mut marks, mut over) = (Vec::new(), Vec::new());
        let hidden = self.hidden(self.top * ROW..self.top * ROW + bytes.len());
        for (i, chunk) in bytes.chunks(ROW).enumerate() {
            let at = (self.top + i) * ROW;
            let y = bounds.top() + px(i as f32 * lh);
            let x = |column: usize| bounds.left() + w * column as f32;
            // Where bytes of this row are in both columns.
            let places = |r: &Range<usize>| {
                let (a, b) = (r.start.max(at), r.end.min(at + chunk.len()));
                (a < b).then(|| {
                    let (a, b) = (a - at, b - at);
                    let hex = Bounds::from_corners(point(x(hex_x + hex::hex_column(a)), y), point(x(hex_x + hex::hex_column(b - 1) + 2), y + px(lh)));
                    [hex, Bounds::new(point(x(text_x + a), y), size(w * (b - a) as f32, px(lh)))]
                })
            };
            let color = if focused { Theme::selection() } else { Theme::occurrence() };
            marks.extend(places(&selected).into_iter().flatten().map(|b| fill(b, color)));
            over.extend(hidden.iter().filter_map(places).flatten().flat_map(cover));
            let (hex, text) = hex::row(chunk);
            lines.push((shape(format!("{at:0digits$x}"), Theme::gutter_fg()), point(x(1), y)));
            lines.push((shape(hex, Theme::text()), point(x(hex_x), y)));
            lines.push((shape(text, Theme::text_muted()), point(x(text_x), y)));
        }
        marks.into_iter().for_each(|m| window.paint_quad(m));
        (lines, over)
    }

    fn metrics(&self) -> Option<Metrics> {
        let (max, view) = (self.last_top() as f32, self.page() as f32);
        (max > 0.).then_some(Metrics { top: self.top as f32, max, view, page: view })
    }
}

impl Render for HexView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.field.focus_handle(cx).is_focused(window);
        let r = self.selection();
        let place = match r.len() {
            0 | 1 => format!("{:#x} ({})", r.start, r.start),
            n => trf("{from}–{to}, {n} bytes", &[("from", &format!("{:#x}", r.start)), ("to", &format!("{:#x}", r.end - 1)), ("n", &n.to_string())]),
        };
        let note = match (&self.file, &self.note, &self.search) {
            (Err(e), ..) => trf("Cannot read the file: {error}", &[("error", e)]),
            (_, Some(n), _) => n.clone(),
            (_, _, Some(_)) => tr("Searching…").into(),
            _ => trf("Binary file, {size}, read-only", &[("size", &crate::file_open::size_label(self.len() as u64))]),
        };
        let bar = div()
            .flex_none()
            .h(ui_px(30.))
            .flex()
            .items_center()
            .gap(px(10.))
            .pl(px(8.))
            .pr(px(18.))
            .border_b_1()
            .border_color(Theme::divider())
            .font_family(crate::theme::ui_font())
            .text_size(ui_px(12.))
            .text_color(Theme::text_muted())
            .child(
                ui_kit::editor_field(&self.field, tr("Find: 50 4b, text, or @address"), focused, false, ui_kit::COMPACT_H, cx)
                    .w(px(260.))
                    .min_w(px(120.))
                    .flex_shrink(),
            )
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(note))
            .child(div().flex_none().child(place));
        let (me, read, write) = (cx.entity(), cx.entity(), cx.entity());
        let rows = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let (lines, over) = me.update(cx, |v, _| {
                    let focused = v.focus.is_focused(window);
                    v.paint(bounds, focused, window)
                });
                for (l, at) in lines {
                    // An error here is a glyph that cannot be drawn.
                    let _ = l.paint(at, px(line_height()), window, cx);
                }
                over.into_iter().for_each(|q| window.paint_quad(q));
            },
        );
        div().id("hex-view").key_context("Editor").track_focus(&self.focus).size_full().flex().flex_col().bg(Theme::editor_bg()).child(bar).child(
            div()
                .id("hex-rows")
                .flex_1()
                .min_h_0()
                .relative()
                .overflow_hidden()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|v, e: &MouseDownEvent, window, cx| {
                        window.focus(&v.focus);
                        if let Some(at) = v.byte_at(e.position) {
                            v.go_to(at, e.modifiers.shift, cx);
                        }
                    }),
                )
                .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, _, cx| {
                    if e.dragging() && v.bar.borrow().drag.is_none() {
                        if let Some(at) = v.byte_at(e.position) {
                            v.go_to(at, true, cx);
                        }
                    }
                }))
                .on_scroll_wheel(cx.listener(|v, e: &ScrollWheelEvent, _, cx| {
                    let rows = f32::from(e.delta.pixel_delta(px(line_height())).y) / line_height();
                    // Touchpads send parts of a row: at least one row in their direction.
                    let n = if rows == 0. { 0. } else { rows.signum() * rows.abs().ceil() };
                    v.scroll_to((v.top as f32 - n).max(0.) as usize);
                    cx.stop_propagation();
                    cx.notify();
                }))
                .child(rows.size_full())
                .child(scrollbar::scrollbar(
                    scrollbar::Source::Custom {
                        metrics: Rc::new(move |cx| read.read(cx).metrics()),
                        set: Rc::new(move |top, _, cx| {
                            write.update(cx, |v, cx| {
                                v.scroll_to(top as usize);
                                cx.notify();
                            })
                        }),
                    },
                    self.bar.clone(),
                )),
        )
    }
}
