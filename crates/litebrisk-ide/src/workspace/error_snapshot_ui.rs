//! Error snapshots (`dap::snapshot`): "Save Error Snapshot…" beside the exception a program is
//! paused on shows, in a read-only view like the debugger's, all that goes into the file, and
//! saves it from there. The same view opens the file later or on another computer. It only draws
//! data: nothing of a snapshot is evaluated, imported or run.

use super::debug::Failed;
use super::lsp_ui::NavPos;
use super::page_ui::Page;
use super::Workspace;
use crate::editor::doc_view::code_highlights;
use crate::editor::secrets;
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use dap::snapshot::{collect, Hide, Snapshot, Unreadable, Var, EXTENSION, MAX_FILE};
use gpui::prelude::*;
use gpui::{div, px, uniform_list, App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, ScrollStrategy, StyledText, UniformListScrollHandle, Window};
use i18n::{tr, trf};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// A row of the variables: where it is in the tree, and what is drawn of it.
struct Row {
    /// The places from a variable of the function down to this one.
    way: Vec<usize>,
    name: String,
    kind: String,
    value: String,
    open: Option<bool>,
}

pub(super) struct SnapshotPage {
    pub(super) snapshot: Snapshot,
    /// Not in a file yet: a preview with Save.
    pub(super) unsaved: bool,
    focus: FocusHandle,
    pub(super) frame: usize,
    /// The values that are unfolded, of the shown function.
    open: HashSet<Vec<usize>>,
    rows: Vec<Row>,
    scroll: UniformListScrollHandle,
    source: UniformListScrollHandle,
}

pub(super) enum SnapshotEvent {
    Save,
    /// All of the file, as text.
    ShowText,
    /// The file of a frame and its line, 0-based.
    Open(String, usize),
    FocusEditor,
}

impl EventEmitter<SnapshotEvent> for SnapshotPage {}

impl Focusable for SnapshotPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The rows of `vars`, with those of unfolded values under them.
fn rows(vars: &[Var], open: &HashSet<Vec<usize>>) -> Vec<Row> {
    fn add(vars: &[Var], way: &mut Vec<usize>, open: &HashSet<Vec<usize>>, out: &mut Vec<Row>) {
        for (i, v) in vars.iter().enumerate() {
            way.push(i);
            let unfolded = open.contains(way);
            let one_line = v.value.split_whitespace().collect::<Vec<_>>().join(" ");
            out.push(Row { way: way.clone(), name: v.name.clone(), kind: v.kind.clone(), value: one_line, open: (!v.items.is_empty()).then_some(unfolded) });
            if unfolded {
                add(&v.items, way, open, out);
                if v.more {
                    out.push(Row { way: way.clone(), name: String::new(), kind: String::new(), value: tr("the rest is not in the snapshot").into(), open: None });
                }
            }
            way.pop();
        }
    }
    let mut out = Vec::new();
    add(vars, &mut Vec::new(), open, &mut out);
    out
}

