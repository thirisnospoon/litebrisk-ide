//! Files dragged in from the system's file manager: a folder row of the Project view takes them
//! into that folder, a file row into its folder, anywhere else in the window into the project
//! root. A confirmation lists what comes in and where; names that already exist there are
//! replaced or skipped, as picked. Copying runs in the background.

use super::{PopupItem, Target, Workspace};
use gpui::{Context, Window};
use i18n::{tr, trf};
use std::path::{Path, PathBuf};

/// A drop waiting for its confirmation.
pub(super) struct Import {
    pub(super) from: Vec<PathBuf>,
    pub(super) to: PathBuf,
    /// A data file dropped into a Python file: the code that reads it.
    pub(super) code: Option<super::drop_code_ui::DataCode>,
}

impl Import {
    /// Sources whose name is already taken in the destination (dropping a file on its own
    /// folder included: that one is always skipped).
    fn existing(&self) -> Vec<&Path> {
        self.from.iter().filter(|p| p.file_name().is_some_and(|n| self.to.join(n).exists())).map(PathBuf::as_path).collect()
    }

    /// Why it cannot be done at all: a folder dropped into itself.
    fn problem(&self) -> Option<String> {
        let inside = self.from.iter().find(|p| p.is_dir() && self.to.starts_with(p))?;
        Some(trf("Cannot copy '{name}' into itself", &[("name", &file_name(inside))]))
    }
}

pub(super) fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

/// A few names, then "…".
fn names(paths: &[&Path]) -> String {
    const SHOWN: usize = 4;
    let mut s = paths.iter().take(SHOWN).map(|p| file_name(p)).collect::<Vec<_>>().join(", ");
    if paths.len() > SHOWN {
        s.push_str(", …");
    }
    s
}

/// Copies the sources into `to`. Taken names are replaced (`replace`) or skipped; a source that
/// is its own destination is always skipped. Returns what was copied, or the first error.
pub(super) fn copy_in(from: &[PathBuf], to: &Path, replace: bool) -> Result<Vec<PathBuf>, String> {
    let mut copied = Vec::new();
    for src in from {
        let Some(name) = src.file_name() else { continue };
        let dst = to.join(name);
        if dst == *src || (dst.exists() && !replace) {
            continue;
        }
        if dst.exists() && dst.is_dir() != src.is_dir() {
            return Err(trf("'{name}' is a file on one side and a folder on the other", &[("name", &file_name(src))]));
        }
        super::files_ui::copy_recursive(src, &dst).map_err(|e| format!("{}: {e}", file_name(src)))?;
        copied.push(dst);
    }
    Ok(copied)
}

impl Workspace {
    /// Files dropped on the window: ask before copying them into `to`.
    pub(super) fn drop_files(&mut self, paths: &[PathBuf], to: PathBuf, cx: &mut Context<Self>) {
        if paths.is_empty() || !to.is_dir() {
            return;
        }
        self.ask_import_of(paths.to_vec(), to, cx);
    }

    /// The destination as the Project view shows it.
    fn import_place(&self, to: &Path) -> String {
        if *to == self.root {
            file_name(to)
        } else {
            self.rel(to)
        }
    }

    pub(super) fn import_items(&self) -> Vec<PopupItem> {
        let mut items = self.data_code_items();
        let copy = self.copy_items();
        if items.is_empty() {
            return copy;
        }
        // Enter belongs to the first row.
        let answered = items.iter().any(|i| !i.hint.is_empty());
        items.extend(copy.into_iter().map(|i| if answered { PopupItem { hint: String::new(), ..i } } else { i }));
        items
    }

