//! The windows and overlays of Theme from Picture, the shown shortcuts, My Productivity and the
//! history slider, as `Workspace` holds them, and where keys and painting reach them.

use super::{fade_in, Enter, Workspace};
use crate::editor::Editor;
use gpui::{Context, Entity, KeyDownEvent, Window};

#[derive(Default)]
pub(super) struct Look {
    pub picture_theme: Option<super::picture_theme_ui::PictureTheme>,
    pub slider: Option<super::history_slider_ui::Slider>,
    pub my_day: Option<super::my_day_ui::MyDay>,
    pub shortcuts: super::shortcut_overlay_ui::Overlay,
}

impl Workspace {
    /// The text fields of these windows, for the actions of text editing.
    pub(super) fn look_fields(&self) -> Option<Entity<Editor>> {
        self.look.picture_theme.as_ref().map(|d| d.name_field())
    }

    /// Whether the key belonged to one of the windows.
    pub(super) fn look_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.look.my_day.is_some() {
            self.my_day_key(e, window, cx);
            return true;
        }
        self.look.picture_theme.is_some() && self.picture_theme_key(e, window, cx)
    }

    pub(super) fn render_look(&self, window: &Window, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let theme = self.render_picture_theme(window, cx).map(|e| fade_in("picture-theme-in", e, Enter::Dialog));
        let shortcuts = self.render_shown_shortcuts().map(|e| fade_in("shown-shortcuts-in", e, Enter::Toast));
        let my_day = self.render_my_day(cx).map(|e| fade_in("my-day-in", e, Enter::Dialog));
        theme.into_iter().chain(my_day).chain(shortcuts).collect()
    }
}