impl SnapshotPage {
    fn new(snapshot: Snapshot, unsaved: bool, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            snapshot,
            unsaved,
            focus: cx.focus_handle(),
            frame: 0,
            open: HashSet::new(),
            rows: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            source: UniformListScrollHandle::new(),
        };
        page.select(0, cx);
        page
    }

    pub(super) fn select(&mut self, frame: usize, cx: &mut Context<Self>) {
        self.frame = frame;
        self.open.clear();
        self.rows = self.snapshot.frames.get(frame).map(|f| rows(&f.variables, &self.open)).unwrap_or_default();
        if let Some(f) = self.snapshot.frames.get(frame) {
            self.source.scroll_to_item(f.line.saturating_sub(f.first), ScrollStrategy::Center);
        }
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    pub(super) fn fold(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(Row { way, open: Some(_), .. }) = self.rows.get(row) else { return };
        let way = way.clone();
        if !self.open.remove(&way) {
            self.open.insert(way);
        }
        if let Some(f) = self.snapshot.frames.get(self.frame) {
            self.rows = rows(&f.variables, &self.open);
        }
        cx.notify();
    }

    /// The rows of variables as they are drawn.
    #[cfg(feature = "smoke")]
    pub(super) fn rows_for_smoke(&self) -> Vec<String> {
        self.rows.iter().map(|r| format!("{}{} = {{{}}} {}", "  ".repeat(r.way.len() - 1), r.name, r.kind, r.value)).collect()
    }

    fn key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        match e.keystroke.key.as_str() {
            _ if e.keystroke.modifiers.modified() => return,
            "down" if self.frame + 1 < self.snapshot.frames.len() => self.select(self.frame + 1, cx),
            "up" if self.frame > 0 => self.select(self.frame - 1, cx),
            "enter" => self.open_file(self.frame, cx),
            "escape" => cx.emit(SnapshotEvent::FocusEditor),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn open_file(&self, frame: usize, cx: &mut Context<Self>) {
        if let Some(f) = self.snapshot.frames.get(frame) {
            cx.emit(SnapshotEvent::Open(f.file.clone(), f.line));
        }
    }

    fn render_frames(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let row = |(i, f): (usize, &dap::snapshot::SnapFrame)| {
            let file = f.file.rsplit(['/', '\\']).next().unwrap_or_default();
            div()
                .id(("snap-frame", i))
                .h(ui_px(22.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .when(i == self.frame, |x| x.bg(Theme::selection_row()))
                .when(i != self.frame, |x| x.hover(|s| s.bg(Theme::hover_row())))
                .child(div().flex_none().child(f.name.clone()))
                .child(div().one_line().text_color(Theme::text_dim()).text_size(ui_px(12.)).child(format!("{file}:{}", f.line + 1)))
                .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                    window.focus(&this.focus);
                    this.select(i, cx);
                    if e.click_count() >= 2 {
                        this.open_file(i, cx);
                    }
                }))
        };
        div()
            .id("snap-frames")
            .w(gpui::relative(0.3))
            .max_w(px(300.))
            .min_w(px(160.))
            .h_full()
            .flex_none()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(Theme::divider())
            .children(self.snapshot.frames.iter().enumerate().map(row))
    }

    fn render_source(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(f) = self.snapshot.frames.get(self.frame).filter(|f| !f.source.is_empty()) else {
            return div().p(px(8.)).text_color(Theme::text_dim()).child(tr("The source of this function was not found when the snapshot was made")).into_any_element();
        };
        let list = uniform_list(
            "snap-source",
            f.source.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, _| {
                let Some(f) = this.snapshot.frames.get(this.frame) else { return Vec::new() };
                let line = |i: usize| {
                    let text = f.source.get(i).cloned().unwrap_or_default().replace('\t', "    ");
                    let here = f.first + i == f.line;
                    let marks = code_highlights(&text);
                    div()
                        .h(ui_px(19.))
                        .w_full()
                        .flex()
                        .items_center()
                        .whitespace_nowrap()
                        .when(here, |d| d.bg(Theme::warning_bg()))
                        .child(div().flex_none().w(ui_px(52.)).pr(px(12.)).flex().justify_end().text_color(Theme::text_dim()).child((f.first + i + 1).to_string()))
                        .child(StyledText::new(text).with_highlights(marks))
                };
                range.map(line).collect()
            }),
        );
        list.size_full().track_scroll(self.source.clone()).into_any_element()
    }

    fn render_variables(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.rows.is_empty() {
            return div().p(px(8.)).text_color(Theme::text_dim()).child(tr("No variables")).into_any_element();
        }
        let list = uniform_list(
            "snap-vars",
            self.rows.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let row = |i: usize| {
                    let r = this.rows.get(i)?;
                    let named = !r.name.is_empty();
                    let row = div()
                        .id(("snap-var", i))
                        .h(ui_px(21.))
                        .w_full()
                        .pl(px(8. + 16. * r.way.len() as f32 - if named { 16. } else { 0. }))
                        .pr(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .hover(|s| s.bg(Theme::hover_row()))
                        .when(r.open.is_some(), |d| d.cursor_pointer())
                        .child(crate::icons::tree_arrow(r.open.is_some(), r.open == Some(true), Theme::text_dim()))
                        .when(named, |d| {
                            d.child(div().text_color(Theme::syntax(syntax::Highlight::Property)).child(r.name.clone()))
                                .child(div().text_color(Theme::text_dim()).child("="))
                                .when(!r.kind.is_empty(), |d| d.child(div().text_color(Theme::text_dim()).child(format!("{{{}}}", r.kind))))
                        })
                        .child(div().flex_1().min_w_0().overflow_hidden().when(!named, |d| d.text_color(Theme::text_dim())).child(r.value.chars().take(300).collect::<String>()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus);
                            this.fold(i, cx);
                        }));
                    Some(row)
                };
                range.filter_map(row).collect::<Vec<_>>()
            }),
        );
        list.size_full().track_scroll(self.scroll.clone()).into_any_element()
    }
}

