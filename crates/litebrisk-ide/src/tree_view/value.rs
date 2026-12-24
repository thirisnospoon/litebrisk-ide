//! The panel under the rows: the chosen value whole, and what it means.

use super::*;
use crate::theme::{ui_font, ui_px, Theme};
use crate::ui_kit::{self, OneLine as _};
use datatree::decode;
use gpui::{div, px, AnyElement, ObjectFit};

/// The panel shows this much of a value.
const SHOWN: usize = 100 << 10;

/// What the panel shows, made once for a value.
pub(super) struct Facts {
    version: u64,
    node: Node,
    text: String,
    /// Its beginning only.
    cut: bool,
    /// (what, value): the type, the size, dates, the parts of a UUID.
    lines: Vec<(&'static str, String)>,
    /// A readable form of the text: the JSON inside it, the parts of a JWT.
    readable: Option<(&'static str, String)>,
    picture: Option<Arc<gpui::Image>>,
}

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Root => tr("Document"),
        Kind::Object => tr("Object"),
        Kind::Array => tr("List"),
        Kind::String | Kind::Text | Kind::CData => tr("Text"),
        Kind::Number => tr("Number"),
        Kind::Bool => tr("True or false"),
        Kind::Null => tr("Null"),
        Kind::Other => tr("Other"),
        Kind::Missing => tr("Missing"),
        Kind::Element => tr("Element"),
        Kind::Attribute => tr("Attribute"),
        Kind::Comment => tr("Comment"),
        Kind::Instruction => tr("Instruction"),
    }
}

pub(super) fn image_format(p: decode::Picture) -> gpui::ImageFormat {
    use decode::Picture as P;
    match p {
        P::Png => gpui::ImageFormat::Png,
        P::Jpeg => gpui::ImageFormat::Jpeg,
        P::Gif => gpui::ImageFormat::Gif,
        P::WebP => gpui::ImageFormat::Webp,
        P::Bmp => gpui::ImageFormat::Bmp,
        P::Svg => gpui::ImageFormat::Svg,
    }
}

impl Facts {
    fn of(tree: &Tree, version: u64, n: &Node) -> Facts {
        let container = n.kind.is_container() && n.text.is_none();
        let (text, cut) = if container && n.opens() { tree.raw(n.start..n.end, SHOWN) } else { tree.value(n, SHOWN) };
        let mut lines = vec![(tr("Type"), kind_name(n.kind).to_string())];
        if container {
            lines.push((tr("Inside"), crate::csv_view::thousands(n.count)));
        }
        let size = n.text.clone().unwrap_or(n.start..n.end).len();
        if !cut && !container && matches!(n.kind, Kind::String | Kind::Text | Kind::CData | Kind::Element | Kind::Attribute) {
            lines.push((tr("Characters"), crate::csv_view::thousands(text.chars().count())));
        }
        if size > 1024 {
            lines.push((tr("Size"), crate::file_open::size_label(size as u64)));
        }
        let mut f = Facts { version, node: n.clone(), text, cut, lines, readable: None, picture: None };
        if !container && !cut {
            f.decode(&tree.key(n).unwrap_or_default(), n.kind);
        } else if !container && decode::is_picture(&f.text[..f.text.floor_char_boundary(128)]).is_some() && size <= 16 << 20 {
            // A picture is longer than what is shown of it.
            f.picture_of(&tree.value(n, usize::MAX).0);
        }
        f
    }

    fn picture_of(&mut self, text: &str) {
        if let Some((kind, bytes)) = decode::picture(text) {
            self.lines.push((tr("Picture"), format!("{}, {}", format!("{kind:?}").to_uppercase(), crate::file_open::size_label(bytes.len() as u64))));
            self.picture = Some(Arc::new(gpui::Image::from_bytes(image_format(kind), bytes)));
        }
    }

    fn decode(&mut self, key: &str, kind: Kind) {
        let t = self.text.trim().to_string();
        if kind == Kind::Number || t.bytes().all(|b| b.is_ascii_digit()) {
            if let Some(d) = decode::looks_like_time(key, &t) {
                self.lines.push((tr("As a date"), d));
            }
            return;
        }
        if let Some(n) = decode::parse_date(&t) {
            self.lines.push((tr("Unix time"), (n / 1_000_000_000).to_string()));
        }
        if let Ok(parts) = decode::uuid(&t) {
            // The first is the UUID itself.
            self.lines.extend(parts.into_iter().skip(1).map(|(k, v)| (tr(k), v)));
        }
        if let Ok(j) = decode::jwt(&t) {
            self.lines.extend(j.times());
            self.lines.push((tr("Signature"), tr("not checked").into()));
            self.readable = Some((tr("Parts of the token"), j.text()));
        } else if t.starts_with(['{', '[']) {
            if let Ok(v) = format::json::format(&t, format::json::Style::Pretty("  ".into())) {
                self.readable = Some((tr("JSON in the text"), v));
            }
        }
        self.picture_of(&t);
    }
}

