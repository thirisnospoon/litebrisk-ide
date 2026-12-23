//! The light window: `litebrisk-ide file.txt`, or Open With, on a file no open window's project
//! holds. An editor and nothing else: no project tree, no index, no search for interpreters,
//! no Git, no language servers, and no file written beside the one opened. Its project is an
//! empty folder of the settings, so what the IDE keeps for a project stays there too. Files
//! opened the same way later become tabs of the same window. Open Folder as Project starts
//! the whole IDE on the folder around the file.

use super::Workspace;
use crate::theme::{ui_px, Theme};
use gpui::prelude::*;
use gpui::{div, px, Context, Window};
use i18n::{tr, trf};
use keymap::Action;
use std::path::{Path, PathBuf};

/// The light window's own empty folder.
pub fn light_root() -> PathBuf {
    platform::dirs::config_dir().join("light")
}

/// Actions about a project: there is none here. The rest works on the file alone.
pub(super) fn needs_project(a: Action) -> bool {
    use Action as A;
    let about_files = matches!(a, A::FindInFiles | A::ReplaceInFiles | A::GotoFile | A::GotoClass | A::GotoSymbol | A::SearchEverywhere | A::ProjectStructure | A::NewElement);
    about_files
        || matches!(
            a.info().group,
            "Active Editor" | "Analyze Code" | "Code Quality" | "Code Tours" | "Database" | "Deployment" | "Diagrams" | "Git" | "HTTP Client" | "Python Console"
                | "Python Environment" | "Python Packages" | "Refactor" | "Run" | "Run Window" | "Tasks & Contexts" | "Tool Windows"
        ) && !matches!(a, A::NewProject)
}

impl Workspace {
    /// What the light window says instead of doing `a`; false when it can be done.
    pub(super) fn light_refuses(&mut self, a: Action) -> bool {
        let no = self.light && needs_project(a);
        if no {
            self.status = trf("{action} needs a project: Open Folder as Project starts it", &[("action", tr(a.info().title))]);
        }
        no
    }

    /// The folder that becomes the project for the file in front, and the file.
    fn folder_for(&self, cx: &gpui::App) -> Option<(PathBuf, PathBuf)> {
        let file = self.active_path(cx).filter(|p| !super::notes_ui::is_note(p))?.to_path_buf();
        Some((platform::instance::project_root_of(&file), file))
    }

    pub(super) fn open_folder_as_project(&mut self, cx: &mut Context<Self>) {
        let Some((_, file)) = self.folder_for(cx).filter(|_| self.light) else {
            self.status = tr("Open a file of the folder first").into();
            return;
        };
        self.open_project_with(&file, self.tabs.len() > 1, cx);
    }

    /// The title bar's button, with the folder's name.
    pub(super) fn light_button(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (root, _) = self.folder_for(cx).filter(|_| self.light)?;
        let name = root.file_name().map_or_else(|| root.display().to_string(), |n| n.to_string_lossy().into_owned());
        Some(
            div()
                .id("tb-as-project")
                .h(ui_px(28.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(5.))
                .cursor_pointer()
                .hover(|s| s.bg(Theme::hover_row()))
                .active(|s| s.bg(Theme::press()))
                .child(crate::icons::ui_icon("folder", 14., Theme::text_muted()))
                .child(trf("Open {folder} as Project", &[("folder", &name)]))
                .on_click(cx.listener(|this, _, _, cx| this.open_folder_as_project(cx))),
        )
    }

    /// Paths a later start handed over (`platform::instance`).
    pub fn open_handed(&mut self, p: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if p.is_file() {
            self.open_file(p, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_works_without_a_project() {
        for a in [Action::Undo, Action::Find, Action::SaveAll, Action::OpenFile, Action::OpenProject, Action::NewUntitled, Action::Settings, Action::FileEncoding, Action::FindAction] {
            assert!(!needs_project(a), "{a:?}");
        }
        for a in [Action::Run, Action::ToggleProjectWindow, Action::ToggleTerminalWindow, Action::GotoFile, Action::FindInFiles] {
            assert!(needs_project(a), "{a:?}");
        }
    }
}
