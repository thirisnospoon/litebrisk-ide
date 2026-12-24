//! How the tree is drawn: the bar with the search, the path, the rows, the outline of the
//! document at the right edge and the list of differences.

use super::*;
use crate::csv_view::thousands;
use crate::scrollbar::{scrollbar, Metrics, Source as Bar, BAR};
use crate::theme::{ui_font, ui_px, ui_scale, Theme};
use crate::ui_kit::{self, OneLine as _};
use datatree::decode;
use datatree::rows::Place;
use gpui::{canvas, div, fill, point, px, size, AnyElement, FontWeight, HighlightStyle, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, ScrollWheelEvent, SharedString, StyledText};
use std::ops::Range;
use syntax::Highlight;

/// A value's beginning, as much as a row can show.
const VALUE: usize = 300;
/// Deeper levels are not set in further.
const INDENTS: usize = 24;
const INDENT: f32 = 16.;
/// The width of the outline.
const MAP: f32 = 44.;

pub(super) fn row_h() -> f32 {
    (24. * ui_scale()).round()
}

fn color_of(k: Kind) -> Hsla {
    match k {
        Kind::String | Kind::Attribute | Kind::Text | Kind::CData => Theme::syntax(Highlight::String),
        Kind::Number => Theme::syntax(Highlight::Number),
        Kind::Bool | Kind::Null => Theme::syntax(Highlight::ConstantBuiltin),
        Kind::Comment | Kind::Instruction => Theme::syntax(Highlight::Comment),
        Kind::Missing => Theme::error(),
        _ => Theme::text(),
    }
}

/// One line of a text: its breaks as signs.
fn on_one_line(s: &str) -> String {
    s.chars().filter(|c| *c != '\r').map(|c| if c == '\n' { '⏎' } else if c.is_control() { ' ' } else { c }).collect()
}

impl TreeView {
    fn marked(&self, text: String, on: bool) -> AnyElement {
        let ranges: Vec<Range<usize>> = match &self.found {
            Some(f) if on && self.lost.is_none() => f.matcher.ranges(&text),
            _ => Vec::new(),
        };
        if ranges.is_empty() {
            return SharedString::from(text).into_any_element();
        }
        let style = HighlightStyle { background_color: Some(Theme::search_hit()), ..Default::default() };
        StyledText::new(text).with_highlights(ranges.into_iter().map(|r| (r, style)).collect::<Vec<_>>()).into_any_element()
    }

