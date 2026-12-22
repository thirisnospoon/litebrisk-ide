//! The button of a window on the system's taskbar: flashing it, the progress drawn on it and
//! the list of recent projects in its menu (the jump list).
//!
//! On Windows the button belongs to an AppUserModelID. Litebrisk IDE sets none, so Windows
//! derives it from the path of the executable, for the window and for a shortcut or a pinned
//! icon alike: they share one button and one list, and an installed copy and a portable one
//! each have their own. An ID of our own would have to be written into every shortcut users
//! already have, or their pinned icon and the running window would become two buttons.
//!
//! On Linux nothing here does anything: a window's urgency hint needs a connection to the
//! display server, which GPUI keeps to itself, and progress and recent folders have no common
//! interface among desktops.

use std::path::{Path, PathBuf};

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod sys;

/// Whether this system has any of it (Settings leaves the options out where it does not).
pub const SUPPORTED: bool = cfg!(windows);

/// A top-level window: its `HWND`.
pub type WindowId = isize;

/// What the button shows over its icon.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Progress {
    #[default]
    None,
    /// Something runs, and how much of it is left is not known.
    Busy,
    /// Green.
    Normal { done: u64, total: u64 },
    /// Red.
    Failed { done: u64, total: u64 },
}

/// A row of the recent list: opens `folder` in this executable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recent {
    pub title: String,
    pub folder: PathBuf,
}

/// Flashes the button until its window comes to the front.
pub fn flash(window: WindowId) {
    sys::flash(window)
}

/// Talks to the shell: not for the UI thread.
pub fn set_progress(window: WindowId, progress: Progress) -> Result<(), String> {
    sys::set_progress(window, progress)
}

/// Replaces the recent list, under the heading `category`; the system shows as many as it has
/// room for. Returns the folders the user removed from the list with the system's own menu
/// since the last call: they are left out, and the caller forgets them too. Not for the UI
/// thread.
pub fn set_recent(category: &str, recent: &[Recent]) -> Result<Vec<PathBuf>, String> {
    sys::set_recent(category, recent)
}

/// Takes the recent list away. Not for the UI thread.
pub fn clear_recent() -> Result<(), String> {
    sys::clear_recent()
}

/// Gives this process a button and a recent list of its own, before its first window opens:
/// smoke tests must not change those of a copy in use.
pub fn separate_app(id: &str) -> Result<(), String> {
    sys::separate_app(id)
}

/// Rows for `folders`: the folder's name, with its parent's where two have the same name.
pub fn recent_rows(folders: &[PathBuf]) -> Vec<Recent> {
    let name = |p: &Path| p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned());
    folders
        .iter()
        .map(|f| {
            let title = name(f);
            let twin = folders.iter().filter(|o| name(o).eq_ignore_ascii_case(&title)).count() > 1;
            let title = match f.parent().filter(|_| twin) {
                Some(p) => format!("{title} ({})", name(p)),
                None => title,
            };
            Recent { title, folder: f.clone() }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_with_the_same_name_show_the_parent() {
        let folders: Vec<PathBuf> = ["work/api", "home/API", "work/site"].iter().map(PathBuf::from).collect();
        let titles: Vec<String> = recent_rows(&folders).into_iter().map(|r| r.title).collect();
        assert_eq!(titles, ["api (work)", "API (home)", "site"]);
        assert!(recent_rows(&[]).is_empty());
    }
}
