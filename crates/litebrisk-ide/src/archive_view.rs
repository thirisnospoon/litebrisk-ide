//! An archive in a tab, as a folder: its tree, a line to look for names and for text in it,
//! an entry opened read-only or written out alone. The `archive` crate reads it; nothing is
//! unpacked to disk unless asked. The list is made in the background, and so is every search;
//! leaving the tab ends them.

use crate::editor::Editor;
use crate::file_open::size_label;
use crate::theme::{ui_font, ui_px, Theme};
use crate::ui_kit::{self, OneLine as _};
use archive::{Error, Hit, Kind, Listing, Tree};
use gpui::prelude::*;
use gpui::{
    div, px, uniform_list, App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton, ScrollStrategy, Task,
    UniformListScrollHandle, Window,
};
use i18n::{tr, trf};
use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const ROW_H: f32 = 24.;
const MAX_HITS: usize = 500;

pub enum ArchiveEvent {
    /// Show this entry, and a line of it (0-based).
    Open { at: usize, name: String, line: Option<usize> },
    /// Write this entry out.
    Extract { at: usize, name: String },
    ExtractAll,
}

/// Why something of an archive cannot be shown, for the user.
pub fn say(e: &Error) -> String {
    match e {
        Error::Password => tr("It is protected with a password: open it in the system's app").into(),
        Error::TooLarge => tr("It unpacks to more than is safe to read").into(),
        Error::Broken(why) => trf("It is damaged: {why}", &[("why", why)]),
        Error::Unsupported(why) => trf("It is packed in a way that is not read here: {why}", &[("why", why)]),
        Error::Cancelled => tr("Cancelled").into(),
        Error::Io(why) => why.clone(),
    }
}

/// What the rows are.
enum Shown {
    Tree(Vec<usize>),
    /// Entries whose name has the text (places in the listing).
    Names(Vec<usize>),
    Hits(Vec<Hit>),
}

impl Shown {
    fn len(&self) -> usize {
        match self {
            Shown::Tree(v) | Shown::Names(v) => v.len(),
            Shown::Hits(v) => v.len(),
        }
    }
}

pub struct ArchiveView {
    pub path: PathBuf,
    pub title: String,
    listing: Result<Listing, String>,
    tree: Tree,
    open: HashSet<usize>,
    shown: Shown,
    cursor: usize,
    /// What is under way, and what came of the last search.
    busy: Option<&'static str>,
    note: Option<String>,
    find: Entity<Editor>,
    looked_for: String,
    cancel: Arc<AtomicBool>,
    scroll: UniformListScrollHandle,
    bar: crate::scrollbar::BarState,
    focus: FocusHandle,
    work: Option<Task<()>>,
}

impl EventEmitter<ArchiveEvent> for ArchiveView {}

impl Focusable for ArchiveView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for ArchiveView {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl ArchiveView {
    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let find = cx.new(|cx| {
            let mut e = Editor::scratch("", cx);
            e.buffer.auto_pairs = false;
            e.is_field = true;
            e
        });
        cx.observe(&find, |this: &mut Self, _, cx| this.typed(cx)).detach();
        let mut v = Self {
            title: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            path,
            listing: Ok(Listing::default()),
            tree: Tree::new(&[]),
            open: HashSet::new(),
            shown: Shown::Tree(Vec::new()),
            cursor: 0,
            busy: None,
            note: None,
            find,
            looked_for: String::new(),
            cancel: Arc::default(),
            scroll: UniformListScrollHandle::new(),
            bar: Default::default(),
            focus: cx.focus_handle(),
            work: None,
        };
        v.load(cx);
        v
    }

    pub fn field(&self) -> &Entity<Editor> {
        &self.find
    }