impl Render for SnapshotPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.snapshot;
        let made = [s.program.as_str(), s.python.as_str(), s.made.as_str()].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("  ·  ");
        let banner = div()
            .flex_none()
            .px(px(8.))
            .py(px(4.))
            .flex()
            .items_center()
            .gap(px(6.))
            .bg(Theme::warning_bg())
            .border_b_1()
            .border_color(Theme::divider())
            .child(div().flex_none().font_weight(gpui::FontWeight::BOLD).text_color(Theme::error()).child(tr("Exception")))
            .child(div().flex_1().min_w_0().one_line().text_color(Theme::error()).child(s.error.lines().next().unwrap_or_default().to_string()))
            .child(div().flex_none().text_color(Theme::text_muted()).text_size(ui_px(12.)).child(made));
        let bar = self.unsaved.then(|| {
            div()
                .flex_none()
                .px(px(8.))
                .py(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .border_b_1()
                .border_color(Theme::divider())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(Theme::text_muted())
                        .child(tr("This is all that goes into the file. Secrets that are recognized are hidden; look it through before you share it.")),
                )
                .child(ui_kit::button("snap-text", tr("Show as Text"), true, false).on_click(cx.listener(|_, _, _, cx| cx.emit(SnapshotEvent::ShowText))))
                .child(ui_kit::button("snap-save", tr("Save…"), true, true).on_click(cx.listener(|_, _, _, cx| cx.emit(SnapshotEvent::Save))))
        });
        let mono = || div().flex_1().min_h_0().font_family(mono_font()).text_size(ui_px(12.5));
        let right = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(mono().border_b_1().border_color(Theme::divider()).child(self.render_source(cx)))
            .child(mono().child(self.render_variables(cx)));
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(Theme::editor_bg())
            .text_color(Theme::text())
            .text_size(ui_px(13.))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| this.key(e, cx)))
            .children(bar)
            .child(banner)
            .child(div().flex_1().min_h_0().flex().child(self.render_frames(cx)).child(right))
    }
}

