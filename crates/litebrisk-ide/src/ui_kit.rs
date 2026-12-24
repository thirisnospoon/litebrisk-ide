//! Shared controls: one look for text inputs and buttons (height, padding, radius, border,
//! placeholder position), so toolbars and dialogs line up.

use crate::theme::ui_px;
use gpui::{div, prelude::*, px, Div, Entity, Stateful, Styled};

use crate::editor::Editor;
use crate::theme::{ui_font, Theme};

/// Text cut to one line with "…" at the end when it does not fit.
///
/// gpui's own `.truncate()` (no wrapping plus `text_ellipsis`) never cuts: a text that does
/// not wrap keeps the size of its first measure, which is the full width, so it is clipped
/// mid-letter instead. Text that may wrap is measured again for its real width, and one
/// line of it, cut to that width, gets the ellipsis.
pub trait OneLine: Styled + Sized {
    fn one_line(self) -> Self {
        self.overflow_hidden().whitespace_normal().text_ellipsis().line_clamp(1)
    }
}

impl<T: Styled> OneLine for T {}

/// Texts up to this many characters keep their width; longer ones take the room there is and
/// are cut to it (an element that is as wide as its text cannot be cut with an ellipsis).
const SHORT: usize = 40;

pub fn as_wide_as(text: &str) -> gpui::Div {
    match text.chars().nth(SHORT) {
        None => div().flex_shrink_0().whitespace_nowrap(),
        Some(_) => div().flex_1().min_w_0().one_line(),
    }
}

/// At most `SHORT` characters of a name.
pub fn shortened(s: &str) -> String {
    match s.char_indices().nth(SHORT) {
        None => s.to_string(),
        Some((i, _)) => format!("{}…", &s[..i]),
    }
}

/// Inputs and buttons in dialogs and tool window toolbars.
pub const CONTROL_H: f32 = 28.;
/// Inputs in thin bars (the editor's Find bar, the Git log filter).
pub const COMPACT_H: f32 = 26.;
pub const RADIUS: f32 = 5.;
/// Text size of one-line fields (typed text and placeholder), in the UI font.
pub const FIELD_TEXT: f32 = 13.;

/// The frame every text input shares: border (accent when focused, red when the value is
/// wrong), background, radius and a vertically centered row.
pub fn input_frame(focused: bool, bad: bool, h: f32) -> Div {
    div()
        .relative()
        .flex_shrink_0()
        .h(px(h))
        .flex()
        .items_center()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(if bad {
            Theme::error()
        } else if focused {
            Theme::accent()
        } else {
            Theme::divider()
        })
        .bg(Theme::bg())
        .overflow_hidden()
}

/// A one-line editor inside a box of height `h` (its parent's inner height): the editor's
/// line is centered, and the placeholder sits exactly where typed text goes (same font,
/// size and left offset as the editor), so nothing shifts when typing starts.
pub fn editor_slot(e: &Entity<Editor>, placeholder: impl Into<gpui::SharedString>, show_placeholder: bool, h: f32) -> Div {
    let lh = crate::editor::line_height();
    let top = ((h - lh) / 2.).floor().max(0.);
    div().relative().flex_1().min_w_0().h_full().child(div().absolute().left_0().right_0().top(px(top)).h(px(lh)).child(e.clone())).when(
        show_placeholder,
        |d| {
            d.child(
                div()
                    .absolute()
                    .top(px(top))
                    .left(px(8.))
                    .h(px(lh))
                    .flex()
                    .items_center()
                    .whitespace_nowrap()
                    .font_family(ui_font())
                    .text_size(ui_px(FIELD_TEXT))
                    .text_color(Theme::text_dim())
                    .child(placeholder.into()),
            )
        },
    )
}

/// A one-line editor field: `input_frame` around `editor_slot`.
pub fn editor_field(e: &Entity<Editor>, placeholder: impl Into<gpui::SharedString>, focused: bool, bad: bool, h: f32, cx: &gpui::App) -> Div {
    let empty = e.read(cx).buffer.len_chars() == 0;
    input_frame(focused, bad, h).child(editor_slot(e, placeholder, empty && !focused, h - 2.)).when(focused, |d| d.child(focus_ring(RADIUS, 0.)))
}

/// A field of several lines; the caller gives it its height.
pub fn text_area(e: &Entity<Editor>, placeholder: &'static str, focused: bool, cx: &gpui::App) -> Div {
    let hint = (e.read(cx).buffer.len_chars() == 0 && !focused).then(|| {
        div().absolute().top(px(4.)).left(px(8.)).font_family(ui_font()).text_size(ui_px(FIELD_TEXT)).text_color(Theme::text_dim()).child(placeholder)
    });
    input_frame(focused, false, 0.)
        .h_auto()
        .child(div().absolute().inset_0().py(px(3.)).overflow_hidden().child(e.clone()).children(hint))
        .when(focused, |d| d.child(focus_ring(RADIUS, 0.)))
}