    /// The value of a node on its row, and what stands dim beside it.
    fn render_value(&self, tree: &Tree, n: &Node, key: &str, open: bool) -> gpui::Div {
        let row = div().flex_1().min_w_0().flex().items_center().gap(px(8.)).overflow_hidden();
        let dim = |t: String| div().flex_shrink_0().text_color(Theme::text_dim()).child(t);
        let note = |t: String| div().flex_1().min_w_0().one_line().text_color(Theme::text_dim()).child(t);
        let hide = settings::hide_secrets();
        let masked = |t: String| if hide { crate::editor::masked_value(key, &t) } else { t };
        if n.kind.is_container() && n.text.is_none() {
            let count = thousands(n.count);
            let count = match n.kind {
                Kind::Array | Kind::Root => format!("[ {count} ]"),
                Kind::Object => format!("{{ {count} }}"),
                _ if n.count == 0 => return row.child(dim("< / >".into())),
                _ => format!("< {count} >"),
            };
            let inside = (!open).then(|| masked(table::preview(tree, n, 160))).filter(|p| !p.is_empty());
            return row.child(dim(count)).children(inside.map(note));
        }
        let (value, cut) = tree.value(n, VALUE);
        let shown = match n.kind {
            Kind::String if tree.format != Format::Xml => format!("\"{}\"", on_one_line(&masked(value.clone()))),
            Kind::Missing => tr("no value").to_string(),
            Kind::Instruction => on_one_line(&value),
            Kind::Comment => format!("<!-- {} -->", on_one_line(&value)),
            _ => on_one_line(&masked(value.clone())),
        };
        let shown = if cut { format!("{}…", shown.trim_end_matches('"')) } else { shown };
        let text = value.trim();
        let is_text = matches!(n.kind, Kind::String | Kind::Attribute | Kind::Text | Kind::CData | Kind::Element);
        let color = if n.kind == Kind::Element { Theme::syntax(Highlight::String) } else { color_of(n.kind) };
        if is_text {
            if let Some(p) = decode::is_picture(&text[..text.floor_char_boundary(128)]) {
                let before = text.find(',').map_or(0, |i| i + 1);
                let bytes = n.text.clone().unwrap_or(n.start..n.end).len().saturating_sub(before + 2) * 3 / 4;
                let label = trf("{kind} picture, {size}", &[("kind", &format!("{p:?}").to_uppercase()), ("size", &crate::file_open::size_label(bytes as u64))]);
                return row.child(crate::icons::ui_icon("ft-image", 14., Theme::text_muted())).child(dim(label)).child(note(shown));
            }
        }
        let swatch = decode::color(text).filter(|_| is_text).map(|c| div().flex_shrink_0().size(ui_px(12.)).rounded(px(3.)).border_1().border_color(Theme::divider()).bg(gpui::rgba(c)));
        let link = is_text && !cut && decode::is_link(text);
        let attributes = (n.kind == Kind::Element && n.count > 1 && !open).then(|| masked(attributes(tree, n)));
        let aside = match n.kind {
            _ if cut => Some(crate::file_open::size_label(n.text.clone().unwrap_or(n.start..n.end).len() as u64)),
            Kind::Number | Kind::Element | Kind::Attribute => decode::looks_like_time(key, text),
            _ => None,
        };
        row.children(swatch)
            .child(ui_kit::as_wide_as(&shown).text_color(color).when(link, |d| d.underline().text_decoration_color(Theme::text_dim())).child(self.marked(shown, self.values)))
            .children(attributes.map(note))
            .children(aside.map(dim))
    }