impl Workspace {
    /// Save Error Snapshot…: reads the state of the program that is paused on an exception and
    /// shows what the file will hold.
    pub(super) fn take_error_snapshot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Failed { client, frames, error, name }) = self.debug.read(cx).for_snapshot() else {
            return self.show_toast(tr("A snapshot is made while the debugger is paused on an exception").into(), false, cx);
        };
        // What a cell runs as is not a file one can read: its text is in the notebook.
        let cell = |p: &PathBuf| Some((p.clone(), self.cell_of(p, cx)?.1.read(cx).text_string()));
        let cells: Vec<(PathBuf, String)> = frames.iter().filter_map(|f| cell(f.path.as_ref()?)).collect();
        let python = self.interpreter(cx).map(|i| format!("Python {}", i.version)).unwrap_or_default();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
        let made = crate::history_view::date_time(now);
        let root = self.root.clone();
        self.status = tr("Reading the state of the program…").into();
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            let read = |p: &Path| cells.iter().find(|(c, _)| c == p).map(|(_, t)| t.clone()).or_else(|| search::read_text(p));
            let mut s = Snapshot::new(name, made, python, error, collect(&client, &frames, &read).await);
            let home = platform::dirs::home();
            s.hide(&Hide { name: &secrets::names_secret, text: &secrets::without_secrets, paths: &|t| run::share::shorten(t, &root, home.as_deref()) });
            s
        });
        cx.spawn_in(window, async move |this, cx| {
            let snapshot = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // The program went on meanwhile: half of it is of another moment.
                if snapshot.frames.iter().all(|f| f.variables.is_empty()) && this.debug.read(cx).for_snapshot().is_none() {
                    return this.show_toast(tr("The program went on before its state was read").into(), true, cx);
                }
                this.status = tr("The snapshot is not saved yet").into();
                this.show_snapshot(snapshot, tr("Error Snapshot").into(), true, window, cx);
            });
        })
        .detach();
    }

    fn show_snapshot(&mut self, snapshot: Snapshot, title: String, unsaved: bool, window: &mut Window, cx: &mut Context<Self>) -> Entity<SnapshotPage> {
        let view = cx.new(|cx| SnapshotPage::new(snapshot, unsaved, cx));
        cx.subscribe_in(&view, window, Self::on_snapshot).detach();
        self.show_page(Page::new(title, "⚠", view.clone(), cx), window, cx);
        view
    }

    fn on_snapshot(&mut self, view: &Entity<SnapshotPage>, e: &SnapshotEvent, window: &mut Window, cx: &mut Context<Self>) {
        match e {
            SnapshotEvent::FocusEditor => self.focus_editor(window, cx),
            SnapshotEvent::ShowText => match view.read(cx).snapshot.to_json() {
                Ok(text) => {
                    let ed = cx.new(|cx| {
                        let mut e = crate::editor::Editor::scratch(&text, cx);
                        e.title_override = Some(tr("Error Snapshot").into());
                        e.buffer.read_only = true;
                        e
                    });
                    self.add_tab(super::Tab::Editor(ed));
                    cx.notify();
                }
                Err(e) => self.show_toast(e.to_string(), true, cx),
            },
            SnapshotEvent::Open(file, line) => {
                // A path in a snapshot can come from anywhere: only a file of this project opens.
                let inside = Path::new(file).components().all(|c| matches!(c, std::path::Component::Normal(_)));
                let path = self.root.join(file);
                if !inside || !path.is_file() {
                    return self.show_toast(trf("{file} is not in this project", &[("file", file)]), false, cx);
                }
                self.navigate_to(NavPos { path, line: *line, col: 0 }, window, cx);
            }
            SnapshotEvent::Save => {
                let error = view.read(cx).snapshot.error.clone();
                let class: String = error.split(':').next().unwrap_or_default().rsplit('.').next().unwrap_or_default().chars().filter(|c| c.is_alphanumeric()).collect();
                let name = format!("{}.{EXTENSION}", if class.is_empty() { "error" } else { &class });
                let rx = cx.prompt_for_new_path(&self.root, Some(&name));
                let view = view.clone();
                cx.spawn(async move |this, cx| {
                    let Ok(Ok(Some(path))) = rx.await else { return };
                    let _ = this.update(cx, |this, cx| this.write_snapshot(&view, path, cx));
                })
                .detach();
            }
        }
    }

    pub(super) fn write_snapshot(&mut self, view: &Entity<SnapshotPage>, path: PathBuf, cx: &mut Context<Self>) {
        let json = match view.read(cx).snapshot.to_json() {
            Ok(json) => json,
            Err(e) => return self.show_toast(e.to_string(), true, cx),
        };
        let (view, to) = (view.downgrade(), path.clone());
        let task = cx.background_executor().spawn(async move { platform::fs::write_atomic(&to, json.as_bytes()) });
        cx.spawn(async move |this, cx| {
            let done = task.await;
            let _ = this.update(cx, |this, cx| match done {
                Ok(()) => {
                    let _ = view.update(cx, |v, cx| {
                        v.unsaved = false;
                        cx.notify();
                    });
                    this.show_toast(trf("Saved {file}", &[("file", &path.display().to_string())]), false, cx);
                }
                Err(e) => this.show_toast(format!("{}: {e}", path.display()), true, cx),
            });
        })
        .detach();
    }

    /// Opens a snapshot's file; `false`: it is another file.
    pub(super) fn open_snapshot(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if path.extension().is_none_or(|e| !e.eq_ignore_ascii_case(EXTENSION)) {
            return false;
        }
        let path = path.to_path_buf();
        let title = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let from = path.clone();
        let task = cx.background_executor().spawn(async move {
            let size = std::fs::metadata(&from).map_err(|e| e.to_string())?.len();
            if size > MAX_FILE {
                return Err(tr("it is too big for an error snapshot").to_string());
            }
            let text = std::fs::read_to_string(&from).map_err(|e| e.to_string())?;
            Snapshot::parse(&text).map_err(|e| match e {
                Unreadable::NotOne => tr("it is not an error snapshot").to_string(),
                Unreadable::Newer => tr("a newer version of Litebrisk IDE made it").to_string(),
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            let read = task.await;
            let _ = this.update_in(cx, |this, window, cx| match read {
                Ok(s) => drop(this.show_snapshot(s, title, false, window, cx)),
                Err(e) => this.show_toast(trf("Cannot open {file}: {e}", &[("file", &path.display().to_string()), ("e", &e)]), true, cx),
            });
        })
        .detach();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_unfold_by_their_place() {
        let var = |name: &str, items: Vec<Var>, more: bool| Var { name: name.into(), kind: "dict".into(), value: "{\n 'a':  1}".into(), items, more };
        let vars = vec![var("a", vec![var("b", vec![var("c", vec![], false)], true)], false), var("d", vec![], false)];
        let names = |open: &[&[usize]]| {
            let open = open.iter().map(|w| w.to_vec()).collect();
            rows(&vars, &open).iter().map(|r| (r.way.len(), r.name.clone(), r.open)).collect::<Vec<_>>()
        };
        let r = |depth, name: &str, open| (depth, name.to_string(), open);
        assert_eq!(names(&[]), [r(1, "a", Some(false)), r(1, "d", None)]);
        assert_eq!(names(&[&[0], &[0, 0]]), [r(1, "a", Some(true)), r(2, "b", Some(true)), r(3, "c", None), r(2, "", None), r(1, "d", None)]);
        assert_eq!(rows(&vars, &HashSet::new())[0].value, "{ 'a': 1}");
    }
}
