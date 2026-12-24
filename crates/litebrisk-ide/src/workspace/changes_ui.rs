//! Changes to several files at once, shown before anything is written: the list of files with
//! a tick each and the chosen one as a diff. All of them are made or none: a file that is not
//! as it was when the changes were worked out stops them. One Undo in a balloon takes them
//! back the same way.

use super::git_merge_ui::dialog_frame;
use super::refactor_ui::plural;
use super::Workspace;
use crate::diff_view::DiffView;
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit::{self, OneLine as _};
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Entity, KeyDownEvent, Window};
use i18n::{mark, tr, trf};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// A file before and after, with '\n' line ends; None: there is no such file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Change {
    pub path: PathBuf,
    pub before: Option<String>,
    pub after: Option<String>,
}

impl Change {
    fn back(self) -> Change {
        Change { path: self.path, before: self.after, after: self.before }
    }
}

/// Runs when the changes are made.
pub(super) type Made = Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

pub(super) struct Preview {
    title: String,
    files: Vec<(Change, bool)>,
    selected: usize,
    diff: Entity<DiffView>,
    notes: Vec<String>,
    made: Option<Made>,
    error: Option<String>,
    working: bool,
}

/// What the balloon's Undo takes back.
pub(super) struct Done {
    changes: Vec<Change>,
    text: String,
}

#[derive(Default)]
pub(super) struct Changes {
    preview: Option<Preview>,
    done: Option<Done>,
}

impl Changes {
    pub(super) fn offers_undo(&self) -> bool {
        self.done.is_some()
    }

    #[cfg(feature = "smoke")]
    pub(super) fn smoke_state(&self, root: &Path) -> Option<(Vec<String>, Vec<String>, Option<String>)> {
        let p = self.preview.as_ref()?;
        let files = p.files.iter().map(|(c, on)| format!("{}{}{}", if *on { "" } else { "-" }, if c.before.is_none() { "+" } else { "" }, run::relativize(root, &c.path))).collect();
        Some((files, p.notes.clone(), p.error.clone()))
    }
}

/// The text on disk, None when there is no file. Err: it is not one to change.
fn on_disk(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn put(c: &Change, crlf: bool) -> Result<(), String> {
    let done = match &c.after {
        Some(t) => {
            let text = if crlf { t.replace('\n', "\r\n") } else { t.clone() };
            c.path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| crate::editor::write_atomic(&c.path, text.as_bytes()))
        }
        None => std::fs::remove_file(&c.path),
    };
    done.map_err(|e| format!("{}: {e}", c.path.display()))
}

/// Makes the changes on disk, all or none.
fn write(changes: &[Change]) -> Result<(), String> {
    let mut crlf = Vec::new();
    for c in changes {
        let now = on_disk(&c.path)?;
        if now.as_ref().map(|t| t.replace("\r\n", "\n")) != c.before {
            return Err(trf("{file} changed meanwhile; nothing was written", &[("file", &c.path.display().to_string())]));
        }
        crlf.push(now.is_some_and(|t| t.contains("\r\n")));
    }
    for (i, c) in changes.iter().enumerate() {
        if let Some(t) = &c.before {
            history::record(&c.path, t, if c.after.is_some() { history::Label::BeforeRefactor } else { history::Label::Deleted });
        }
        if let Err(e) = put(c, crlf[i]) {
            for (c, crlf) in changes[..i].iter().zip(&crlf).rev() {
                // What cannot be put back is in Local History; the first error is the one to tell.
                let _ = put(&c.clone().back(), *crlf);
            }
            return Err(e);
        }
    }
    Ok(())
}

fn diff_of(c: &Change, cx: &mut Context<Workspace>) -> Entity<DiffView> {
    let name = c.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let left = if c.before.is_some() { tr("Now") } else { tr("No such file yet") };
    let (before, after) = (c.before.clone().unwrap_or_default(), c.after.clone().unwrap_or_default());
    cx.new(|cx| DiffView::new(name, Some(c.path.clone()), left.into(), &before, tr("After").into(), &after, cx))
}