    /// Ends what runs; the flag for what comes next.
    fn restart(&mut self) -> Arc<AtomicBool> {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
        self.cancel.clone()
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        let (path, cancel) = (self.path.clone(), self.restart());
        self.busy = Some(tr("Reading the archive…"));
        let task = cx.background_executor().spawn(async move {
            let listing = archive::list(&path, &cancel).map_err(|e| say(&e));
            let tree = Tree::new(listing.as_ref().map_or(&[], |l| l.entries.as_slice()));
            (listing, tree)
        });
        self.work = Some(cx.spawn(async move |this, cx| {
            let (listing, tree) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                this.open = tree.first_open().into_iter().collect();
                (this.listing, this.tree) = (listing, tree);
                this.arrange(cx);
            });
        }));
        cx.notify();
    }

    /// The rows of the tree, or the names with what the line has.
    fn arrange(&mut self, cx: &mut Context<Self>) {
        let wanted = self.looked_for.to_lowercase();
        self.shown = match &self.listing {
            Ok(l) if !wanted.is_empty() => {
                Shown::Names(l.entries.iter().enumerate().filter(|(_, e)| e.kind != Kind::Dir && e.name.to_lowercase().contains(&wanted)).map(|(i, _)| i).collect())
            }
            _ => Shown::Tree(self.tree.rows(|i| self.open.contains(&i))),
        };
        self.cursor = self.cursor.min(self.shown.len().saturating_sub(1));
        cx.notify();
    }

    fn typed(&mut self, cx: &mut Context<Self>) {
        let text = self.find.read(cx).text_string().trim().to_string();
        if text != self.looked_for {
            self.looked_for = text;
            self.note = None;
            self.cursor = 0;
            if self.busy.is_some() && self.listing.as_ref().is_ok_and(|l| !l.entries.is_empty()) {
                self.restart();
                self.busy = None;
            }
            self.arrange(cx);
        }
        cx.notify();
    }

    /// Looks for the text of the line inside the entries.
    pub fn search(&mut self, cx: &mut Context<Self>) {
        let text = self.looked_for.clone();
        if text.is_empty() || self.listing.as_ref().map_or(true, |l| l.entries.is_empty()) {
            return;
        }
        let (path, cancel) = (self.path.clone(), self.restart());
        self.busy = Some(tr("Looking in the files…"));
        let task = cx.background_executor().spawn(async move { archive::search(&path, &text, MAX_HITS, &cancel) });
        self.work = Some(cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                match found {
                    Ok((hits, more)) => {
                        let mut note = trf("Lines found: {n}", &[("n", &hits.len().to_string())]);
                        if hits.len() == MAX_HITS {
                            note = trf("The first {n} lines found", &[("n", &MAX_HITS.to_string())]);
                        } else if more {
                            note += &format!(". {}", tr("Large, locked or damaged files were left out"));
                        }
                        this.note = Some(note);
                        this.shown = Shown::Hits(hits);
                        this.cursor = 0;
                    }
                    Err(Error::Cancelled) => {}
                    Err(e) => this.note = Some(say(&e)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The entry of the row `i`: its place in the archive, its name, a line of it.
    fn entry(&self, i: usize) -> Option<(usize, String, Option<usize>)> {
        let entries = &self.listing.as_ref().ok()?.entries;
        match &self.shown {
            Shown::Hits(v) => v.get(i).map(|h| (h.at, h.name.clone(), Some(h.line))),
            Shown::Names(v) => v.get(i).map(|e| (entries[*e].at, entries[*e].name.clone(), None)),
            Shown::Tree(v) => {
                let n = &self.tree.nodes[*v.get(i)?];
                let e = &entries[n.entry.filter(|_| !n.dir)?];
                (e.kind == Kind::File).then(|| (e.at, e.name.clone(), None))
            }
        }
    }

    fn go(&mut self, to: usize, cx: &mut Context<Self>) {
        self.cursor = to.min(self.shown.len().saturating_sub(1));
        self.scroll.scroll_to_item(self.cursor, ScrollStrategy::Top);
        cx.notify();
    }

    fn toggle(&mut self, node: usize, cx: &mut Context<Self>) {
        if !self.open.remove(&node) {
            self.open.insert(node);
        }
        self.arrange(cx);
    }

    /// The folder in the row `i`, by its node.
    fn folder(&self, i: usize) -> Option<usize> {
        match &self.shown {
            Shown::Tree(v) => v.get(i).copied().filter(|n| self.tree.nodes[*n].dir),
            _ => None,
        }
    }

    pub fn enter(&mut self, cx: &mut Context<Self>) {
        if let Some(n) = self.folder(self.cursor) {
            self.toggle(n, cx);
        } else if let Some((at, name, line)) = self.entry(self.cursor) {
            cx.emit(ArchiveEvent::Open { at, name, line });
        }
    }

    pub fn extract(&mut self, cx: &mut Context<Self>) {
        if let Some((at, name, _)) = self.entry(self.cursor) {
            cx.emit(ArchiveEvent::Extract { at, name });
        }
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        if self.find.read(cx).focus_handle(cx).is_focused(window) {
            match key {
                _ if m.modified() => return,
                "enter" => self.search(cx),
                "down" => window.focus(&self.focus),
                "escape" => {
                    self.find.update(cx, |f, cx| f.replace_all_text("", cx));
                    window.focus(&self.focus);
                }
                _ => return,
            }
            return cx.stop_propagation();
        }
        if !self.focus.is_focused(window) || m.alt || m.platform {
            return;
        }
        match (key, m.control) {
            ("up", false) => self.go(self.cursor.saturating_sub(1), cx),
            ("down", false) => self.go(self.cursor + 1, cx),
            ("pageup", false) => self.go(self.cursor.saturating_sub(20), cx),
            ("pagedown", false) => self.go(self.cursor + 20, cx),
            ("home", _) => self.go(0, cx),
            ("end", _) => self.go(usize::MAX, cx),
            ("right", false) => match self.folder(self.cursor) {
                Some(n) if !self.open.contains(&n) => self.toggle(n, cx),
                _ => self.go(self.cursor + 1, cx),
            },
            ("left", false) => match (self.folder(self.cursor), &self.shown) {
                (Some(n), _) if self.open.contains(&n) => self.toggle(n, cx),
                (_, Shown::Tree(rows)) if !rows.is_empty() => {
                    let depth = self.tree.nodes[rows[self.cursor]].depth;
                    let above = rows[..self.cursor].iter().rposition(|n| self.tree.nodes[*n].depth < depth);
                    self.go(above.unwrap_or(self.cursor), cx);
                }
                _ => {}
            },
            ("enter", false) => self.enter(cx),
            ("f", true) => window.focus(&self.find.read(cx).focus_handle(cx)),
            ("f5", false) => self.load(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// The line under the bar, and whether it tells of trouble.
    fn note(&self) -> Option<(String, bool)> {
        if let Some(b) = self.busy {
            return Some((b.into(), false));
        }
        if let Some(n) = &self.note {
            return Some((n.clone(), false));
        }
        let l = self.listing.as_ref().ok()?;
        match (&l.broken, l.more) {
            (Some(why), _) => Some((trf("The archive is damaged ({why}): this is what could be read", &[("why", why)]), true)),
            (None, more) if more > 0 => Some((trf("{n} more entries are not shown", &[("n", &more.to_string())]), true)),
            _ => None,
        }
    }

    fn render_row(&self, i: usize, focused: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Ok(l) = &self.listing else { return div().into_any_element() };
        let on = i == self.cursor;
        let muted = |text: String| div().flex_shrink_0().px(px(6.)).text_color(Theme::text_muted()).text_size(ui_px(12.)).child(text);
        let base = div()
            .id(("archive-row", i))
            .h(ui_px(ROW_H))
            .w_full()
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(5.))
            .text_size(ui_px(12.5))
            .when(on, |d| d.bg(if focused { Theme::selection_row() } else { Theme::hover_row() }))
            .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                window.focus(&this.focus);
                this.cursor = i;
                if e.click_count() == 2 {
                    this.enter(cx);
                }
                cx.notify();
            }));
        let icon = |name: &str, dir: bool| crate::icons::file_icon_el(crate::icons::file_kind(name.rsplit('/').next().unwrap_or(name), dir), 16.);
        let size = |e: &archive::Entry| {
            let locked = e.locked.then(|| crate::icons::file_icon_el("ft:lock", 12.));
            div().flex().items_center().children(locked).child(muted(size_label(e.size)))
        };
        match &self.shown {
            Shown::Hits(v) => {
                let Some(h) = v.get(i) else { return base.into_any_element() };
                base.child(icon(&h.name, false))
                    .child(div().flex_1().min_w_0().one_line().font_family(crate::theme::mono_font()).child(h.text.clone()))
                    .child(muted(format!("{}:{}", h.name.rsplit('/').next().unwrap_or(&h.name), h.line + 1)))
                    .into_any_element()
            }
            Shown::Names(v) => {
                let Some(e) = v.get(i).map(|e| &l.entries[*e]) else { return base.into_any_element() };
                base.child(icon(&e.name, false)).child(div().flex_1().min_w_0().one_line().child(e.name.clone())).child(size(e)).into_any_element()
            }
            Shown::Tree(v) => {
                let Some(&id) = v.get(i) else { return base.into_any_element() };
                let n = &self.tree.nodes[id];
                let e = n.entry.map(|e| &l.entries[e]);
                let link = e.is_some_and(|e| e.kind == Kind::Link);
                base.pl(ui_px(8. + 14. * (n.depth - 1) as f32))
                    .child(div().id(("archive-arrow", i)).child(crate::icons::tree_arrow(n.dir, self.open.contains(&id), Theme::text_dim())).when(n.dir, |d| {
                        d.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                window.focus(&this.focus);
                                this.cursor = i;
                                this.toggle(id, cx);
                            }),
                        )
                    }))
                    .child(icon(&n.name, n.dir))
                    .child(div().flex_1().min_w_0().one_line().child(n.name.clone()))
                    .when(link, |d| d.child(muted(tr("link").into())))
                    .children(e.filter(|_| !n.dir && !link).map(size))
                    .into_any_element()
            }
        }
    }
}

