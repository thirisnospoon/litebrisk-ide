//! The Duplicates tab of the Problems window: repeated code of the project (search::duplicates),
//! the largest first, after Code › Analyze Code › Locate Duplicates….
//! A click (or Enter) on a place opens it side by side with another one of its group; F4 opens
//! the file. Looked for only when asked, in the background, and it can be stopped.

use super::problems_ui::ProblemsTab;
use super::{BottomTool, Workspace};
use crate::diff_view::DiffView;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use gpui::prelude::*;
use gpui::{div, px, uniform_list, AnyElement, Context, EventEmitter, FocusHandle, ScrollStrategy, UniformListScrollHandle, Window};
use i18n::{tr, trf};
use search::duplicates::{self, Found, Fragment};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// How often the count of files read is shown.
const TICK: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Group(usize),
    Fragment(usize, usize),
}

enum DuplicatesEvent {
    /// Two fragments of a group side by side.
    Compare(Fragment, Fragment),
    Open(Fragment),
    FocusEditor,
}

struct Search {
    cancel: Arc<AtomicBool>,
    done: Arc<AtomicUsize>,
}

pub(super) struct DuplicatesModel {
    root: PathBuf,
    focus: FocusHandle,
    found: Option<Found>,
    rows: Vec<Row>,
    selected: usize,
    running: Option<Search>,
    scroll: UniformListScrollHandle,
}

impl EventEmitter<DuplicatesEvent> for DuplicatesModel {}

impl Drop for DuplicatesModel {
    /// The window closes: the threads need not finish.
    fn drop(&mut self) {
        self.stop();
    }
}

impl DuplicatesModel {
    fn stop(&mut self) {
        if let Some(s) = self.running.take() {
            s.cancel.store(true, Ordering::Relaxed);
        }
    }