impl Workspace {
    /// Shows the changes; `made` runs once they are written.
    pub(super) fn preview_changes(&mut self, title: String, files: Vec<Change>, notes: Vec<String>, made: Option<Made>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(first) = files.first() else { return };
        let diff = diff_of(first, cx);
        // Keys go to no editor while it is open.
        window.focus(&gpui::Focusable::focus_handle(diff.read(cx), cx));
        self.changes.preview = Some(Preview { title, files: files.into_iter().map(|c| (c, true)).collect(), selected: 0, diff, notes, made, error: None, working: false });
        cx.notify();
    }

    fn changes_select(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.changes.preview.as_ref().and_then(|p| p.files.get(i)).map(|(c, _)| c.clone()) else { return };
        let diff = diff_of(&c, cx);
        window.focus(&gpui::Focusable::focus_handle(diff.read(cx), cx));
        if let Some(p) = &mut self.changes.preview {
            (p.selected, p.diff) = (i, diff);
        }
        cx.notify();
    }

    fn changes_tick(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some((_, on)) = self.changes.preview.as_mut().and_then(|p| p.files.get_mut(i)) {
            *on = !*on;
        }
        cx.notify();
    }

    fn close_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.changes.preview = None;
        self.focus_editor(window, cx);
        cx.notify();
    }

    fn open_editor_of(&self, path: &Path, cx: &gpui::App) -> Option<Entity<Editor>> {
        self.editors().find(|e| e.read(cx).path.as_deref() == Some(path)).cloned()
    }

    /// Makes the changes: open files in their editors, the rest on disk in the background.
    /// `done` hears how it went.
    fn write_changes(&mut self, changes: Vec<Change>, done: impl FnOnce(&mut Self, Result<(), String>, &mut Window, &mut Context<Self>) + 'static, window: &mut Window, cx: &mut Context<Self>) {
        // A file that goes away goes on disk; its editor closes after that.
        let (open, closed): (Vec<Change>, Vec<Change>) = changes.into_iter().partition(|c| c.after.is_some() && self.open_editor_of(&c.path, cx).is_some());
        let as_before = |this: &Self, cx: &gpui::App| {
            let other = open.iter().chain(closed.iter().filter(|c| c.after.is_none())).find(|c| this.open_editor_of(&c.path, cx).is_some_and(|e| Some(e.read(cx).text_string()) != c.before));
            other.map(|c| trf("{file} changed meanwhile; nothing was written", &[("file", &c.path.display().to_string())]))
        };
        if let Some(e) = as_before(self, cx) {
            return done(self, Err(e), window, cx);
        }
        let write_closed = closed.clone();
        let task = cx.background_executor().spawn(async move { write(&write_closed) });
        cx.spawn_in(window, async move |this, cx| {
            let written = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if written.is_ok() {
                    for c in &open {
                        let (Some(ed), Some(text)) = (this.open_editor_of(&c.path, cx), &c.after) else { continue };
                        history::record(&c.path, c.before.as_deref().unwrap_or_default(), history::Label::BeforeRefactor);
                        ed.update(cx, |e, cx| e.replace_all_text(text, cx));
                    }
                    for c in closed.iter().filter(|c| c.after.is_none()) {
                        this.close_tabs_under(&c.path, window, cx);
                    }
                    let paths: Vec<PathBuf> = closed.iter().map(|c| c.path.clone()).collect();
                    this.files_changed_on_disk(&paths, cx);
                    if this.web.index.is_some() {
                        this.web.stale = true;
                        this.scan_web(None, cx);
                    }
                }
                done(this, written, window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn apply_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.changes.preview.as_mut().filter(|p| !p.working) else { return };
        let chosen: Vec<Change> = p.files.iter().filter(|(_, on)| *on).map(|(c, _)| c.clone()).collect();
        if chosen.is_empty() {
            return;
        }
        (p.working, p.error) = (true, None);
        let kept = chosen.clone();
        let done = move |this: &mut Self, res: Result<(), String>, window: &mut Window, cx: &mut Context<Self>| {
            if let Err(e) = res {
                match this.changes.preview.as_mut() {
                    Some(p) => (p.working, p.error) = (false, Some(e)),
                    None => this.show_toast(e, true, cx),
                }
                return;
            }
            let made = this.changes.preview.take().and_then(|p| p.made);
            this.focus_editor(window, cx);
            this.changes.done = Some(Done { text: told(&kept), changes: kept });
            if let Some(made) = made {
                made(this, window, cx);
            }
        };
        self.write_changes(chosen, done, window, cx);
        cx.notify();
    }

    pub(super) fn undo_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.changes.done.take() else { return };
        let back: Vec<Change> = d.changes.into_iter().rev().map(Change::back).collect();
        let n = back.len();
        let done = move |this: &mut Self, res: Result<(), String>, _: &mut Window, cx: &mut Context<Self>| match res {
            Ok(()) => this.show_toast(plural(n, mark("{n} file is as it was"), mark("{n} files are as they were")), false, cx),
            Err(e) => this.show_toast(e, true, cx),
        };
        self.write_changes(back, done, window, cx);
        cx.notify();
    }

    pub(super) fn changes_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(p) = &self.changes.preview else { return false };
        let (n, at) = (p.files.len(), p.selected);
        match e.keystroke.key.as_str() {
            "escape" => self.close_changes(window, cx),
            "enter" => self.apply_changes(window, cx),
            "up" => self.changes_select(at.saturating_sub(1), window, cx),
            "down" => self.changes_select((at + 1).min(n - 1), window, cx),
            "space" => self.changes_tick(at, cx),
            _ => {}
        }
        // Nothing else is typed into while it is open.
        true
    }

    pub(super) fn render_changes(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.changes.preview.as_ref()?;
        let chosen = p.files.iter().filter(|(_, on)| *on).count();
        let row = |i: usize, c: &Change, on: bool, cx: &mut Context<Self>| {
            let rel = self.rel(&c.path);
            let (dir, name) = rel.rsplit_once('/').map_or((String::new(), rel.clone()), |(d, n)| (d.to_string(), n.to_string()));
            let (state, color) = if c.before.is_none() { (tr("new"), Theme::file_added()) } else { (tr("changed"), Theme::file_modified()) };
            div()
                .id(("change-row", i))
                .px(px(8.))
                .py(px(4.))
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .when(p.selected == i, |d| d.bg(Theme::selection_row()))
                .when(p.selected != i, |d| d.hover(|s| s.bg(Theme::hover_row())))
                .on_click(cx.listener(move |this, _, w, cx| this.changes_select(i, w, cx)))
                .child(ui_kit::checkbox(("change-tick", i), on, false, "", "").on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.changes_tick(i, cx);
                })))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().flex().gap(px(8.)).child(div().min_w_0().truncate().child(name)).child(div().flex_none().text_size(ui_px(11.5)).text_color(color).child(state)))
                        .when(!dir.is_empty(), |d| d.child(div().truncate().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(dir))),
                )
        };
        let rows: Vec<_> = p.files.iter().enumerate().map(|(i, (c, on))| row(i, c, *on, cx)).collect();
        let hint = match &p.error {
            Some(e) => (e.clone(), Theme::error()),
            None if p.working => (tr("Writing…").to_string(), Theme::text_muted()),
            None => (tr("Nothing is written yet · Space tick · ↑↓ file · Enter apply · Esc cancel").to_string(), Theme::text_dim()),
        };
        let ready = chosen > 0 && !p.working;
        let body = dialog_frame("changes-dialog", 980., &p.title)
            .child(
                div()
                    .h(ui_px(420.))
                    .min_h(ui_px(120.))
                    .flex()
                    .border_1()
                    .border_color(Theme::divider())
                    .rounded(px(ui_kit::RADIUS))
                    .overflow_hidden()
                    .child(div().id("change-files").flex_none().w(ui_px(250.)).h_full().overflow_y_scroll().border_r_1().border_color(Theme::divider()).children(rows))
                    .child(div().flex_1().min_w_0().h_full().child(p.diff.clone())),
            )
            .when(!p.notes.is_empty(), |d| {
                let notes = p.notes.iter().map(|n| div().flex().gap(px(6.)).child(div().flex_none().child("·")).child(div().flex_1().min_w_0().child(n.clone())));
                d.child(div().id("change-notes").flex_none().mt(px(8.)).max_h(ui_px(84.)).overflow_y_scroll().text_size(ui_px(12.)).text_color(Theme::text_muted()).children(notes))
            })
            .child(
                div()
                    .flex_none()
                    .pt(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().one_line().overflow_hidden().text_size(ui_px(11.5)).text_color(hint.1).child(hint.0))
                    .child(ui_kit::button("changes-cancel", tr("Cancel"), true, false).on_click(cx.listener(|this, _, w, cx| this.close_changes(w, cx))))
                    .child(ui_kit::button("changes-apply", tr("Apply"), ready, true).when(ready, |b| b.on_click(cx.listener(|this, _, w, cx| this.apply_changes(w, cx))))),
            );
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(24.)).occlude().child(body).into_any_element())
    }

    pub(super) fn render_changes_balloon(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.changes.done.as_ref()?;
        Some(
            div()
                .id("changes-balloon")
                .occlude()
                .absolute()
                .bottom(ui_px(28.) + px(60.))
                .right(super::toast_right())
                .max_w(ui_px(420.))
                .p(px(12.))
                .flex()
                .items_center()
                .gap(px(10.))
                .bg(Theme::panel())
                .border_1()
                .border_color(Theme::divider())
                .rounded(px(8.))
                .map(ui_kit::floating)
                .text_size(ui_px(13.))
                .text_color(Theme::text())
                .child(div().flex_1().min_w_0().child(d.text.clone()))
                .child(ui_kit::button("changes-undo", tr("Undo"), true, false).on_click(cx.listener(|this, _, w, cx| this.undo_changes(w, cx))))
                .child(ui_kit::header_action("changes-keep").child(crate::icons::ui_icon("x", 13., Theme::text_muted())).on_click(cx.listener(|this, _, _, cx| {
                    this.changes.done = None;
                    cx.notify();
                })))
                .into_any_element(),
        )
    }
}

