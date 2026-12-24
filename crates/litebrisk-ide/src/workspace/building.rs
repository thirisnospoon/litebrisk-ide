//! The windows for building, releasing and starting the user's program. The workspace holds
//! them in one place: their fields, keys and drawing are asked for together.

use super::Workspace;
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Entity, KeyDownEvent, Window};

#[derive(Default)]
pub(super) struct Building {
    pub(super) form: Option<super::script_form_ui::FormDialog>,
    pub(super) pythons: Option<super::test_pythons_ui::TestPythons>,
    pub(super) executable: Option<super::executable_ui::ExecutableDialog>,
    pub(super) outcome: Option<super::executable_ui::Outcome>,
    pub(super) release: Option<super::release_ui::ReleaseDialog>,
    /// The build, or the program it made, whose end the result window waits for.
    pub(super) going: Option<super::executable_ui::Going>,
}

impl Building {
    /// The text fields of the open window.
    pub(super) fn fields(&self) -> Vec<Entity<Editor>> {
        self.form.iter().flat_map(|d| d.fields()).chain(self.executable.iter().flat_map(|d| d.fields())).chain(self.release.iter().flat_map(|d| d.fields())).collect()
    }
}

/// A one-line text field.
pub(super) fn field(text: &str, cx: &mut Context<Workspace>) -> Entity<Editor> {
    cx.new(|cx| {
        let mut e = Editor::scratch(text, cx);
        e.buffer.auto_pairs = false;
        e.is_field = true;
        e
    })
}

/// A row of a window: its label, `width` wide, and the control.
pub(super) fn labelled(label: &'static str, width: f32, control: gpui::Div) -> gpui::Div {
    let label = div().w(ui_px(width)).flex_none().h(ui_px(ui_kit::CONTROL_H)).flex().items_center().text_color(Theme::text_muted()).child(label);
    div().flex_none().flex().gap(px(10.)).child(label).child(control.flex_1().min_w_0())
}

impl Workspace {
    /// Keys while one of the windows is open.
    pub(super) fn building_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.script_form_key(e, window, cx) || self.test_pythons_key(e, window, cx) || self.executable_key(e, window, cx) || self.release_key(e, window, cx)
    }

    pub(super) fn render_building(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.render_script_form(window, cx).or_else(|| self.render_test_pythons(cx)).or_else(|| self.render_executable(window, cx)).or_else(|| self.render_release(window, cx))
    }
}