    fn search(&mut self, files: Option<Arc<project::FileList>>, cx: &mut Context<Self>) {
        self.stop();
        let (cancel, done) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
        self.running = Some(Search { cancel: cancel.clone(), done: done.clone() });
        let root = self.root.clone();
        let mine = cancel.clone();
        let task = cx.background_executor().spawn(async move {
            let files = files.unwrap_or_else(|| Arc::new(project::FileList::scan(&root)));
            duplicates::find(&files.root, &files.files, &cancel, &done)
        });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |t, cx| {
                // Stopped, or another search began.
                if !t.running.as_ref().is_some_and(|r| Arc::ptr_eq(&r.cancel, &mine)) {
                    return;
                }
                t.running = None;
                t.show(found);
                cx.notify();
            });
        })
        .detach();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(TICK).await;
            let going = this.update(cx, |t, cx| {
                cx.notify();
                t.running.is_some()
            });
            if !going.unwrap_or(false) {
                break;
            }
        })
        .detach();
        cx.notify();
    }

    fn show(&mut self, found: Found) {
        self.rows = found.groups.iter().enumerate().flat_map(|(g, group)| std::iter::once(Row::Group(g)).chain((0..group.fragments.len()).map(move |f| Row::Fragment(g, f)))).collect();
        self.found = Some(found);
        self.selected = 0;
    }

    fn fragment(&self, g: usize, f: usize) -> Option<&Fragment> {
        self.found.as_ref()?.groups.get(g)?.fragments.get(f)
    }

    /// What a click on the row does: a place against the first one of its group, the first one
    /// (and the group) against the second.
    fn compare(&self, row: usize) -> Option<DuplicatesEvent> {
        let (g, f) = match *self.rows.get(row)? {
            Row::Group(g) => (g, 1),
            Row::Fragment(g, f) => (g, f.max(1)),
        };
        Some(DuplicatesEvent::Compare(self.fragment(g, 0)?.clone(), self.fragment(g, f)?.clone()))
    }

    fn key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let n = self.rows.len();
        match key {
            "up" | "down" | "pageup" | "pagedown" if n > 0 => {
                let step = if key.starts_with("page") { 10 } else { 1 };
                self.selected = if key.ends_with("up") { self.selected.saturating_sub(step) } else { (self.selected + step).min(n - 1) };
                self.scroll.scroll_to_item(self.selected, ScrollStrategy::Top);
            }
            "enter" => {
                if let Some(ev) = self.compare(self.selected) {
                    cx.emit(ev);
                }
            }
            "f4" => {
                let at = match self.rows.get(self.selected) {
                    Some(Row::Group(g)) => self.fragment(*g, 0),
                    Some(Row::Fragment(g, f)) => self.fragment(*g, *f),
                    None => None,
                };
                if let Some(f) = at.cloned() {
                    cx.emit(DuplicatesEvent::Open(f));
                }
            }
            "escape" if self.running.is_some() => self.stop(),
            "escape" => cx.emit(DuplicatesEvent::FocusEditor),
            _ => return false,
        }
        cx.notify();
        true
    }

    fn row(&self, i: usize, r: Row, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sel = i == self.selected;
        let row = div()
            .id(("dup-row", i))
            .w_full()
            .h(ui_px(22.))
            .flex()
            .items_center()
            .gap(px(8.))
            .pr(px(8.))
            .whitespace_nowrap()
            .overflow_hidden()
            .cursor_pointer()
            .when(sel, |d| d.bg(Theme::selection_row()))
            .when(!sel, |d| d.hover(|s| s.bg(Theme::hover_row())))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, _, w, cx| {
                    w.focus(&this.focus);
                    this.selected = i;
                    if let Some(ev) = this.compare(i) {
                        cx.emit(ev);
                    }
                    cx.notify();
                }),
            );
        let el = match r {
            Row::Group(g) => {
                let group = self.found.as_ref()?.groups.get(g)?;
                let lines = group.fragments.first()?.lines.len();
                let places = group.fragments.len();
                row.pl(px(10.)).text_color(Theme::text()).child(trf(
                    "Lines: {lines} · places: {places}",
                    &[("lines", &lines.to_string()), ("places", &places.to_string())],
                ))
            }
            Row::Fragment(g, f) => {
                let frag = self.fragment(g, f)?;
                let open = frag.clone();
                row.pl(px(28.))
                    .child(div().min_w_0().overflow_hidden().text_ellipsis().text_color(Theme::text_muted()).child(place(&self.root, frag)))
                    .child(div().flex_1())
                    .child(
                        div()
                            .id(("dup-open", i))
                            .flex_none()
                            .text_size(ui_px(12.))
                            .text_color(Theme::accent())
                            .hover(|s| s.underline())
                            .child(tr("Open"))
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(DuplicatesEvent::Open(open.clone()));
                                }),
                            ),
                    )
            }
        };
        Some(el.into_any_element())
    }

    fn summary(&self) -> String {
        if let Some(s) = &self.running {
            return trf("Looking for repeated code… Files read: {n}", &[("n", &s.done.load(Ordering::Relaxed).to_string())]);
        }
        let Some(f) = &self.found else { return tr("Stopped").into() };
        let counts = trf("Groups: {n} · files: {files}", &[("n", &f.groups.len().to_string()), ("files", &f.files.to_string())]);
        if f.truncated {
            return format!("{counts} · {}", tr("only the first of them: the project is too large"));
        }
        counts
    }
}

/// `src/app.py:12–30`.
fn place(root: &std::path::Path, f: &Fragment) -> String {
    let rel = f.path.strip_prefix(root).unwrap_or(&f.path).to_string_lossy().replace('\\', "/");
    format!("{rel}:{}–{}", f.lines.start + 1, f.lines.end)
}

/// Those lines of `text`, without the indentation they all have.
fn cut(text: &str, lines: &Range<usize>) -> String {
    let lines: Vec<&str> = text.lines().skip(lines.start).take(lines.len()).collect();
    let blank = |l: &str| l.len() - l.trim_start_matches([' ', '\t']).len();
    let indent = lines.iter().filter(|l| !l.trim().is_empty()).map(|l| blank(l)).min().unwrap_or(0);
    lines.iter().map(|l| format!("{}\n", l.get(indent..).unwrap_or_default())).collect()
}

impl Render for DuplicatesModel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.rows.is_empty() && self.running.is_none() && self.found.is_some() {
            let n = duplicates::MIN_LINES.to_string();
            let none = trf("No repeated code in the Python, JavaScript and TypeScript files (pieces under {n} lines are not counted)", &[("n", &n)]);
            return ui_kit::empty_state("circle-check", none).into_any_element();
        }
        let list = uniform_list(
            "dup-rows",
            self.rows.len(),
            cx.processor(|this, range: Range<usize>, _, cx| range.filter_map(|i| this.row(i, *this.rows.get(i)?, cx)).collect()),
        );
        div().size_full().flex().flex_col().text_size(ui_px(13.)).child(list.flex_1().track_scroll(self.scroll.clone())).into_any_element()
    }
}

