//! The color picker a swatch in the gutter opens: a field of saturation and brightness, a hue and
//! an opacity bar, and the literal as it will be written. Apply replaces it in its own notation.

use super::menu_ui::Entry;
use super::Workspace;
use crate::editor::code_notes::PickedColor;
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use gpui::prelude::*;
use gpui::{
    canvas, div, hsla, linear_color_stop, linear_gradient, px, relative, AnyElement, Bounds, Context, Entity, Focusable, Hsla, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, Subscription, Window,
};
use i18n::tr;
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use syntax::colors;
use syntax::css::Color;

const W: f32 = 236.;
/// What the panel is taken for when it has to stay in the window.
const H: f32 = 272.;

/// What the mouse changes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Field,
    Hue,
    Opacity,
}

pub(super) struct ColorPicker {
    target: Entity<Editor>,
    range: Range<usize>,
    literal: String,
    old: Color,
    /// Kept apart from the color: grey has no hue, and black no saturation.
    hue: f32,
    saturation: f32,
    value: f32,
    opacity: f32,
    pub(super) text: Entity<Editor>,
    at: Point<Pixels>,
    /// Where the field and the bars were drawn.
    boxes: [Rc<Cell<Bounds<Pixels>>>; 3],
    drag: Option<Part>,
    _sub: Subscription,
}

impl ColorPicker {
    fn color(&self) -> Color {
        Color::from_hsv(self.hue, self.saturation, self.value, self.opacity)
    }

    fn set(&mut self, c: Color) {
        let (h, s, v) = c.to_hsv();
        if s > 0. {
            self.hue = h;
        }
        if v > 0. {
            self.saturation = s;
        }
        (self.value, self.opacity) = (v, c.a);
    }
}

fn paint(c: Color) -> Hsla {
    gpui::Rgba { r: c.r, g: c.g, b: c.b, a: c.a }.into()
}

impl Workspace {
    /// A swatch was clicked: the picker, or first the choice of one of the line's colors.
    pub(super) fn pick_color(&mut self, target: Entity<Editor>, colors: &[PickedColor], at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if let [color] = colors {
            return self.open_color_picker(target, color.clone(), at, window, cx);
        }
        let entry = |c: &PickedColor| {
            let (target, c) = (target.clone(), c.clone());
            Entry::Item {
                label: c.literal.clone(),
                shortcut: String::new(),
                enabled: true,
                run: Rc::new(move |this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| this.open_color_picker(target.clone(), c.clone(), at, window, cx)),
            }
        };
        self.open_menu(at, colors.iter().map(entry).collect(), cx);
    }

    fn open_color_picker(
        &mut self,
        target: Entity<Editor>,
        PickedColor { range, literal, color }: PickedColor,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if target.read(cx).buffer.read_only {
            self.status = tr("The file is read-only").into();
            return cx.notify();
        }
        let text = cx.new(|cx| {
            let mut e = Editor::scratch(&literal, cx);
            e.buffer.auto_pairs = false;
            e.is_field = true;
            e.buffer.select_all();
            e
        });
        let sub = cx.observe(&text, |this: &mut Workspace, text, cx| {
            let Some(p) = this.color_picker.as_mut() else { return };
            let typed = text.read(cx).text_string();
            // The field also tells of caret moves and of what the mouse wrote into it.
            if let Some(c) = colors::parse(&typed).filter(|_| typed != colors::rewrite(&p.literal, p.color())) {
                p.set(c);
            }
            cx.notify();
        });
        window.focus(&text.read(cx).focus_handle(cx));
        let mut p = ColorPicker {
            target,
            range,
            literal,
            old: color,
            hue: 0.,
            saturation: 0.,
            value: 0.,
            opacity: 1.,
            text,
            at,
            boxes: Default::default(),
            drag: None,
            _sub: sub,
        };
        p.set(color);
        self.color_picker = Some(p);
        cx.notify();
    }

    fn close_color_picker(&mut self, apply: bool, window: &mut Window, cx: &mut Context<Self>) {
        if apply && self.color_picker.as_ref().is_some_and(|p| colors::parse(&p.text.read(cx).text_string()).is_none()) {
            return;
        }
        let Some(p) = self.color_picker.take() else { return };
        window.focus(&p.target.read(cx).focus_handle(cx));
        cx.notify();
        if !apply || p.color() == p.old {
            return;
        }
        let new = colors::rewrite(&p.literal, p.color());
        // The file can have been read again from the disk under the panel.
        if p.target.read(cx).text_string().get(p.range.clone()) != Some(&p.literal) {
            return self.show_toast(tr("The code has changed: the color was not replaced").into(), true, cx);
        }
        if new != p.literal {
            p.target.update(cx, |e, cx| e.apply_byte_edits(vec![(p.range, new)], cx));
        }
    }

