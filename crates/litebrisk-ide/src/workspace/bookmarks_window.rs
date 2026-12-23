//! The Bookmarks tool window: the project's bookmarks with their descriptions, a search in
//! them, the whole text of the selected one and its editing; the ones whose line was not found
//! any more; export as Markdown. The bookmarks themselves are in `bookmarks_ui.rs`.

use super::bookmarks_ui::Stored;
use super::Workspace;
use crate::editor::Editor;
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit::{self, OneLine};
use gpui::prelude::*;
use gpui::{div, px, uniform_list, AnyElement, Context, Entity, FocusHandle, Focusable, KeyDownEvent, ScrollStrategy, UniformListScrollHandle, Window};
use i18n::{tr, trf};
use std::fmt::Write;
use std::path::Path;
use std::rc::Rc;

pub(super) struct BookmarksWindow {
    pub focus: FocusHandle,
    query: Option<Entity<Editor>>,
    selected: Option<u64>,
    /// The bookmark whose description is being written.
    edit: Option<(u64, Entity<Editor>)>,
    scroll: UniformListScrollHandle,
}

impl BookmarksWindow {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        BookmarksWindow { focus: cx.focus_handle(), query: None, selected: None, edit: None, scroll: UniformListScrollHandle::new() }
    }

    pub fn fields(&self) -> impl Iterator<Item = Entity<Editor>> {
        self.query.iter().chain(self.edit.iter().map(|e| &e.1)).cloned().collect::<Vec<_>>().into_iter()
    }

    #[cfg(feature = "smoke")]
    pub fn edited(&self) -> Option<Entity<Editor>> {
        self.edit.as_ref().map(|e| e.1.clone())
    }
}

enum Row {
    /// The heading over the lost ones.
    Lost(usize),
    Mark(Stored),
}

fn is_focused(e: &Entity<Editor>, window: &Window, cx: &gpui::App) -> bool {
    e.read(cx).focus_handle(cx).is_focused(window)
}

/// The first line of a description that says something.
fn title(note: &str) -> &str {
    note.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default()
}

fn matches(b: &Stored, rel: &str, query: &str) -> bool {
    let place = format!("{rel}:{}", b.at.line + 1).to_lowercase();
    query.split_whitespace().all(|w| place.contains(w) || b.at.mark.note.to_lowercase().contains(w) || b.code().to_lowercase().contains(w))
}

/// The bookmarks as a Markdown page: by file, the lost ones last.
fn to_markdown(project: &str, root: &Path, all: &[Stored]) -> String {
    let code = |s: &str| if s.contains('`') { format!("`` {s} ``") } else { format!("`{s}`") };
    let mut out = format!("# {}\n", trf("Bookmarks of {project}", &[("project", project)]));
    let write = |out: &mut String, b: &Stored, place: String| {
        let _ = write!(out, "- {place}");
        if !b.code().is_empty() {
            let _ = write!(out, " {}", code(b.code()));
        }
        out.push('\n');
        for l in b.at.mark.note.trim_end().lines() {
            // Two spaces keep a line of the description one, and in the list's item.
            let _ = writeln!(out, "{}", if l.trim().is_empty() { String::new() } else { format!("  {}  ", l.trim_end()) });
        }
    };
    let mut file = None;
    for b in all.iter().filter(|b| !b.at.lost) {
        if file != Some(&b.path) {
            file = Some(&b.path);
            let _ = write!(out, "\n## {}\n\n", b.rel(root));
        }
        write(&mut out, b, trf("Line {line}", &[("line", &(b.at.line + 1).to_string())]));
    }
    if all.iter().any(|b| b.at.lost) {
        let _ = write!(out, "\n## {}\n\n", tr("Not Found Any More"));
        for b in all.iter().filter(|b| b.at.lost) {
            write(&mut out, b, format!("{}:{}", b.rel(root), b.at.line + 1));
        }
    }
    out
}

impl Workspace {
    fn bookmark_rows(&self, cx: &gpui::App) -> Vec<Row> {
        let query = self.marks_window.query.as_ref().map(|q| q.read(cx).text_string().to_lowercase()).unwrap_or_default();
        let shown = self.all_bookmarks(cx).into_iter().filter(|b| query.trim().is_empty() || matches(b, &b.rel(&self.root), &query));
        let (lost, here): (Vec<_>, Vec<_>) = shown.partition(|b| b.at.lost);
        let mut rows: Vec<Row> = here.into_iter().map(Row::Mark).collect();
        if !lost.is_empty() {
            rows.push(Row::Lost(lost.len()));
            rows.extend(lost.into_iter().map(Row::Mark));
        }
        rows
    }