impl Render for ArchiveView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let find = self.find.read(cx).focus_handle(cx).is_focused(window);
        let h = ui_kit::COMPACT_H;
        let one = self.entry(self.cursor).is_some();
        let bar = div()
            .flex_shrink_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(5.))
            .border_b_1()
            .border_color(Theme::divider())
            .child(ui_kit::editor_field(&self.find, tr("Find a name; Enter looks inside the files"), find, false, h, cx).flex_1().min_w(px(180.)))
            .child(ui_kit::button("archive-one", tr("Extract File…"), one, false).h(ui_px(h)).on_click(cx.listener(|this, _, _, cx| this.extract(cx))))
            .child(ui_kit::button("archive-all", tr("Extract All…"), true, false).h(ui_px(h)).on_click(cx.listener(|_, _, _, cx| cx.emit(ArchiveEvent::ExtractAll))));
        let list = uniform_list(
            "archive-rows",
            self.shown.len(),
            cx.processor(|this, range: Range<usize>, window: &mut Window, cx| {
                let focused = this.focus.is_focused(window);
                range.map(|i| this.render_row(i, focused, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.scroll.clone())
        .size_full();
        let empty = match (&self.listing, self.busy) {
            (Err(e), _) => e.clone(),
            (_, Some(b)) => b.into(),
            (Ok(l), None) if l.entries.is_empty() => tr("The archive is empty").into(),
            _ => tr("Nothing found").into(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .bg(Theme::editor_bg())
            .font_family(ui_font())
            .text_color(Theme::text())
            .on_key_down(cx.listener(Self::key))
            .child(bar)
            .children(self.note().map(|(text, bad)| {
                div().flex_shrink_0().px(px(10.)).py(px(4.)).text_size(ui_px(12.)).text_color(if bad { Theme::warning() } else { Theme::text_muted() }).child(text)
            }))
            .child(div().relative().flex_1().min_h_0().map(|d| {
                if self.shown.len() == 0 {
                    return d.flex().items_center().justify_center().p(px(20.)).text_color(Theme::text_muted()).child(empty);
                }
                d.child(list).child(crate::scrollbar::scrollbar(crate::scrollbar::Source::list(&self.scroll), self.bar.clone()))
            }))
    }
}

#[cfg(feature = "smoke")]
impl ArchiveView {
    pub fn lines(&self) -> Vec<String> {
        let entries = self.listing.as_ref().map_or(&[][..], |l| &l.entries);
        match &self.shown {
            Shown::Tree(v) => v.iter().map(|n| &self.tree.nodes[*n]).map(|n| format!("{}{}{}", "  ".repeat(n.depth - 1), n.name, if n.dir { "/" } else { "" })).collect(),
            Shown::Names(v) => v.iter().map(|e| entries[*e].name.clone()).collect(),
            Shown::Hits(v) => v.iter().map(|h| format!("{}:{}: {}", h.name, h.line + 1, h.text)).collect(),
        }
    }

    pub fn is_busy(&self) -> bool {
        self.busy.is_some()
    }

    pub fn error(&self) -> String {
        self.listing.as_ref().err().cloned().unwrap_or_default()
    }

    pub fn pick(&mut self, line: &str, cx: &mut Context<Self>) {
        let at = self.lines().iter().position(|l| l.trim_start() == line);
        self.go(at.expect("a row of the archive"), cx);
    }

    pub fn look_for(&mut self, text: &str, cx: &mut Context<Self>) {
        self.find.update(cx, |f, cx| f.replace_all_text(text, cx));
        self.typed(cx);
    }
}