impl TreeView {
    pub(super) fn render_panel(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (version, tree) = self.tree.clone()?;
        let n = self.node().filter(|_| self.panel)?.clone();
        if !self.facts.as_ref().is_some_and(|f| f.version == version && f.node == n) {
            self.facts = Some(Facts::of(&tree, version, &n));
        }
        let f = self.facts.as_ref()?;
        let editing = self.editing.as_ref().is_some_and(|e| e.what == Typing::Panel);
        let key = tree.key(&n).unwrap_or_default();
        let shown = |t: &str| if settings::hide_secrets() { crate::editor::masked_value(&key, t) } else { t.to_string() };
        let block = |id: &'static str, text: String| {
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_y_scroll()
                .px(px(10.))
                .py(px(6.))
                .rounded(px(5.))
                .bg(Theme::editor_bg())
                .font_family(crate::theme::mono_font())
                .text_size(ui_px(12.))
                .child(text)
        };
        let focused = gpui::Focusable::focus_handle(self.long.read(cx), cx).is_focused(window);
        let body = if editing {
            ui_kit::input_frame(focused, self.refused.is_some(), 70.)
                .h_full()
                .flex_1()
                .min_w_0()
                .child(div().size_full().py(px(3.)).child(self.long.clone()))
                .when(focused, |d| d.child(ui_kit::focus_ring(ui_kit::RADIUS, 0.)))
                .into_any_element()
        } else if let Some(p) = &f.picture {
            div().flex_1().min_w_0().h_full().rounded(px(5.)).bg(Theme::editor_bg()).p(px(6.)).child(gpui::img(p.clone()).size_full().object_fit(ObjectFit::ScaleDown)).into_any_element()
        } else {
            let text = shown(&f.text) + if f.cut { "…" } else { "" };
            block("value-text", text).into_any_element()
        };
        let hint = match (editing, self.can(Do::Edit)) {
            (true, _) => tr("Enter: write, Shift+Enter: new line, Esc: cancel"),
            (_, true) => tr("Enter: edit"),
            _ => "",
        };
        let line = |(k, v): &(&'static str, String)| {
            div().flex().gap(px(8.)).child(div().w(ui_px(78.)).flex_shrink_0().one_line().text_color(Theme::text_dim()).child(*k)).child(div().flex_1().min_w_0().child(v.clone()))
        };
        let height = if f.readable.is_some() || f.picture.is_some() { 190. } else { 132. };
        Some(
            div()
                .flex_shrink_0()
                .h(ui_px(height))
                .flex()
                .flex_col()
                .gap(px(6.))
                .p(px(8.))
                .border_t_1()
                .border_color(Theme::divider())
                .bg(Theme::panel())
                .font_family(ui_font())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(div().flex_shrink_0().child(if key.is_empty() { tr("Value").to_string() } else { ui_kit::shortened(&key) }))
                        .child(div().flex_1().min_w_0().one_line().text_color(Theme::error()).children(self.refused.clone().filter(|_| editing)))
                        .child(div().flex_shrink_0().text_color(Theme::text_dim()).child(hint))
                        .child(
                            div()
                                .id("value-close")
                                .size(ui_px(18.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.))
                                .cursor_pointer()
                                .hover(|s| s.bg(Theme::hover_row()))
                                .child(crate::icons::ui_icon("x", 12., Theme::text_muted()))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.cancel_edit(window, cx);
                                    this.panel = false;
                                })),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .gap(px(8.))
                        .child(body)
                        .children(f.readable.as_ref().filter(|_| !editing).map(|(_, t)| block("value-readable", shown(t))))
                        .child(div().id("value-facts").w(ui_px(250.)).flex_shrink_0().h_full().overflow_y_scroll().text_color(Theme::text_muted()).children(f.lines.iter().map(line))),
                )
                .into_any_element(),
        )
    }

    #[cfg(feature = "smoke")]
    /// The lines beside the value, and whether it is shown as a picture.
    pub fn smoke_facts(&self) -> Option<(String, bool)> {
        self.facts.as_ref().map(|f| (format!("{:?}", f.lines), f.picture.is_some()))
    }
}
