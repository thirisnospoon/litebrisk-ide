//! View › Appearance › Distraction Free Mode, Zen Mode and Presentation Mode. Distraction Free
//! hides the tool windows, their stripes and the editor tabs, and centers the code at the
//! right margin's width without line numbers or gutter icons. Zen does the same, hides the
//! toolbar and the status bar too, and makes the window full screen. Presentation is Zen with
//! the large font of the settings. The same action (or another mode's) brings back the layout
//! and the font size from before; the mode is not kept across restarts, and nothing of it is
//! written to a file, so a crash in it leaves the next start as it was.

use super::{BottomTool, LeftTool, Workspace};
use gpui::{Context, Window};
use i18n::{tr, trf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Mode {
    DistractionFree,
    Zen,
    Presentation,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::DistractionFree => tr("Distraction Free Mode"),
            Mode::Zen => tr("Zen Mode"),
            Mode::Presentation => tr("Presentation Mode"),
        }
    }

    /// The window is full screen, and the toolbar and the status bar are hidden.
    fn whole_screen(self) -> bool {
        self != Mode::DistractionFree
    }
}

/// The mode, and the layout to bring back.
pub(super) struct Zen {
    pub mode: Mode,
    left: Option<LeftTool>,
    bottom: Option<BottomTool>,
    db_open: bool,
    plots_open: bool,
    /// The mode made the window full screen: leaving it ends that.
    fullscreen: bool,
}

impl Workspace {
    /// Enter `mode`, or leave it when it is on (from the other mode: switch to this one).
    pub(super) fn toggle_zen(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.zen.take();
        let same = was.as_ref().is_some_and(|z| z.mode == mode);
        let mut fullscreen = false;
        if let Some(z) = was {
            self.left = z.left;
            self.bottom = z.bottom;
            self.db.open = z.db_open;
            self.plots.open = z.plots_open;
            // Switching between two modes of the whole screen keeps it.
            fullscreen = z.fullscreen && window.is_fullscreen();
            if fullscreen && (same || !mode.whole_screen()) {
                window.toggle_fullscreen();
                fullscreen = false;
            }
        }
        if same {
            self.status = trf("Left {mode}", &[("mode", mode.name())]);
        } else {
            if mode.whole_screen() && !window.is_fullscreen() && !crate::smoke::active() {
                window.toggle_fullscreen();
                fullscreen = true;
            }
            self.zen = Some(Zen { mode, left: self.left, bottom: self.bottom, db_open: self.db.open, plots_open: self.plots.open, fullscreen });
            self.left = None;
            self.bottom = None;
            self.db.open = false;
            self.plots.open = false;
            self.status = trf("{mode}: run the same action again (View › Appearance, or Ctrl+Shift+A) to leave it", &[("mode", mode.name())]);
        }
        crate::editor::set_distraction_free(self.zen.is_some());
        settings::present(self.presenting());
        if !self.shortcuts_shown() {
            self.look.shortcuts = Default::default();
        }
        self.focus_editor(window, cx);
        window.refresh();
        cx.notify();
    }

    pub(super) fn leave_zen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mode) = self.zen.as_ref().map(|z| z.mode) {
            self.toggle_zen(mode, window, cx);
        }
    }

    /// Tool window stripes and editor tabs are hidden.
    pub(super) fn zen_on(&self) -> bool {
        self.zen.is_some()
    }

    /// The toolbar and the status bar are hidden too.
    pub(super) fn zen_bars_hidden(&self) -> bool {
        self.zen.as_ref().is_some_and(|z| z.mode.whole_screen())
    }

    pub(super) fn presenting(&self) -> bool {
        self.zen.as_ref().is_some_and(|z| z.mode == Mode::Presentation)
    }

    /// The menu label of a mode's action: Enter … / Exit ….
    pub(super) fn zen_label(&self, mode: Mode) -> String {
        let on = self.zen.as_ref().is_some_and(|z| z.mode == mode);
        match (mode, on) {
            (Mode::DistractionFree, false) => tr("Enter Distraction Free Mode"),
            (Mode::DistractionFree, true) => tr("Exit Distraction Free Mode"),
            (Mode::Zen, false) => tr("Enter Zen Mode"),
            (Mode::Zen, true) => tr("Exit Zen Mode"),
            (Mode::Presentation, false) => tr("Enter Presentation Mode"),
            (Mode::Presentation, true) => tr("Exit Presentation Mode"),
        }
        .to_string()
    }

    /// Smokes: the mode and what is hidden.
    #[cfg(feature = "smoke")]
    pub(super) fn zen_for_smoke(&self) -> String {
        format!(
            "mode={:?} left={} bottom={} stripes_hidden={} bars_hidden={}",
            self.zen.as_ref().map(|z| z.mode),
            self.left.is_some(),
            self.bottom.is_some(),
            self.zen_on(),
            self.zen_bars_hidden()
        )
    }
}