/// "Created 3 files, changed 1".
fn told(changes: &[Change]) -> String {
    let new = changes.iter().filter(|c| c.before.is_none()).count();
    let old = changes.len() - new;
    let created = plural(new, mark("Created {n} file"), mark("Created {n} files"));
    let changed = plural(old, mark("Changed {n} file"), mark("Changed {n} files"));
    match (new, old) {
        (_, 0) => created,
        (0, _) => changed,
        _ => format!("{created}. {changed}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_files_or_none() {
        let root = std::env::temp_dir().join(format!("litebrisk-changes-{}", std::process::id())).join("проєкт a");
        std::fs::create_dir_all(&root).unwrap();
        let (a, b, c) = (root.join("a.py"), root.join("new/b.py"), root.join("c.py"));
        std::fs::write(&a, "x = 1\r\ny = 2\r\n").unwrap();
        std::fs::write(&c, "changed\n").unwrap();
        let change = |p: &PathBuf, before: Option<&str>, after: Option<&str>| Change { path: p.clone(), before: before.map(str::to_string), after: after.map(str::to_string) };
        let two = vec![change(&a, Some("x = 1\ny = 2\n"), Some("x = 3\ny = 2\n")), change(&b, None, Some("b\n"))];

        let mut stale = two.clone();
        stale.push(change(&c, Some("old\n"), Some("new\n")));
        assert!(write(&stale).unwrap_err().contains("c.py"));
        assert!(std::fs::read_to_string(&a).unwrap() == "x = 1\r\ny = 2\r\n" && !b.exists());

        // A folder in the place of the last file: the first ones are put back.
        let blocked = root.join("c.py/inside.py");
        let mut bad = two.clone();
        bad.push(change(&blocked, None, Some("z")));
        assert!(write(&bad).is_err());
        assert!(std::fs::read_to_string(&a).unwrap() == "x = 1\r\ny = 2\r\n" && !b.exists());

        write(&two).unwrap();
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "x = 3\r\ny = 2\r\n");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "b\n");
        assert_eq!(told(&two), "Created 1 file. Changed 1 file");
        let back: Vec<Change> = two.into_iter().rev().map(Change::back).collect();
        write(&back).unwrap();
        assert!(std::fs::read_to_string(&a).unwrap() == "x = 1\r\ny = 2\r\n" && !b.exists());
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }
}
