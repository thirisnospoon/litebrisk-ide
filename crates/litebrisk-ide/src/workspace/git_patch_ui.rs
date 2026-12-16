//! Git > Create Patch… and Apply Patch…. Create Patch takes the checked files of the Commit
//! window (else the selected one; from elsewhere every change) and saves them as one patch
//! (`git diff --binary`, unversioned files included) to a file or the clipboard. Apply Patch
//! applies a patch file or the clipboard's text, merging three-way where git can.

use super::problems_ui::Intent;
use super::{PopupItem, PopupKind, Target, Workspace};
use gpui::{ClipboardItem, Context, Window};
use std::path::PathBuf;

fn note(label: String) -> PopupItem {
    PopupItem { label, detail: String::new(), hint: String::new(), target: Target::Note }
}

impl Workspace {
    pub(super) fn open_create_patch(&mut self, window: &Window, cx: &mut Context<Self>) {
        let files = self.picked_changes(window, cx);
        if files.is_empty() {
            return self.show_toast("No local changes for a patch".into(), false, cx);
        }
        let branch = self.git(cx).and_then(|g| g.status.branch.clone()).unwrap_or_else(|| "changes".into());
        self.patch_files = files;
        self.open_popup(PopupKind::CreatePatch);
        if let Some(p) = self.popup.as_mut() {
            p.query = format!("{}.patch", branch.replace(['/', '\\'], "-"));
        }
        self.refresh_popup();
    }

    pub(super) fn open_apply_patch(&mut self) {
        self.open_popup(PopupKind::ApplyPatch);
        self.refresh_popup();
    }

    /// A path typed in the popup: relative to the project.
    fn patch_path(&self, q: &str) -> PathBuf {
        let p = PathBuf::from(q.trim());
        if p.is_absolute() {
            p
        } else {
            self.root.join(p)
        }
    }

    pub(super) fn create_patch_items(&self, q: &str) -> Vec<PopupItem> {
        let n = self.patch_files.len();
        let what = format!("{n} file{}", if n == 1 { "" } else { "s" });
        let mut v = Vec::new();
        if !q.trim().is_empty() {
            let exists = self.patch_path(q).exists();
            v.push(PopupItem {
                label: format!("Save the patch to {}", q.trim()),
                detail: if exists { format!("{what}; replaces the file") } else { what.clone() },
                hint: "Enter".into(),
                target: Target::Intention(Box::new(Intent::SavePatch(q.trim().to_string()))),
            });
        }
        v.push(PopupItem {
            label: "Copy the patch to the clipboard".into(),
            detail: what,
            hint: String::new(),
            target: Target::Intention(Box::new(Intent::SavePatch(String::new()))),
        });
        v
    }

    pub(super) fn apply_patch_items(&self, q: &str) -> Vec<PopupItem> {
        let mut v = Vec::new();
        if !q.trim().is_empty() {
            if self.patch_path(q).is_file() {
                v.push(PopupItem {
                    label: format!("Apply {}", q.trim()),
                    detail: "to the working tree".into(),
                    hint: "Enter".into(),
                    target: Target::Intention(Box::new(Intent::ApplyPatchFrom(Some(q.trim().to_string())))),
                });
            } else {
                v.push(note(format!("No file {}", q.trim())));
            }
        }
        v.push(PopupItem {
            label: "Apply the patch from the clipboard".into(),
            detail: "to the working tree".into(),
            hint: String::new(),
            target: Target::Intention(Box::new(Intent::ApplyPatchFrom(None))),
        });
        v
    }

    /// Writes the patch to `path` (relative to the project), or to the clipboard when empty.
    pub(super) fn save_patch(&mut self, path: String, cx: &mut Context<Self>) {
        let files = std::mem::take(&mut self.patch_files);
        self.save_all(cx);
        let target = (!path.is_empty()).then(|| self.patch_path(&path));
        let n = files.len();
        self.git_op_with(
            "Create Patch",
            move |r| {
                let patch = match r.patch_of(&files) {
                    Ok(p) => p,
                    Err(e) => return (Err(e), None),
                };
                match &target {
                    Some(t) => {
                        let res = t.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(t, &patch));
                        (res.map(|_| format!("Saved a patch of {n} file(s) to {path}")).map_err(|e| git::GitError(e.to_string())), None)
                    }
                    None => (Ok(format!("Copied a patch of {n} file(s)")), Some(patch)),
                }
            },
            |_, ok, patch, cx| {
                if let (true, Some(p)) = (ok, patch) {
                    cx.write_to_clipboard(ClipboardItem::new_string(p));
                }
            },
            cx,
        );
    }

    /// Applies a patch file (relative to the project) or the clipboard's text.
    pub(super) fn apply_patch_from(&mut self, path: Option<String>, _window: &mut Window, cx: &mut Context<Self>) {
        let text = match &path {
            Some(p) => match std::fs::read_to_string(self.patch_path(p)) {
                Ok(t) => t,
                Err(e) => return self.show_toast(format!("Could not read {p}: {e}"), true, cx),
            },
            None => cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default(),
        };
        if !text.contains("diff --git") && !text.contains("\n+++ ") {
            return self.show_toast("That is not a patch".into(), true, cx);
        }
        self.save_all(cx);
        self.git_op("Apply Patch", move |r| r.apply_patch(&text), |_, _| {}, cx);
    }
}