/// The keyboard focus ring: 2 px in the focus color, following the radius `r` of an element
/// with a 1 px border. `out` is how far its outer edge sits outside the element: 0 for fields
/// and outlined controls (the ring takes the place of their border), 3 for ones filled with
/// the accent (a 1 px gap, then the ring), where a ring inside would vanish. Added as the
/// element's last child (the element is `relative`), it paints over the content and changes
/// no layout. Every focused field, button, checkbox and choice in Settings, dialogs and
/// popups wears this one.
pub fn focus_ring(r: f32, out: f32) -> Div {
    // Absolute children are placed from the padding box, inside the 1 px border.
    let o = out + 1.;
    div().absolute().top(px(-o)).left(px(-o)).right(px(-o)).bottom(px(-o)).rounded(px(r + out)).border_2().border_color(Theme::focus_ring())
}

/// Hover and pressed backgrounds of a button: a filled (default) one darkens the accent, the
/// rest take the hover / press colors of rows and tool buttons.
pub fn button_states(d: Stateful<Div>, primary: bool) -> Stateful<Div> {
    if primary {
        d.hover(|s| s.bg(Theme::accent_hover()).border_color(Theme::accent_hover())).active(|s| s.bg(Theme::accent_press()).border_color(Theme::accent_press()))
    } else {
        d.hover(|s| s.bg(Theme::hover_row())).active(|s| s.bg(Theme::press()))
    }
}

/// Floating: the corner radius of a panel and the gap between panels.
pub const ISLAND_R: f32 = 8.;
pub const ISLAND_GAP: f32 = 6.;

/// Floating: makes `d` a rounded panel. GPUI clips children to a rectangle, so caps in the
/// frame color over the four corners round whatever the panel's content paints there; call
/// it after the content children (the caps must paint last).
pub fn island(d: Div) -> Div {
    let cap = |name: &'static str| crate::icons::icon(name, ISLAND_R, Theme::frame());
    d.relative()
        .rounded(px(ISLAND_R))
        .overflow_hidden()
        .child(div().absolute().top_0().left_0().child(cap("island-tl")))
        .child(div().absolute().top_0().right_0().child(cap("island-tr")))
        .child(div().absolute().bottom_0().left_0().child(cap("island-bl")))
        .child(div().absolute().bottom_0().right_0().child(cap("island-br")))
}

/// Height of a tool window's header row (Floating: 32, Classic: 34).
pub fn header_h() -> f32 {
    (if crate::theme::floating() { 32. } else { 34. }) * crate::theme::ui_scale()
}

/// A tool window's header row: one height, padding and text size in every tool window.
pub fn tool_header() -> Div {
    div().h(px(header_h())).flex_none().flex().items_center().gap(px(4.)).pl(px(12.)).pr(px(6.)).text_size(ui_px(13.))
}

/// A tool window's title in its header (13 px semibold).
pub fn tool_title(t: impl Into<gpui::SharedString>) -> Div {
    div().flex_none().pr(px(8.)).text_size(ui_px(13.)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(Theme::text()).whitespace_nowrap().child(t.into())
}

/// An action in a tool window's header: a 24 px square, radius 4, hover and pressed states.
pub fn header_action(id: impl Into<gpui::ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .size(ui_px(24.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .cursor_pointer()
        .text_color(Theme::text_muted())
        .hover(|s| s.bg(Theme::hover_row()).text_color(Theme::text()))
        .active(|s| s.bg(Theme::press()))
}

/// An empty tool window or editor: the message centered; in Floating with a muted icon above.
pub fn empty_state(icon: &'static str, text: impl Into<gpui::SharedString>) -> Div {
    div()
        .flex_1()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.))
        .px(px(16.))
        .text_size(ui_px(13.))
        .text_color(Theme::text_muted())
        .when(crate::theme::floating(), |d| d.child(crate::icons::ui_icon(icon, 32., Theme::text_dim().opacity(0.7))))
        .child(div().max_w(px(460.)).text_center().child(text.into()))
}

/// Floating: a pill that just became active fades its highlight in (140 ms, ease-out). The
/// animation is keyed by `id`, which is only rendered while the pill is active, so it plays
/// on every switch and costs nothing afterwards.
pub fn pill_in<E: IntoElement + Styled + 'static>(e: E, id: impl Into<gpui::ElementId>, active: bool, color: gpui::Hsla) -> gpui::AnyElement {
    use gpui::{Animation, AnimationExt};
    if !(active && crate::theme::floating()) {
        return e.into_any_element();
    }
    e.with_animation(id.into(), Animation::new(std::time::Duration::from_millis(140)).with_easing(gpui::ease_out_quint()), move |d, t| {
        d.bg(color.opacity(color.a * t))
    })
    .into_any_element()
}