impl Workspace {
    /// Locate Duplicates…: opens the tab and looks through the project.
    pub(super) fn locate_duplicates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The files are read from the disk.
        self.save_all(cx);
        let model = self.duplicates.take().unwrap_or_else(|| {
            let (root, focus) = (self.root.clone(), self.problems.focus.clone());
            let m = cx.new(|_| DuplicatesModel { root, focus, found: None, rows: Vec::new(), selected: 0, running: None, scroll: UniformListScrollHandle::new() });
            cx.subscribe_in(&m, window, |this, _, ev, window, cx| this.on_duplicates_event(ev, window, cx)).detach();
            m
        });
        let files = self.files.clone();
        model.update(cx, |m, cx| m.search(files, cx));
        self.duplicates = Some(model);
        self.problems.tab = ProblemsTab::Duplicates;
        self.bottom = Some(BottomTool::Problems);
        window.focus(&self.problems.focus);
        cx.notify();
    }

    /// The tab's part of the window's header: look again or stop, and the counts.
    pub(super) fn render_duplicates_state(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let model = self.duplicates.clone()?;
        let running = model.read(cx).running.is_some();
        let summary = model.read(cx).summary();
        let button = ui_kit::header_action("dup-run")
            .tooltip(move |_, cx| cx.new(|_| super::Tip(if running { tr("Stop") } else { tr("Look again") }.into())).into())
            .child(crate::icons::glyph(if running { "■" } else { "↻" }, 14., if running { Theme::error() } else { Theme::text_muted() }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if running {
                    model.update(cx, |m, cx| {
                        m.stop();
                        cx.notify();
                    });
                } else {
                    this.locate_duplicates(window, cx);
                }
            }));
        let counts = div().min_w_0().overflow_hidden().text_ellipsis().text_size(ui_px(12.5)).text_color(Theme::text_muted()).child(summary);
        Some(div().min_w_0().flex().items_center().gap(px(6.)).child(button).child(counts).into_any_element())
    }

    fn on_duplicates_event(&mut self, ev: &DuplicatesEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            DuplicatesEvent::Compare(a, b) => self.compare_fragments(a.clone(), b.clone(), window, cx),
            DuplicatesEvent::Open(f) => self.navigate_to(super::lsp_ui::NavPos { path: f.path.clone(), line: f.lines.start, col: 0 }, window, cx),
            DuplicatesEvent::FocusEditor => self.focus_editor(window, cx),
        }
    }

    fn compare_fragments(&mut self, a: Fragment, b: Fragment, window: &mut Window, cx: &mut Context<Self>) {
        let read = |f: &Fragment| self.text_of(&f.path, cx).map(|t| cut(&t, &f.lines));
        let (Some(left), Some(right)) = (read(&a), read(&b)) else {
            return self.show_toast(tr("The file is no longer there: look for duplicates again").into(), true, cx);
        };
        let (l, r) = (place(&self.root, &a), place(&self.root, &b));
        let name = |s: &str| s.rsplit('/').next().unwrap_or(s).to_string();
        let title = format!("{} ↔ {}", name(&l), name(&r));
        let view = cx.new(|cx| DiffView::new(title, Some(b.path.clone()), l, &left, r, &right, cx));
        self.open_diff(view, window, cx);
    }

    pub(super) fn duplicates_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        self.duplicates.clone().is_some_and(|m| m.update(cx, |m, cx| m.key(key, cx)))
    }

    /// The groups found, as `place` strings; `None` while it looks.
    #[cfg(feature = "smoke")]
    pub(super) fn duplicates_for_smoke(&self, cx: &gpui::App) -> Option<Vec<Vec<String>>> {
        let m = self.duplicates.as_ref()?.read(cx);
        let f = m.found.as_ref().filter(|_| m.running.is_none())?;
        Some(f.groups.iter().map(|g| g.fragments.iter().map(|x| place(&m.root, x)).collect()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragments_as_text() {
        let t = "class A:\n    def f(self):\n\n        return 1\nb = 2\n";
        assert_eq!(cut(t, &(1..4)), "def f(self):\n\n    return 1\n");
        assert_eq!(cut(t, &(4..9)), "b = 2\n");
        assert_eq!(cut("", &(3..9)), "");
        let f = Fragment { path: PathBuf::from("p").join("a b").join("ї.py"), lines: 1..4 };
        assert_eq!(place(std::path::Path::new("p"), &f), "a b/ї.py:2–4");
    }
}