    /// The window was opened: closed files are looked through, and it takes the keys.
    pub(super) fn bookmarks_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.marks_window.focus);
        self.check_bookmarks(cx);
    }

    /// Opens the window with the description of the bookmark `id` to be written.
    pub(super) fn edit_bookmark(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(b) = self.all_bookmarks(cx).into_iter().find(|b| b.at.mark.id == id) else { return };
        // A description that is being written is kept, not thrown away for another.
        self.save_description(cx);
        self.left = Some(super::LeftTool::Bookmarks);
        let field = cx.new(|cx| Editor::text_area(&b.at.mark.note, cx));
        window.focus(&field.read(cx).focus_handle(cx));
        self.marks_window.selected = Some(id);
        self.marks_window.edit = Some((id, field));
        cx.notify();
    }

    fn save_description(&mut self, cx: &mut Context<Self>) {
        let Some((id, field)) = self.marks_window.edit.take() else { return };
        let note = field.read(cx).text_string().trim_end().to_string();
        self.describe_bookmark(id, &note, cx);
    }

    fn end_edit(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        if save {
            self.save_description(cx);
        }
        self.marks_window.edit = None;
        window.focus(&self.marks_window.focus);
        cx.notify();
    }

    /// Edit Bookmark Description: of the caret's line, which gets a bookmark when it has none.
    pub(super) fn describe_caret_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.focused_editor(window, cx).filter(|e| e.read(cx).path.is_some()).or_else(|| self.active_editor().cloned()) else { return };
        if ed.read(cx).path.is_none() {
            return;
        }
        let id = ed.update(cx, |e, cx| {
            let line = e.caret_line_col().0;
            cx.notify();
            e.bookmark_at(line).id
        });
        self.persist_bookmarks(cx);
        self.edit_bookmark(id, window, cx);
    }

    pub(super) fn bookmarks_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.left != Some(super::LeftTool::Bookmarks) {
            return false;
        }
        let (k, m) = (e.keystroke.key.as_str(), &e.keystroke.modifiers);
        let plain = !m.control && !m.alt && !m.shift && !m.platform;
        if self.marks_window.edit.as_ref().is_some_and(|f| is_focused(&f.1, window, cx)) {
            match k {
                "enter" if m.control => self.end_edit(true, window, cx),
                "escape" if plain => self.end_edit(false, window, cx),
                _ => return false,
            }
            return true;
        }
        let searching = self.marks_window.query.as_ref().is_some_and(|q| is_focused(q, window, cx));
        if !searching && !self.marks_window.focus.is_focused(window) {
            return false;
        }
        match k {
            "f" if m.control && !m.alt && !m.shift => self.search_bookmarks(window, cx),
            "escape" if plain && searching => {
                self.marks_window.query = None;
                window.focus(&self.marks_window.focus);
            }
            "escape" if plain => self.focus_editor(window, cx),
            "up" | "down" if plain => {
                let rows = self.bookmark_rows(cx);
                let ids: Vec<(usize, u64)> = rows.iter().enumerate().filter_map(|(i, r)| if let Row::Mark(b) = r { Some((i, b.at.mark.id)) } else { None }).collect();
                let now = ids.iter().position(|(_, id)| Some(*id) == self.marks_window.selected);
                let next = match (now, k) {
                    (None, _) => 0,
                    (Some(i), "up") => i.saturating_sub(1),
                    (Some(i), _) => (i + 1).min(ids.len().saturating_sub(1)),
                };
                if let Some((row, id)) = ids.get(next) {
                    self.marks_window.selected = Some(*id);
                    self.marks_window.scroll.scroll_to_item(*row, ScrollStrategy::Center);
                }
            }
            _ => {
                let Some(id) = self.marks_window.selected.filter(|_| plain) else { return false };
                match k {
                    "enter" => self.open_bookmark(id, window, cx),
                    "f2" => self.edit_bookmark(id, window, cx),
                    "delete" if !searching => self.remove_bookmark(id, cx),
                    _ => return false,
                }
            }
        }
        cx.notify();
        true
    }

    fn search_bookmarks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let q = match &self.marks_window.query {
            Some(q) => q.clone(),
            None => {
                let q = super::hub::field("", cx);
                cx.observe(&q, |_, _, cx| cx.notify()).detach();
                self.marks_window.query.insert(q).clone()
            }
        };
        window.focus(&q.read(cx).focus_handle(cx));
    }

    /// Export Bookmarks to Markdown: a file where the user says.
    pub(super) fn export_bookmarks(&mut self, cx: &mut Context<Self>) {
        let all = self.all_bookmarks(cx);
        if all.is_empty() {
            self.show_toast(tr("There are no bookmarks").into(), false, cx);
            return;
        }
        let text = to_markdown(&self.project_name(), &self.root, &all);
        let rx = cx.prompt_for_new_path(&self.root, Some("bookmarks.md"));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let to = path.clone();
            let res = cx.background_executor().spawn(async move { platform::fs::write_atomic(&to, text.as_bytes()) }).await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(()) => this.show_toast(trf("Saved {file}", &[("file", &path.display().to_string())]), false, cx),
                Err(e) => this.show_toast(format!("{}: {e}", path.display()), true, cx),
            });
        })
        .detach();
    }

    fn bookmark_row(&self, i: usize, b: &Stored, cx: &mut Context<Self>) -> AnyElement {
        let id = b.at.mark.id;
        let on = self.marks_window.selected == Some(id);
        let note = title(&b.at.mark.note);
        let file = b.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let tint = if b.at.lost { Theme::text_dim() } else { Theme::bookmark() };
        let text = div().flex_1().min_w_0().one_line();
        let text = match note.is_empty() {
            true => text.text_color(Theme::text_muted()).font_family(mono_font()).text_size(ui_px(12.)).child(b.code().to_string()),
            false => text.text_color(if b.at.lost { Theme::text_muted() } else { Theme::text() }).child(note.to_string()),
        };
        div()
            .id(("bookmark", i))
            .group("bookmark-row")
            .w_full()
            .h(ui_px(26.))
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .cursor_pointer()
            .when(on, |d| d.bg(Theme::selection_row()))
            .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.marks_window.selected = Some(id);
                this.open_bookmark(id, window, cx);
            }))
            .child(
                div()
                    .flex_none()
                    .size(ui_px(15.))
                    .rounded(px(3.))
                    .bg(tint)
                    .text_color(Theme::bg())
                    .text_size(ui_px(10.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(b.at.mark.mnemonic.map(|c| c.to_string()).unwrap_or_default()),
            )
            .child(text)
            .child(div().flex_none().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(format!("{file}:{}", b.at.line + 1)))
            .child(
                div()
                    .id(("bookmark-rm", i))
                    .group("close-x")
                    .flex_none()
                    .opacity(if on { 1. } else { 0. })
                    .group_hover("bookmark-row", |s| s.opacity(1.))
                    .child(crate::icons::close_x("close-x", 12.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.remove_bookmark(id, cx);
                    })),
            )
            .into_any_element()
    }

    /// The selected bookmark in full, or its description being written.
    fn bookmark_details(&self, b: &Stored, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let id = b.at.mark.id;
        let small = |label: &'static str, primary: bool, key: &'static str| ui_kit::button(key, label, true, primary).h(ui_px(24.)).text_size(ui_px(12.));
        let editing = self.marks_window.edit.as_ref().filter(|e| e.0 == id).map(|e| e.1.clone());
        let place = if b.at.lost { trf("Was at {place}", &[("place", &format!("{}:{}", b.rel(&self.root), b.at.line + 1))]) } else { format!("{}:{}", b.rel(&self.root), b.at.line + 1) };
        let body = match &editing {
            Some(f) => ui_kit::text_area(f, tr("What is there to know about this line"), is_focused(f, window, cx), cx).w_full().h(ui_px(110.)).into_any_element(),
            None if b.at.mark.note.is_empty() => div().text_color(Theme::text_dim()).child(tr("No description")).into_any_element(),
            None => div().id("bookmark-note").max_h(ui_px(150.)).overflow_y_scroll().text_color(Theme::text()).children(b.at.mark.note.lines().map(|l| div().min_h(ui_px(17.)).child(l.to_string()))).into_any_element(),
        };
        let buttons = div().flex().flex_wrap().gap(px(6.));
        let buttons = match editing.is_some() {
            true => buttons
                .child(small(tr("Save"), true, "bookmark-save").tooltip(|_, cx| cx.new(|_| super::Tip("Ctrl+Enter".into())).into()).on_click(cx.listener(|this, _, w, cx| this.end_edit(true, w, cx))))
                .child(small(tr("Cancel"), false, "bookmark-cancel").on_click(cx.listener(|this, _, w, cx| this.end_edit(false, w, cx)))),
            false => buttons
                .child(small(tr("Edit Description"), false, "bookmark-edit").on_click(cx.listener(move |this, _, w, cx| this.edit_bookmark(id, w, cx))))
                .when(b.at.lost, |d| d.child(small(tr("Put at the Caret"), false, "bookmark-put").on_click(cx.listener(move |this, _, _, cx| this.put_bookmark(id, cx))))),
        };
        div()
            .flex_none()
            .w_full()
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(7.))
            .border_t_1()
            .border_color(Theme::divider())
            .text_size(ui_px(13.))
            .child(div().one_line().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(place))
            .when(!b.code().is_empty(), |d| d.child(div().one_line().font_family(mono_font()).text_size(ui_px(12.)).text_color(Theme::text_muted()).child(b.code().to_string())))
            .child(body)
            .child(buttons)
            .into_any_element()
    }

    /// The Bookmarks tool window (Alt+2).
    pub(super) fn render_bookmarks(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let rows = Rc::new(self.bookmark_rows(cx));
        let selected = rows.iter().find_map(|r| match r {
            Row::Mark(b) if Some(b.at.mark.id) == self.marks_window.selected => Some(b.clone()),
            _ => None,
        });
        let query = self.marks_window.query.clone();
        let tool = |id: &'static str, icon: &'static str, tip: &'static str| ui_kit::view_button(id, icon, tip, false);
        let header = ui_kit::tool_header()
            .child(div().flex_1().min_w_0().child(ui_kit::tool_title(tr("Bookmarks"))))
            .when(!rows.is_empty() || query.is_some(), |d| {
                d.child(tool("bookmarks-search", "search", tr("Search (Ctrl+F)")).on_click(cx.listener(|this, _, w, cx| {
                    this.search_bookmarks(w, cx);
                    cx.notify();
                })))
                .child(tool("bookmarks-export", "download", tr("Export to Markdown…")).on_click(cx.listener(|this, _, _, cx| this.export_bookmarks(cx))))
            });
        let empty = match &query {
            Some(_) => tr("Nothing found"),
            None => tr("No bookmarks. F11 sets one on the caret line, Ctrl+F11 with a letter or digit."),
        };
        let n = rows.len();
        div()
            .id("bookmarks")
            .track_focus(&self.marks_window.focus)
            .flex()
            .flex_col()
            .size_full()
            .text_size(ui_px(13.))
            .child(header)
            .when_some(query, |d, q| {
                d.child(div().flex_none().px(px(8.)).py(px(6.)).child(ui_kit::editor_field(&q, tr("Search"), is_focused(&q, window, cx), false, 26., cx).w_full()))
            })
            .when(n == 0, |d| d.child(div().flex_1().px(px(12.)).py(px(4.)).text_color(Theme::text_muted()).child(empty)))
            .when(n > 0, |d| {
                d.child(
                    uniform_list(
                        "bookmark-rows",
                        n,
                        cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                            let row = |i: usize| match rows.get(i)? {
                                Row::Mark(b) => Some(this.bookmark_row(i, b, cx)),
                                Row::Lost(n) => Some(
                                    div()
                                        .h(ui_px(26.))
                                        .px(px(12.))
                                        .flex()
                                        .items_center()
                                        .text_size(ui_px(12.))
                                        .text_color(Theme::text_dim())
                                        .child(trf("Not found any more: {n}", &[("n", &n.to_string())]))
                                        .into_any_element(),
                                ),
                            };
                            range.filter_map(row).collect()
                        }),
                    )
                    .flex_1()
                    .track_scroll(self.marks_window.scroll.clone()),
                )
            })
            .children(selected.map(|b| self.bookmark_details(&b, window, cx)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::bookmarks::{Mark, Placed};
    use text::anchor::Anchor;

    fn mark(path: &str, line: usize, code: &str, note: &str, lost: bool) -> Stored {
        let anchor = Some(Anchor { line: code.into(), ..Default::default() });
        Stored { path: Path::new("p").join(path), at: Placed { mark: Mark::new(None, note.into()), line, anchor, lost } }
    }

    #[test]
    fn the_exported_page() {
        let all = [mark("a/б.py", 2, "x = `y`", "Why\r\n\n  - so", false), mark("a/б.py", 8, "pass", "", false), mark("c.py", 0, "old()", "Gone", true)];
        let page = to_markdown("demo", Path::new("p"), &all);
        assert_eq!(
            page,
            "# Bookmarks of demo\n\n## a/б.py\n\n- Line 3 `` x = `y` ``\n  Why  \n\n    - so  \n- Line 9 `pass`\n\n## Not Found Any More\n\n- c.py:1 `old()`\n  Gone  \n"
        );
    }

    #[test]
    fn search_looks_everywhere() {
        let b = mark("app/views.py", 4, "def Index():", "Перевірити кеш", false);
        for q in ["кеш", "views.py:5", "index app", "ПЕРЕ"] {
            assert!(matches(&b, "app/views.py", &q.to_lowercase()), "{q}");
        }
        assert!(!matches(&b, "app/views.py", "index models"));
    }
}