/// Popups, menus, dialogs and notices: in Floating, radius 10 and a soft two-layer shadow;
/// in Classic, the usual large shadow (the element keeps its own radius).
pub fn floating<E: Styled>(e: E) -> E {
    if !crate::theme::floating() {
        return e.shadow_lg();
    }
    let a = if settings::is_light() { 0.5 } else { 1. };
    let layer = |alpha: f32, y: f32, blur: f32| gpui::BoxShadow {
        color: gpui::hsla(0., 0., 0., alpha * a),
        offset: gpui::point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(0.),
    };
    e.rounded(px(10.)).shadow(vec![layer(0.32, 12., 32.), layer(0.22, 2., 6.)])
}

/// A text button of the same height as the inputs; `primary` is filled with the accent.
pub fn button(id: &'static str, label: &'static str, enabled: bool, primary: bool) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .flex_shrink_0()
        .h(ui_px(CONTROL_H))
        .px(px(12.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS))
        .border_1()
        .text_size(ui_px(12.5))
        .when(primary && enabled, |d| d.bg(Theme::accent()).border_color(Theme::accent()).text_color(Theme::on_accent()))
        .when(!(primary && enabled), |d| d.border_color(Theme::divider()))
        .when(!enabled, |d| d.text_color(Theme::text_dim()))
        .when(enabled, |d| button_states(d.cursor_pointer(), primary))
        .child(label)
}

/// One of several choices (or the half of a − / + pair): outlined, tinted when `on`.
pub fn chip(id: impl Into<gpui::ElementId>, label: String, on: bool, focused: bool) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .px(px(10.))
        .h(ui_px(26.))
        .flex()
        .items_center()
        .rounded(px(5.))
        .cursor_pointer()
        .border_1()
        .border_color(if on { Theme::accent() } else { Theme::divider() })
        .when(on, |x| x.bg(Theme::selection_row()))
        .when(!on, |x| x.hover(|st| st.bg(Theme::hover_row())).active(|st| st.bg(Theme::press())))
        .child(label)
        .when(focused, |x| x.child(focus_ring(5., 0.)))
}

/// A checkbox with its label and a dimmer note; filled with the accent when on, so its focus
/// ring sits outside.
pub fn checkbox(id: impl Into<gpui::ElementId>, on: bool, focused: bool, label: impl Into<gpui::SharedString>, note: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.))
        .cursor_pointer()
        .child(
            div()
                .relative()
                .size(ui_px(16.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(3.))
                .border_1()
                .border_color(if on { Theme::accent() } else { Theme::divider() })
                .when(on, |x| x.bg(Theme::accent()).child(crate::icons::ui_icon("check-bold", 12., Theme::on_accent())))
                .when(focused, |x| x.child(focus_ring(3., if on { 3. } else { 0. }))),
        )
        // Label and note wrap when a translation is longer than the row.
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_wrap()
                .gap_x(px(8.))
                .child(div().min_w_0().child(label.into()))
                .when(!note.is_empty(), |x| x.child(div().min_w_0().text_color(Theme::text_dim()).child(note))),
        )
}

/// The switch of a tab's views in the top right corner of the editor; its buttons are
/// [`view_button`]s.
pub fn view_buttons() -> Div {
    div().flex().flex_shrink_0().gap(px(2.)).p(px(2.)).rounded(px(6.)).bg(Theme::panel()).border_1().border_color(Theme::divider())
}

pub fn view_button(id: impl Into<gpui::ElementId>, icon: &'static str, tip: &'static str, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .size(ui_px(22.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .cursor_pointer()
        .when(on, |d| d.bg(Theme::selection_row()))
        .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
        .tooltip(move |_, cx| cx.new(|_| crate::workspace::Tip(tip.into())).into())
        .child(crate::icons::ui_icon(icon, 14., if on { Theme::text() } else { Theme::text_muted() }))
        // The press is not one in the editor under the button.
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// A square icon button of the same height as the inputs.
pub fn icon_button(id: &'static str, icon: &'static str, enabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .flex_shrink_0()
        .size(ui_px(CONTROL_H))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(Theme::divider())
        .when(enabled, |d| button_states(d.cursor_pointer(), false))
        .child(crate::icons::ui_icon(icon, 16., if enabled { Theme::text_muted() } else { Theme::text_dim().opacity(0.5) }))
}