    fn copy_items(&self) -> Vec<PopupItem> {
        let Some(im) = &self.import else { return Vec::new() };
        let cancel = PopupItem { label: tr("Cancel").into(), detail: String::new(), hint: String::new(), target: Target::Cancel };
        if let Some(problem) = im.problem() {
            return vec![PopupItem { label: problem, detail: String::new(), hint: String::new(), target: Target::Note }, cancel];
        }
        let place = self.import_place(&im.to);
        let all: Vec<&Path> = im.from.iter().map(PathBuf::as_path).collect();
        let label = match all.as_slice() {
            [one] => trf("Copy '{name}' to {place}", &[("name", &file_name(one)), ("place", &place)]),
            _ => trf("Copy {count} items to {place}", &[("count", &all.len().to_string()), ("place", &place)]),
        };
        let existing = im.existing();
        if existing.is_empty() {
            return vec![PopupItem { label, detail: names(&all), hint: "Enter".into(), target: Target::Import(false) }, cancel];
        }
        let new: Vec<&Path> = all.iter().copied().filter(|p| !existing.contains(p)).collect();
        // Skipping, the harmless answer, comes first and takes Enter when there is anything new.
        let mut items = vec![PopupItem { label, detail: names(&all), hint: String::new(), target: Target::Heading }];
        if !new.is_empty() {
            items.push(PopupItem {
                label: trf("Skip existing, copy the rest ({count})", &[("count", &new.len().to_string())]),
                detail: names(&new),
                hint: "Enter".into(),
                target: Target::Import(false),
            });
        }
        items.push(PopupItem {
            label: trf("Replace existing ({count})", &[("count", &existing.len().to_string())]),
            detail: names(&existing),
            hint: if new.is_empty() { "Enter".into() } else { String::new() },
            target: Target::Import(true),
        });
        items.push(cancel);
        items
    }

    /// The confirmation's answer: copy in the background, then show the result in the tree.
    pub(super) fn run_import(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Import { from, to, .. }) = self.import.take() else { return };
        self.save_all(cx);
        self.status = tr("Copying…").into();
        cx.notify();
        let job = {
            let to = to.clone();
            cx.background_executor().spawn(async move { copy_in(&from, &to, replace) })
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |this, window, cx| this.import_done(&to, result, window, cx));
        })
        .detach();
    }

    pub(super) fn import_done(&mut self, to: &Path, result: Result<Vec<PathBuf>, String>, window: &mut Window, cx: &mut Context<Self>) {
        self.reload_tree_near(to);
        let place = self.import_place(to);
        match result {
            Ok(copied) => {
                if let Some(first) = copied.first() {
                    self.select_in_tree(first);
                }
                self.status = trf("Copied {count} to {place}", &[("count", &copied.len().to_string()), ("place", &place)]);
            }
            Err(e) => self.status = trf("Copy failed: {error}", &[("error", &e)]),
        }
        self.reindex_files(cx);
        self.refresh_git(cx);
        window.focus(&self.tree_focus);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_replaces_and_skips() {
        let base = std::env::temp_dir().join(format!("litebrisk-import-{}", std::process::id()));
        let (outside, project) = (base.join("outside"), base.join("project"));
        std::fs::create_dir_all(outside.join("conf")).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(outside.join("a.toml"), "new").unwrap();
        std::fs::write(outside.join("conf/b.ini"), "b").unwrap();
        std::fs::write(project.join("a.toml"), "old").unwrap();
        let from = vec![outside.join("a.toml"), outside.join("conf")];

        let im = Import { from: from.clone(), to: project.clone(), code: None };
        assert_eq!(im.existing(), vec![outside.join("a.toml").as_path()]);
        assert!(im.problem().is_none());

        assert_eq!(copy_in(&from, &project, false).unwrap(), vec![project.join("conf")]);
        assert_eq!(std::fs::read_to_string(project.join("a.toml")).unwrap(), "old");
        assert_eq!(std::fs::read_to_string(project.join("conf/b.ini")).unwrap(), "b");

        copy_in(&from, &project, true).unwrap();
        assert_eq!(std::fs::read_to_string(project.join("a.toml")).unwrap(), "new");

        // A file dropped on its own folder stays as it is, even with "replace".
        assert!(copy_in(&[project.join("a.toml")], &project, true).unwrap().is_empty());
        assert_eq!(std::fs::read_to_string(project.join("a.toml")).unwrap(), "new");

        // A folder cannot go into itself.
        assert!(Import { from: vec![project.clone()], to: project.join("conf"), code: None }.problem().is_some());
        let _ = std::fs::remove_dir_all(&base);
    }
}
