//! The windows of everyday comfort (File Encoding, Clean Screenshot) and Power Save Mode, as `Workspace` holds
//! them, and where keys and painting reach them.

use super::{fade_in, Enter, Workspace};
use gpui::{Context, KeyDownEvent, Window};

#[derive(Default)]
pub(super) struct Comfort {
    pub encoding: Option<super::encoding_ui::EncodingDialog>,
    pub shot: Option<super::clean_shot_ui::CleanShot>,
    /// The picture is being taken.
    pub shot_work: Option<gpui::Task<()>>,
    /// Power Save Mode, as the window last knew it.
    pub saves_power: bool,
}

impl Workspace {
    /// Whether the key belonged to one of the windows.
    pub(super) fn comfort_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.comfort.encoding.is_some() {
            self.encoding_key(e, window, cx);
            return true;
        }
        if self.comfort.shot.is_some() {
            self.clean_shot_key(e, window, cx);
            return true;
        }
        false
    }

    pub(super) fn render_comfort(&self, window: &Window, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let encoding = self.render_encoding(cx).map(|e| fade_in("encoding-in", e, Enter::Dialog));
        let shot = self.render_clean_shot(window, cx).map(|e| fade_in("clean-shot-in", e, Enter::Dialog));
        encoding.into_iter().chain(shot).collect()
    }
}