    /// Keys while the picker is open; the rest go to its text field.
    pub(super) fn color_picker_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.color_picker.is_none() {
            return false;
        }
        match e.keystroke.key.as_str() {
            "enter" => self.close_color_picker(true, window, cx),
            "escape" => self.close_color_picker(false, window, cx),
            "tab" => {}
            _ => return false,
        }
        true
    }

    /// The mouse is at `at` on this part.
    fn drag_color(&mut self, part: Part, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(p) = self.color_picker.as_mut() else { return };
        let b = p.boxes[part as usize].get();
        if b.size.width <= px(0.) || b.size.height <= px(0.) {
            return;
        }
        let x = ((at.x - b.left()) / b.size.width).clamp(0., 1.);
        let y = ((at.y - b.top()) / b.size.height).clamp(0., 1.);
        match part {
            Part::Field => (p.saturation, p.value) = (x, 1. - y),
            // 360 is 0 again.
            Part::Hue => p.hue = (x * 360.).min(359.9),
            Part::Opacity => p.opacity = (x * 100.).round() / 100.,
        }
        p.drag = Some(part);
        let text = colors::rewrite(&p.literal, p.color());
        p.text.update(cx, |e, cx| e.replace_all_text(&text, cx));
        cx.notify();
    }

    pub(super) fn render_color_picker(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.color_picker.as_ref()?;
        let viewport = window.viewport_size();
        let (w, h) = (f32::from(ui_px(W)), f32::from(ui_px(H)));
        let left = f32::from(p.at.x).min(f32::from(viewport.width) - w - 8.).max(8.);
        // Under the line, or above it at the bottom of the window.
        let below = f32::from(p.at.y) + 14.;
        let top = if below + h > f32::from(viewport.height) - 8. { (f32::from(p.at.y) - h - 14.).max(8.) } else { below };
        let color = p.color();
        let ok = colors::parse(&p.text.read(cx).text_string()).is_some();
        let area = |part: Part, id: &'static str, h: f32, cx: &mut Context<Self>| {
            let place = p.boxes[part as usize].clone();
            div()
                .id(id)
                .relative()
                .w_full()
                .h(ui_px(h))
                .rounded(px(3.))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.drag_color(part, e.position, cx);
                    }),
                )
                .child(canvas(move |b, _, _| place.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
        };
        let layer = || div().absolute().top_0().left_0().size_full().rounded(px(3.));
        // Two rings, so that the mark shows on any color.
        let ring = |x: f32, y: f32| {
            div().absolute().left(relative(x)).top(relative(y)).ml(px(-6.)).mt(px(-6.)).size(px(12.)).rounded_full().border_2().border_color(gpui::black()).child(
                div().size_full().rounded_full().border_1().border_color(gpui::white()),
            )
        };
        let pure = hsla(p.hue / 360., 1., 0.5, 1.);
        let field = area(Part::Field, "color-field", 128., cx)
            .bg(pure)
            .child(layer().bg(linear_gradient(90., linear_color_stop(gpui::white(), 0.), linear_color_stop(gpui::white().opacity(0.), 1.))))
            .child(layer().bg(linear_gradient(180., linear_color_stop(gpui::black().opacity(0.), 0.), linear_color_stop(gpui::black(), 1.))))
            .child(ring(p.saturation, 1. - p.value));
        let rainbow = (0..6).map(|i| {
            let stop = |n: i32| hsla(n as f32 / 6., 1., 0.5, 1.);
            div().flex_1().h_full().bg(linear_gradient(90., linear_color_stop(stop(i), 0.), linear_color_stop(stop(i + 1), 1.)))
        });
        let hue = area(Part::Hue, "color-hue", 14., cx).child(layer().overflow_hidden().flex().children(rainbow)).child(ring(p.hue / 360., 0.5));
        let solid = paint(Color { a: 1., ..color });
        let opacity = area(Part::Opacity, "color-opacity", 14., cx)
            .bg(Theme::editor_bg())
            .border_1()
            .border_color(Theme::divider())
            .child(layer().bg(linear_gradient(90., linear_color_stop(solid.opacity(0.), 0.), linear_color_stop(solid, 1.))))
            .child(ring(p.opacity, 0.5));
        let sample = |c: Color| div().w(ui_px(22.)).h_full().bg(paint(c));
        let samples = div()
            .flex()
            .flex_none()
            .h(ui_px(ui_kit::COMPACT_H))
            .rounded(px(3.))
            .overflow_hidden()
            .bg(Theme::editor_bg())
            .border_1()
            .border_color(Theme::divider())
            .child(sample(p.old))
            .child(sample(color));
        let focused = p.text.read(cx).focus_handle(cx).is_focused(window);
        let text = ui_kit::editor_field(&p.text, "", focused, !ok, ui_kit::COMPACT_H, cx).flex_1().min_w_0();
        let panel = div()
            .id("color-picker")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(w))
            .p(px(10.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .bg(Theme::panel())
            .border_1()
            .border_color(Theme::divider())
            .rounded(px(8.))
            .map(ui_kit::floating)
            .text_size(ui_px(12.5))
            .text_color(Theme::text())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(field)
            .child(hue)
            .child(opacity)
            .child(div().flex().items_center().gap(px(8.)).child(samples).child(text))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(ui_kit::button("color-cancel", tr("Cancel"), true, false).on_click(cx.listener(|this, _, w, cx| this.close_color_picker(false, w, cx))))
                    .child(ui_kit::button("color-apply", tr("Apply"), ok, true).when(ok, |b| {
                        b.on_click(cx.listener(|this, _, w, cx| this.close_color_picker(true, w, cx)))
                    })),
            );
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| this.close_color_picker(false, w, cx)))
                // On the whole window: a drag goes on past the edges of the bars.
                .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                    let Some(part) = this.color_picker.as_ref().and_then(|p| p.drag) else { return };
                    if e.pressed_button == Some(MouseButton::Left) {
                        this.drag_color(part, e.position, cx);
                    } else if let Some(p) = this.color_picker.as_mut() {
                        p.drag = None;
                    }
                }))
                .child(panel)
                .into_any_element(),
        )
    }
}