    fn render_row(&self, tree: &Arc<Tree>, i: usize, p: Place, focused: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (n, open) = {
            let mut rows = self.rows.borrow_mut();
            (rows.node(tree, p)?, rows.is_open(p))
        };
        let on = i == self.selected;
        let key = tree.key(&n);
        let (name, name_color) = match (n.kind, &key) {
            (Kind::Attribute, Some(k)) => (format!("@{k}"), Theme::text_muted()),
            (Kind::Element, Some(k)) => (k.clone(), Theme::text()),
            (_, Some(k)) if k.is_empty() => ("\"\"".into(), Theme::text_dim()),
            (_, Some(k)) => (on_one_line(k), Theme::text()),
            (Kind::Text | Kind::CData, _) => (tr("text").into(), Theme::text_dim()),
            (Kind::Comment, _) => (tr("comment").into(), Theme::text_dim()),
            (Kind::Instruction, _) => (String::new(), Theme::text_dim()),
            _ => (n.index.to_string(), Theme::text_dim()),
        };
        let editing = self.editing.as_ref().filter(|e| on && e.what != Typing::Panel).map(|e| e.what);
        let field = |cx: &mut Context<Self>| {
            div().flex_1().min_w_0().h_full().py(px(1.)).child(
                ui_kit::editor_field(&self.field, "", true, self.refused.is_some(), row_h() - 2., cx).w_full(),
            )
        };
        let depth = p.depth.min(INDENTS);
        let guides = (0..depth).map(|d| div().absolute().top_0().bottom_0().left(px(14. + d as f32 * INDENT)).w(px(1.)).bg(Theme::indent_guide()));
        let chevron = div()
            .id(("open", i))
            .size(px(16.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .when(n.opens(), |d| {
                d.cursor_pointer().child(crate::icons::ui_icon(if open { "chevron-down" } else { "chevron-right" }, 12., Theme::text_muted())).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus);
                        this.set_open(i, !open, cx);
                        cx.stop_propagation();
                    }),
                )
            });
        let columns = self.key_width();
        let link = tree.value(&n, 2048).0;
        let link = (on && matches!(n.kind, Kind::String | Kind::Attribute | Kind::Element) && !n.opens() && decode::is_link(link.trim())).then(|| link.trim().to_string());
        Some(
            div()
                .id(("row", i))
                .relative()
                .h(px(row_h()))
                .w_full()
                .flex()
                .items_center()
                .pr(px(8.))
                .when(on, |d| d.bg(if focused { Theme::selection_row() } else { Theme::current_line() }))
                .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
                .children(guides)
                .child(
                    div()
                        .w(px(columns))
                        .flex_shrink_0()
                        .h_full()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .pl(px(6. + depth as f32 * INDENT))
                        .pr(px(10.))
                        .child(chevron)
                        .map(|d| match editing {
                            Some(Typing::Key) => d.child(field(cx)),
                            _ => d.child(div().flex_1().min_w_0().one_line().text_color(name_color).child(self.marked(name, self.keys && key.is_some()))),
                        }),
                )
                .map(|d| match editing {
                    Some(Typing::Value) => d.child(field(cx)),
                    _ => d.child(self.render_value(tree, &n, key.as_deref().unwrap_or_default(), open)),
                })
                .children(self.refused.clone().filter(|_| editing.is_some()).map(|r| div().flex_shrink_0().max_w(ui_px(320.)).pl(px(8.)).one_line().text_color(Theme::error()).child(r)))
                .children(link.filter(|_| editing.is_none()).map(|url| {
                    div()
                        .id("open-link")
                        .flex_shrink_0()
                        .p(px(3.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|s| s.bg(Theme::press()))
                        .child(crate::icons::ui_icon("external-link", 12., Theme::text_muted()))
                        .tooltip(|_, cx| cx.new(|_| crate::workspace::Tip(tr("Open in the Browser").into())).into())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, _, cx| {
                            let _ = crate::links::open_url(cx, &url);
                        })
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                        if editing.is_some() {
                            return;
                        }
                        // What was typed in another row is kept.
                        if !this.commit(cx) {
                            return;
                        }
                        window.focus(&this.focus);
                        this.select(i, cx);
                        this.text_follows(cx);
                        if e.click_count == 2 {
                            window.focus(&this.focus);
                            this.edit_value(window, cx);
                        }
                        cx.stop_propagation();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                        window.focus(&this.focus);
                        this.select(i, cx);
                        cx.emit(TreeEvent::Menu(e.position));
                        cx.stop_propagation();
                    }),
                )
                .into_any_element(),
        )
    }

    /// Values stand under each other, whatever the depth of their keys.
    fn key_width(&self) -> f32 {
        let w = f32::from(self.area.get().size.width);
        (w * 0.38).clamp(150., 380.)
    }

    fn render_rows(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(tree) = self.tree().cloned() else { return div().into_any_element() };
        self.scroll_to(self.top);
        let (h, first) = (row_h(), self.top.floor());
        let count = self.shown_rows().ceil() as usize + 1;
        let len = self.rows.get_mut().len();
        let from = first as usize;
        let places = self.rows.get_mut().places(from..(from + count).min(len));
        let focused = self.focus.is_focused(window);
        let rows: Vec<AnyElement> = places.into_iter().enumerate().filter_map(|(k, p)| self.render_row(&tree, from + k, p, focused, cx)).collect();
        let area = self.area.clone();
        let view = cx.entity().downgrade();
        let measure = canvas(
            move |b, _, cx| {
                if area.replace(b).size != b.size {
                    // The first frame did not know how many rows fit.
                    cx.defer(move |cx| {
                        let _ = view.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        );
        let (get, set) = (cx.entity().downgrade(), cx.entity().downgrade());
        let bar = Bar::Custom {
            metrics: Rc::new(move |cx| {
                let v = get.upgrade()?;
                let v = v.read(cx);
                let (len, view) = (v.rows.borrow().len() as f64, v.shown_rows());
                (len > view).then(|| Metrics { top: v.top as f32, max: (len - view) as f32, view: view as f32, page: (view - 1.).max(1.) as f32 })
            }),
            set: Rc::new(move |top, _, cx| {
                let _ = set.update(cx, |v, cx| {
                    v.scroll_to(top as f64);
                    cx.notify();
                });
            }),
        };
        let empty = (len == 0 && self.work.is_none()).then(|| ui_kit::empty_state("data-tree", tr("There is no value in this text")));
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .child(measure.absolute().top_0().left_0().size_full())
            .child(div().absolute().left_0().right(px(BAR)).top(px(-((self.top - first) as f32) * h)).children(rows))
            .children(empty)
            .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, _, cx| {
                let d = f32::from(e.delta.pixel_delta(px(row_h())).y);
                this.scroll_to(this.top - (d * 3. / row_h()) as f64);
                cx.notify();
            }))
            .child(scrollbar(bar, self.bar.clone()))
            .into_any_element()
    }

    // --- The outline --------------------------------------------------------------------------

    /// The document from top to bottom: how deep it is nested, where the matches and the
    /// differences are, which part is on screen.
    fn render_map(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tree = self.tree()?.clone();
        let len = tree.source().len().max(1);
        if tree.stats.values < 30 || f32::from(self.area.get().size.width) < 420. {
            return None;
        }
        let (top, shown) = (self.top, self.shown_rows());
        let rows = self.rows.get_mut();
        let places = rows.places(top as usize..((top + shown).ceil() as usize).min(rows.len()));
        let mut place = |p: Option<&Place>| p.and_then(|p| rows.node(&tree, *p)).map(|n| n.extent());
        let (a, b) = (place(places.first()), place(places.last()));
        let view = a.zip(b).map(|(a, b)| (a.start as f32 / len as f32, b.end.max(a.end) as f32 / len as f32));
        let hits: Vec<f32> = self.found.iter().filter_map(|f| f.hits.as_ref()).flat_map(|h| h.at.iter().step_by(h.at.len().div_ceil(2000).max(1))).map(|a| *a as f32 / len as f32).collect();
        let marks: Vec<(f32, Hsla)> = self
            .against
            .iter()
            .filter_map(|a| a.list.as_ref())
            .flat_map(|l| l.list.iter().take(2000))
            .filter_map(|d| Some((d.right.as_ref()?.start as f32 / len as f32, change_color(d.change))))
            .collect();
        let chosen = self.node().map(|n| n.start as f32 / len as f32);
        let area = self.map.clone();
        let paint = canvas(
            move |b, _, _| area.set(b),
            move |b, _, window, _| {
                let (h, w) = (f32::from(b.size.height), f32::from(b.size.width) - 8.);
                let at = |y: f32| b.origin.y + px(y * h);
                let line = |y: f32, x: f32, w: f32, t: f32, c: Hsla, window: &mut gpui::Window| {
                    window.paint_quad(fill(Bounds::new(point(b.origin.x + px(x), at(y) - px(t / 2.)), size(px(w), px(t))), c));
                };
                let outline = &tree.stats.outline;
                let deepest = outline.iter().copied().max().unwrap_or(1).max(1) as f32;
                let step = 1. / outline.len().max(1) as f32;
                for (i, d) in outline.iter().enumerate() {
                    if *d > 0 {
                        // The square root: a level more or less is seen in shallow parts too.
                        line((i as f32 + 0.5) * step, 4., (w * (*d as f32 / deepest).sqrt()).max(2.), (h * step - 1.).max(1.), Theme::text_dim().opacity(0.30), window);
                    }
                }
                if let Some((from, to)) = view {
                    let y = at(from);
                    let r = Bounds::new(point(b.origin.x + px(1.), y), size(b.size.width - px(2.), px(((to - from) * h).max(6.))));
                    window.paint_quad(fill(r, Theme::text_muted().opacity(0.16)).corner_radii(px(3.)));
                }
                for y in hits {
                    line(y, 4., w, 2., Theme::accent(), window);
                }
                for (y, c) in marks {
                    line(y, 1., 3., 3., c, window);
                }
                if let Some(y) = chosen {
                    line(y, 2., w + 4., 1.5, Theme::text_muted(), window);
                }
            },
        );
        Some(
            div()
                .id("data-map")
                .flex_shrink_0()
                .w(px(MAP))
                .h_full()
                .border_l_1()
                .border_color(Theme::divider())
                .cursor_pointer()
                .child(paint.size_full())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, e: &MouseDownEvent, window, cx| {
                        window.focus(&this.focus);
                        this.dragging = true;
                        this.go_to_height(e.position.y, cx);
                    }),
                )
                .into_any_element(),
        )
    }

    /// To the part of the text at a height of the outline, opening nothing.
    fn go_to_height(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let (b, Some(tree)) = (self.map.get(), self.tree().cloned()) else { return };
        let share = (f32::from(y - b.origin.y) / f32::from(b.size.height).max(1.)).clamp(0., 1.);
        let at = tree.source().floor((share as f64 * tree.source().len() as f64) as usize);
        let chain = tree.locate(at);
        if let Some(row) = self.rows.get_mut().nearest(&chain) {
            self.select(row, cx);
            self.scroll_to(row as f64 - self.shown_rows() / 2.);
        }
    }

    // --- The bar and the path -----------------------------------------------------------------

    pub fn mode_buttons(&self, cx: &mut Context<Self>) -> gpui::Div {
        let split = self.editor().is_some();
        let all = [(Mode::Text, "align-justify", tr("Text"), self.has_text), (Mode::Split, "columns-2", tr("Text and Tree"), split), (Mode::Tree, "data-tree", tr("Tree"), true), (Mode::Table, "table", tr("Table"), true)];
        ui_kit::view_buttons().children(all.into_iter().filter(|a| a.3).map(|(mode, icon, tip, _)| {
            ui_kit::view_button(("data-mode", mode as usize), icon, tip, self.mode == mode).on_click(cx.listener(move |this, _, window, cx| this.set_mode(mode, window, cx)))
        }))
    }

    fn summary(&self) -> String {
        let Some(tree) = self.tree() else { return if self.error.is_some() { String::new() } else { tr("Reading the text…").into() } };
        let s = &tree.stats;
        let (values, levels) = (thousands(s.values), thousands(s.depth));
        trf("{values} values, {levels} levels, {size}", &[("values", &values), ("levels", &levels), ("size", &crate::file_open::size_label(tree.source().len() as u64))])
    }

    /// "3 of 128", or why there is none.
    fn found_label(&self) -> Option<(String, bool)> {
        if let Some(l) = &self.lost {
            return Some((l.clone(), true));
        }
        let f = self.found.as_ref()?;
        if path::read(&f.query.text, self.format).is_some() {
            return Some((tr("Enter: go to the path").into(), false));
        }
        let Some(h) = &f.hits else { return Some((tr("Searching…").into(), false)) };
        Some(match f.at {
            _ if h.count == 0 => (tr("Not found").into(), true),
            Some(i) => (trf("{i} of {n}", &[("i", &thousands(i + 1)), ("n", &thousands(h.count))]), false),
            None => (trf("{n} found", &[("n", &thousands(h.count))]), false),
        })
    }

    fn render_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = gpui::Focusable::focus_handle(self.search.read(cx), cx).is_focused(window);
        let label = self.found_label();
        let bad = label.as_ref().is_some_and(|l| l.1);
        let arrow = |id: &'static str, icon: &'static str, forward: bool, tip: &'static str, cx: &mut Context<Self>| {
            div()
                .id(id)
                .size(ui_px(20.))
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|s| s.bg(Theme::hover_row()))
                .child(crate::icons::ui_icon(icon, 13., Theme::text_muted()))
                .tooltip(move |_, cx| cx.new(|_| crate::workspace::Tip(tip.into())).into())
                .on_click(cx.listener(move |this, _, _, cx| this.go_found(forward, cx)))
        };
        let scope = |id: &'static str, label: &'static str, keys: bool, on: bool, cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex_shrink_0()
                .px(px(6.))
                .h(ui_px(20.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .cursor_pointer()
                .text_color(if on { Theme::text() } else { Theme::text_dim() })
                .when(on, |d| d.bg(Theme::selection_row()))
                .hover(|s| s.bg(Theme::hover_row()))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_scope(keys, cx)))
        };
        let searching = self.found.is_some();
        div()
            .h(ui_px(36.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(px(8.))
            .pr(px(18.))
            .child(div().flex_1().min_w(px(110.)).max_w(px(320.)).child(ui_kit::editor_field(&self.search, tr("Find a key, a value or a path"), focused, bad, ui_kit::COMPACT_H, cx).w_full()))
            .when(searching, |d| {
                d.child(scope("find-keys", tr("Keys"), true, self.keys, cx)).child(scope("find-values", tr("Values"), false, self.values, cx)).child(
                    div().flex().flex_shrink_0().child(arrow("find-up", "arrow-up", false, tr("Previous"), cx)).child(arrow("find-down", "arrow-down", true, tr("Next"), cx)),
                )
            })
            .child(match label {
                Some((l, bad)) => div().flex_1().min_w_0().one_line().text_color(if bad { Theme::error() } else { Theme::text_muted() }).child(l),
                None => div().flex_1().min_w_0().one_line().text_color(Theme::text_dim()).child(self.summary()),
            })
            .child(self.mode_buttons(cx))
    }

    /// The path of the chosen value; each step goes to what is around it.
    fn render_path(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let chevron = || crate::icons::ui_icon("chevron-right", 10., Theme::text_dim());
        let tree = self.tree().cloned();
        let steps = self.path();
        // The top of a document is not a step of its path, but a node of the chain.
        let extra = self.chain.len().saturating_sub(steps.len());
        let step = |id: usize, text: String, last: bool| {
            div()
                .id(("step", id))
                .px(px(3.))
                .rounded(px(4.))
                .flex_shrink_0()
                .whitespace_nowrap()
                .cursor_pointer()
                .hover(|s| s.bg(Theme::hover_row()))
                .text_color(if last { Theme::text() } else { Theme::text_muted() })
                .child(ui_kit::shortened(&text))
        };
        let root = if self.format == Format::Xml { "/" } else { "$" };
        // A long path keeps its end.
        let from = steps.len().saturating_sub(8);
        let problems = tree.as_ref().map_or(0, |t| t.problems.count);
        div()
            .h(ui_px(24.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(2.))
            .pl(px(10.))
            .pr(px(18.))
            .border_b_1()
            .border_color(Theme::divider())
            .overflow_hidden()
            .child(step(0, root.into(), steps.is_empty()).on_click(cx.listener(|this, _, _, cx| {
                this.select(0, cx);
                this.scroll_to(0.);
            })))
            .when(from > 0, |d| d.child(chevron()).child(div().flex_shrink_0().text_color(Theme::text_dim()).child("…")))
            .children(steps.iter().enumerate().skip(from).flat_map(|(i, s)| {
                let chain: Vec<Node> = self.chain[..(i + 1 + extra).min(self.chain.len())].to_vec();
                let one = step(i + 1, path::label(s), i + 1 == steps.len()).on_click(cx.listener(move |this, _, window, cx| {
                    window.focus(&this.focus);
                    this.choose(chain.clone(), true, cx);
                }));
                [chevron().into_any_element(), one.into_any_element()]
            }))
            .when(!steps.is_empty(), |d| {
                d.child(
                    div()
                        .id("copy-path")
                        .flex_shrink_0()
                        .p(px(3.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|s| s.bg(Theme::hover_row()))
                        .child(crate::icons::ui_icon("copy", 11., Theme::text_dim()))
                        .tooltip(|_, cx| cx.new(|_| crate::workspace::Tip(tr("Copy the Path").into())).into())
                        .on_click(cx.listener(|this, _, _, cx| {
                            let style = this.own_style();
                            this.copy_path(style, cx);
                        })),
                )
            })
            .child(div().flex_1().min_w_0().pl(px(8.)).one_line().text_color(Theme::error()).children(self.error.clone()))
            .when(problems > 0, |d| {
                let first = tree.as_ref().and_then(|t| t.problems.first.first()).map(|p| tr(p.message)).unwrap_or_default();
                d.child(
                    div()
                        .id("problems")
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .px(px(4.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|s| s.bg(Theme::hover_row()))
                        .text_color(Theme::warning())
                        .child(crate::icons::ui_icon("triangle-alert", 12., Theme::warning()))
                        .child(trf("{n} errors in the text", &[("n", &thousands(problems))]))
                        .tooltip(move |_, cx| cx.new(|_| crate::workspace::Tip(first.into())).into())
                        .on_click(cx.listener(|this, _, _, cx| this.next_problem(cx))),
                )
            })
    }

    // --- Differences --------------------------------------------------------------------------

    fn render_differences(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let a = self.against.as_ref()?;
        let title = match &a.list {
            None => tr("Comparing…").to_string(),
            Some(l) if l.count == 0 => trf("The same values as in {name}", &[("name", &a.name)]),
            Some(l) => trf("{n} differences from {name}", &[("n", &thousands(l.count)), ("name", &a.name)]),
        };
        let list = a.list.clone().filter(|l| !l.list.is_empty());
        let count = list.as_ref().map_or(0, |l| l.list.len());
        let rows = list.map(|l| {
            gpui::uniform_list(
                "differences",
                count,
                cx.processor(move |this, range: Range<usize>, _, cx| range.filter_map(|i| this.render_difference(&l, i, cx)).collect::<Vec<_>>()),
            )
            .size_full()
            .track_scroll(a.scroll.clone())
        });
        Some(
            div()
                .flex_shrink_0()
                .h(ui_px(if count == 0 { 30. } else { 30. + 24. * (count as f32).min(7.) }))
                .flex()
                .flex_col()
                .border_t_1()
                .border_color(Theme::divider())
                .bg(Theme::panel())
                .child(
                    div()
                        .h(ui_px(28.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(10.))
                        .child(div().flex_1().min_w_0().one_line().font_weight(FontWeight::MEDIUM).child(title))
                        .child(
                            div()
                                .id("differences-close")
                                .p(px(3.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .hover(|s| s.bg(Theme::hover_row()))
                                .child(crate::icons::ui_icon("x", 12., Theme::text_muted()))
                                .on_click(cx.listener(|this, _, _, cx| this.compare_with(None, cx))),
                        ),
                )
                .child(div().relative().flex_1().min_h_0().children(rows).child(scrollbar(Bar::list(&a.scroll), a.bar.clone())))
                .into_any_element(),
        )
    }

    fn render_difference(&self, l: &diff::Differences, i: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (a, mine) = (self.against.as_ref()?, self.tree()?);
        let d = l.list.get(i)?;
        let value = |tree: &Tree, n: &Option<Node>| {
            n.as_ref().map(|n| {
                let text = if n.opens() { table::preview(tree, n, 80) } else { tree.raw(n.start..n.end, 80).0 };
                let text = on_one_line(&text);
                if settings::hide_secrets() { crate::editor::masked_value(&tree.key(n).unwrap_or_default(), &text) } else { text }
            })
        };
        let sign = match d.change {
            diff::Change::Added => "+",
            diff::Change::Removed => "−",
            diff::Change::Changed => "≠",
        };
        let color = change_color(d.change);
        let part = |t: Option<String>, c: Hsla| div().flex_1().min_w_0().one_line().text_color(c).children(t);
        // While the text is read again its old places mean nothing.
        let now = if self.work.is_none() { value(mine, &d.right) } else { None };
        Some(
            div()
                .id(("difference", i))
                .h(ui_px(24.))
                .w_full()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(10.))
                .cursor_pointer()
                .when(i == a.at, |d| d.bg(Theme::selection_row()))
                .hover(|s| s.bg(Theme::hover_row()))
                .child(div().w(px(10.)).flex_shrink_0().text_color(color).child(sign))
                .child(div().flex_1().min_w_0().one_line().child(path::write(&d.path, self.own_style())))
                .child(part(value(&a.tree, &d.left), Theme::vcs_deleted()))
                .child(part(now, Theme::vcs_added()))
                .on_click(cx.listener(move |this, _, _, cx| this.go_to_difference(i, cx)))
                .into_any_element(),
        )
    }

    fn render_tree(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let bar = self.render_bar(window, cx).into_any_element();
        let path = self.render_path(cx).into_any_element();
        let body = if self.mode == Mode::Table {
            match (&self.list, &self.table) {
                (Some(_), Some(t)) => div().flex_1().min_h_0().child(t.clone()).into_any_element(),
                _ => div().flex_1().min_h_0().child(ui_kit::empty_state("table", tr("A list of objects can be a table: there is none here"))).into_any_element(),
            }
        } else if self.tree.is_none() {
            let text = match &self.error {
                Some(e) => trf("This text cannot be shown as a tree: {error}", &[("error", e)]),
                None => tr("Reading the text…").into(),
            };
            div().flex_1().min_h_0().child(ui_kit::empty_state("data-tree", text)).into_any_element()
        } else {
            let rows = self.render_rows(window, cx);
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(rows)
                .children(self.render_map(cx))
                .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                    if this.dragging {
                        this.dragging = e.dragging();
                        if this.dragging {
                            this.go_to_height(e.position.y, cx);
                        }
                    }
                }))
                .into_any_element()
        };
        let panel = self.render_panel(window, cx);
        div()
            .id("data-view")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(Theme::editor_bg())
            .font_family(ui_font())
            .text_size(ui_px(12.5))
            .text_color(Theme::text())
            // In a table its own filter is the search.
            .child(if self.mode == Mode::Table { div().into_any_element() } else { bar })
            .child(path)
            .child(body)
            .children(panel)
            .children(self.render_differences(cx))
            .into_any_element()
    }
}

fn change_color(c: diff::Change) -> Hsla {
    match c {
        diff::Change::Added => Theme::vcs_added(),
        diff::Change::Removed => Theme::vcs_deleted(),
        diff::Change::Changed => Theme::vcs_modified(),
    }
}

/// `id="7" lang="en"` of an element that has its text on its row.
fn attributes(tree: &Tree, n: &Node) -> String {
    let all = tree.page(n, 0).into_iter().filter(|c| c.kind == Kind::Attribute).take(8);
    all.map(|c| tree.raw(c.extent(), 60).0).collect::<Vec<_>>().join("  ")
}

impl Render for TreeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let corner = |v: &Self, cx: &mut Context<Self>| v.mode_buttons(cx).absolute().top(px(6.)).right(px(18.));
        match self.mode {
            Mode::Text => div().relative().size_full().children(self.editor()).child(corner(self, cx)).into_any_element(),
            Mode::Split => div()
                .size_full()
                .flex()
                .child(div().flex_1().min_w_0().h_full().children(self.editor()))
                .child(div().w(px(1.)).h_full().bg(Theme::divider()))
                .child(div().flex_1().min_w_0().h_full().child(self.render_tree(window, cx)))
                .into_any_element(),
            Mode::Tree => self.render_tree(window, cx),
            Mode::Table => div().relative().size_full().child(self.render_tree(window, cx)).child(corner(self, cx).top(px(28.))).into_any_element(),
        }
    }
}
