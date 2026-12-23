//! Filters of the Git log: a text field (message or hash), Branch, User, Date and Paths
//! popups. The log is reloaded through `git log` with the filters, so the graph follows the
//! filtered list.

use super::menu_ui::Entry;
use super::Workspace;
use crate::editor::Editor;
use crate::theme::ui_px;
use crate::theme::Theme;
use git::log_query::{self, LogQuery, DATES};
use gpui::prelude::*;
use gpui::{div, px, Context, Entity, Focusable, KeyDownEvent, Subscription, Window};
use i18n::{tr, trf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// A running search in the changed lines: git reads every commit's diff, so it runs apart
/// from the status refresh and stops when dropped (another query, a closed project).
struct ChangeSearch {
    query: LogQuery,
    cancel: Arc<AtomicBool>,
}

impl Drop for ChangeSearch {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub struct LogFilter {
    pub field: Entity<Editor>,
    pub query: LogQuery,
    /// Typing restarts this: the log reloads 250 ms after the last key.
    generation: u64,
    search: Option<ChangeSearch>,
    _sub: Subscription,
}

impl LogFilter {
    pub fn new(cx: &mut Context<Workspace>) -> Self {
        let field = cx.new(|cx| {
            let mut e = Editor::scratch("", cx);
            e.buffer.auto_pairs = false;
            e.is_field = true;
            e
        });
        let sub = cx.observe(&field, |this: &mut Workspace, _, cx| this.log_filter_edited(cx));
        Self { field, query: LogQuery::default(), generation: 0, search: None, _sub: sub }
    }

    /// The commits' changes are being searched now.
    pub fn searching(&self) -> bool {
        self.search.is_some()
    }

    /// Stops a search for other filters than the current ones.
    pub fn drop_stale_search(&mut self) {
        if self.search.as_ref().is_some_and(|s| s.query != self.query) {
            self.search = None;
        }
    }
}

thread_local! {
    /// Where the Branch, User, Date and Paths chips and the text field's button were painted
    /// (window pixels): smoke clicks aim here.
    pub static CHIP_BOUNDS: std::cell::RefCell<[Option<gpui::Bounds<gpui::Pixels>>; 5]> = const { std::cell::RefCell::new([None; 5]) };
}

/// A canvas filling its parent that records the parent's bounds in `CHIP_BOUNDS[i]`.
fn track(i: usize) -> impl IntoElement {
    gpui::canvas(move |b, _, _| CHIP_BOUNDS.with(|c| c.borrow_mut()[i] = Some(b)), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
}

impl Workspace {
    fn log_filter_text(&self, cx: &Context<Self>) -> Option<String> {
        let g = self.git(cx)?;
        Some(g.filter.field.read(cx).buffer.text().replace(['\n', '\r'], " ").trim().to_string())
    }

    fn log_filter_edited(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.log_filter_text(cx) else { return };
        let Some(mut g) = self.git_mut(cx) else { return };
        if g.filter.query.text == text {
            return;
        }
        g.filter.query.text = text;
        g.filter.generation += 1;
        let gen = g.filter.generation;
        drop(g);
        let timer = cx.background_executor().timer(Duration::from_millis(250));
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                if this.git(cx).is_some_and(|g| g.filter.generation == gen) {
                    this.refresh_git_now(cx);
                }
            });
        })
        .detach();
    }

    /// Text looks in messages, or in the lines commits change.
    pub(super) fn toggle_log_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut g) = self.git_mut(cx) else { return };
        g.filter.query.in_changes = !g.filter.query.in_changes;
        let (field, text) = (g.filter.field.clone(), !g.filter.query.text.is_empty());
        drop(g);
        window.focus(&field.read(cx).focus_handle(cx));
        if text {
            self.refresh_git_now(cx);
        }
        cx.notify();
    }

    /// Search the commits' changes for `query`; `fp` is the state of the refs it was asked
    /// for. The list shows the result when it comes.
    pub(super) fn search_log_changes(&mut self, query: LogQuery, fp: Option<u64>, cx: &mut Context<Self>) {
        let Some(mut g) = self.git_mut(cx) else { return };
        if g.filter.query != query || g.filter.search.is_some() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        g.filter.search = Some(ChangeSearch { query: query.clone(), cancel: cancel.clone() });
        let repo = g.repo.clone();
        drop(g);
        let stop = cancel.clone();
        let task = cx.background_executor().spawn(async move {
            let log = repo.log_query_until(super::git_ui::LOG_LIMIT, &query, &stop)?;
            let graph = git::layout(log.iter().map(|c| (c.hash.as_str(), c.parents.as_slice())));
            git::Result::Ok((log, graph))
        });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(mut g) = this.git_mut(cx) else { return };
                if !g.filter.search.as_ref().is_some_and(|s| Arc::ptr_eq(&s.cancel, &cancel)) {
                    return;
                }
                g.filter.search = None;
                drop(g);
                let (log, graph) = match found {
                    Ok(found) => found,
                    Err(e) => {
                        this.status = format!("git: {e}");
                        Default::default()
                    }
                };
                this.log_found(log, graph, fp, cx);
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn set_log_branch(&mut self, branch: Option<String>, cx: &mut Context<Self>) {
        if let Some(mut g) = self.git_mut(cx) {
            g.filter.query.branch = branch;
        }
        self.refresh_git_now(cx);
        cx.notify();
    }

    pub(super) fn set_log_author(&mut self, author: Option<String>, cx: &mut Context<Self>) {
        if let Some(mut g) = self.git_mut(cx) {
            g.filter.query.author = author;
        }
        self.refresh_git_now(cx);
        cx.notify();
    }

    pub(super) fn set_log_since(&mut self, days: Option<u32>, cx: &mut Context<Self>) {
        if let Some(mut g) = self.git_mut(cx) {
            g.filter.query.since_days = days;
            g.filter.query.news_since = None;
        }
        self.refresh_git_now(cx);
        cx.notify();
    }

    /// Only others' commits since `since`, on every branch.
    pub(super) fn set_log_news(&mut self, since: Option<i64>, cx: &mut Context<Self>) {
        if let Some(mut g) = self.git_mut(cx) {
            g.filter.query.since_days = None;
            g.filter.query.news_since = since;
        }
        self.refresh_git_now(cx);
        cx.notify();
    }

    /// Puts `text` into the text filter and shows what it finds.
    pub(super) fn set_log_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(mut g) = self.git_mut(cx) else { return };
        // The other filters could leave out what is looked for.
        g.filter.query = LogQuery { text: text.into(), ..Default::default() };
        g.filter.generation += 1;
        let field = g.filter.field.clone();
        drop(g);
        field.update(cx, |e, cx| e.replace_all_text(text, cx));
        self.refresh_git_now(cx);
    }

    pub(super) fn set_log_path(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        if let Some(mut g) = self.git_mut(cx) {
            g.filter.query.path = path;
        }
        self.refresh_git_now(cx);
        cx.notify();
    }

    /// All filters off (the ✕ of the filter bar).
    pub(super) fn clear_log_filters(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut g) = self.git_mut(cx) else { return };
        g.filter.query = LogQuery::default();
        g.filter.generation += 1;
        let field = g.filter.field.clone();
        drop(g);
        field.update(cx, |e, cx| e.replace_all_text("", cx));
        self.refresh_git_now(cx);
        cx.notify();
    }

    /// Enter in the text field reloads now and moves to the list; Esc clears it, then leaves.
    pub(super) fn log_filter_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(g) = self.git(cx) else { return false };
        if !g.filter.field.read(cx).focus_handle(cx).is_focused(window) {
            return false;
        }
        let k = &e.keystroke;
        if k.modifiers.control || k.modifiers.alt {
            return false;
        }
        match k.key.as_str() {
            "enter" | "down" => {
                let focus = g.log_focus.clone();
                if let Some(mut g) = self.git_mut(cx) {
                    g.filter.generation += 1;
                }
                self.refresh_git_now(cx);
                window.focus(&focus);
                true
            }
            "escape" => {
                if g.filter.query.text.is_empty() {
                    let focus = g.log_focus.clone();
                    window.focus(&focus);
                } else {
                    let field = g.filter.field.clone();
                    field.update(cx, |e, cx| e.replace_all_text("", cx));
                }
                cx.notify();
                true
            }
            _ => false,
        }
    }

    fn branch_filter_menu(&mut self, pos: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let Some(g) = self.git(cx) else { return };
        let cur = g.filter.query.branch.clone();
        let item = |label: String, value: Option<String>, on: bool| Entry::Item {
            label: if on { format!("✓ {label}") } else { format!("   {label}") },
            shortcut: String::new(),
            enabled: true,
            run: Rc::new(move |this: &mut Workspace, _, cx| this.set_log_branch(value.clone(), cx)),
        };
        let mut v = vec![item(tr("All branches").into(), None, cur.is_none()), Entry::Separator];
        for b in g.branches.iter() {
            let name = b.name.clone();
            let on = cur.as_deref() == Some(name.as_str());
            v.push(item(if b.current { trf("{name} (current)", &[("name", &name)]) } else { name.clone() }, Some(name), on));
        }
        self.open_menu(pos, v, cx);
    }

    fn author_filter_menu(&mut self, pos: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        // Listing authors walks the whole history: do it off the UI thread, then open the menu.
        let Some(repo) = self.git(cx).map(|g| g.repo.clone()) else { return };
        let task = cx.background_executor().spawn(async move { repo.authors().unwrap_or_default() });
        cx.spawn(async move |this, cx| {
            let authors = task.await;
            let _ = this.update(cx, |this, cx| this.author_filter_menu_with(pos, authors, cx));
        })
        .detach();
    }

    fn author_filter_menu_with(&mut self, pos: gpui::Point<gpui::Pixels>, authors: Vec<String>, cx: &mut Context<Self>) {
        let Some(g) = self.git(cx) else { return };
        let cur = g.filter.query.author.clone();
        let item = |label: String, value: Option<String>, on: bool| Entry::Item {
            label: if on { format!("✓ {label}") } else { format!("   {label}") },
            shortcut: String::new(),
            enabled: true,
            run: Rc::new(move |this: &mut Workspace, _, cx| this.set_log_author(value.clone(), cx)),
        };
        let mut v = vec![item(tr("All users").into(), None, cur.is_none()), Entry::Separator];
        for a in authors.into_iter().take(40) {
            let on = cur.as_deref() == Some(a.as_str());
            v.push(item(a.clone(), Some(a), on));
        }
        self.open_menu(pos, v, cx);
    }

    /// The Date filter: All, Last 24 hours, Last 7 days, and so on.
    pub(super) fn date_filter_menu(&mut self, pos: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let Some(g) = self.git(cx) else { return };
        let (cur, news) = (g.filter.query.since_days, g.filter.query.news_since.is_some());
        let mut v: Vec<Entry> = DATES
            .iter()
            .map(|&(label, days)| Entry::Item {
                label: if cur == days && !news { format!("✓ {}", tr(label)) } else { format!("   {}", tr(label)) },
                shortcut: String::new(),
                enabled: true,
                run: Rc::new(move |this: &mut Workspace, _, cx| this.set_log_since(days, cx)),
            })
            .collect();
        if settings::current().team_news {
            let label = tr("By others since my last work");
            v.extend([
                Entry::Separator,
                Entry::Item {
                    label: if news { format!("✓ {label}") } else { format!("   {label}") },
                    shortcut: String::new(),
                    enabled: true,
                    run: Rc::new(|this: &mut Workspace, _, cx| this.show_others_commits(cx)),
                },
            ]);
        }
        self.open_menu(pos, v, cx);
    }

    /// The Paths filter: the active file, its folder, the project's top-level folders (listed
    /// off the UI thread, then the menu opens).
    pub(super) fn path_filter_menu(&mut self, pos: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let Some(root) = self.git(cx).map(|g| g.repo.root().to_path_buf()) else { return };
        let task = cx.background_executor().spawn(async move { log_query::top_level_dirs(&root) });
        cx.spawn(async move |this, cx| {
            let dirs = task.await;
            let _ = this.update(cx, |this, cx| this.path_filter_menu_with(pos, dirs, cx));
        })
        .detach();
    }

    fn path_filter_menu_with(&mut self, pos: gpui::Point<gpui::Pixels>, dirs: Vec<String>, cx: &mut Context<Self>) {
        let Some(g) = self.git(cx) else { return };
        let cur = g.filter.query.path.clone();
        let item = |label: String, value: Option<String>| Entry::Item {
            label: if cur == value { format!("✓ {label}") } else { format!("   {label}") },
            shortcut: String::new(),
            enabled: true,
            run: Rc::new(move |this: &mut Workspace, _, cx| this.set_log_path(value.clone(), cx)),
        };
        let mut v = vec![item(tr("All").into(), None), Entry::Separator];
        let file = self.active_editor().and_then(|e| e.read(cx).path.clone()).and_then(|p| g.repo.rel(&p));
        let (shown, n) = log_query::path_choices(file, cur.as_deref(), dirs);
        for (i, p) in shown.into_iter().enumerate() {
            if i == n && i > 0 {
                v.push(Entry::Separator);
            }
            v.push(item(p.clone(), Some(p)));
        }
        self.open_menu(pos, v, cx);
    }

    /// The filter bar in the Git log header.
    pub(super) fn render_log_filters(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(g) = self.git(cx) else { return div().into_any_element() };
        let q = &g.filter.query;
        let focused_hint = q.text.is_empty();
        let h = crate::ui_kit::COMPACT_H;
        let field = crate::ui_kit::input_frame(false, false, h)
            .id("log-filter-text")
            .w(px(220.))
            // On a narrow window the field gives way first, so the chips and the
            // header's commit count and refresh stay on screen.
            .flex_shrink()
            .min_w(px(110.))
            .pl(px(6.))
            .child(crate::icons::ui_icon("search", 14., Theme::text_dim()))
            .child(crate::ui_kit::editor_slot(&g.filter.field, if q.in_changes { tr("Text in changes") } else { tr("Text or hash") }, focused_hint, h - 2.))
            .child(
                div()
                    .id("log-filter-changes")
                    .flex_none()
                    .size(ui_px(18.))
                    .mr(px(2.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(3.))
                    .cursor_pointer()
                    .relative()
                    .child(track(4))
                    .when(q.in_changes, |d| d.bg(Theme::selection_row()))
                    .when(!q.in_changes, |d| d.hover(|s| s.bg(Theme::hover_row())))
                    .active(|s| s.bg(Theme::press()))
                    .tooltip(|_, cx| cx.new(|_| super::Tip(tr("Search in Changed Lines").into())).into())
                    .child(crate::icons::ui_icon("diff", 13., if q.in_changes { Theme::text() } else { Theme::text_muted() }))
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_log_changes(w, cx))),
            );
        // An unset filter is only its name ("Branch"); a set one shows its value.
        let chip = |id: &'static str, label: String, active: bool| {
            div()
                .id(id)
                .flex_none()
                .h(ui_px(22.))
                .px(px(8.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .cursor_pointer()
                .text_size(ui_px(12.))
                .when(active, |d| d.bg(Theme::selection_row()).text_color(Theme::text()))
                .when(!active, |d| d.text_color(Theme::text_muted()).hover(|s| s.bg(Theme::hover_row())))
                .active(|s| s.bg(Theme::press()))
                .gap(px(3.))
                .child(crate::icons::glyph(label, 14., if active { Theme::text() } else { Theme::text_muted() }))
        };
        let branch = chip("log-filter-branch", q.branch.as_deref().map_or(tr("Branch").to_string(), |b| trf("Branch: {branch}", &[("branch", b)])), q.branch.is_some())
            .child(crate::icons::ui_icon("chevron-down", 12., Theme::text_muted()))
            .relative()
            .child(track(0))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| this.branch_filter_menu(e.position, cx)));
        let user = chip("log-filter-user", q.author.as_deref().map_or(tr("User").to_string(), |a| trf("User: {user}", &[("user", a)])), q.author.is_some())
            .child(crate::icons::ui_icon("chevron-down", 12., Theme::text_muted()))
            .relative()
            .child(track(1))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| this.author_filter_menu(e.position, cx)));
        let date_label = match q.news_since {
            Some(_) => tr("New from others").to_string(),
            None if q.since_days.is_some() => trf("Date: {date}", &[("date", tr(q.date_label()))]),
            None => tr("Date").to_string(),
        };
        let date = chip("log-filter-date", date_label, q.since_days.is_some() || q.news_since.is_some())
            .child(crate::icons::ui_icon("chevron-down", 12., Theme::text_muted()))
            .relative()
            .child(track(2))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| this.date_filter_menu(e.position, cx)));
        let path_label = q.path_label();
        let paths = chip("log-filter-path", if q.path.is_some() { trf("Paths: {paths}", &[("paths", &path_label)]) } else { tr("Paths").to_string() }, q.path.is_some())
            .child(crate::icons::ui_icon("chevron-down", 12., Theme::text_muted()))
            .relative()
            .child(track(3))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| this.path_filter_menu(e.position, cx)));
        div()
            .flex()
            .flex_shrink()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .gap(px(6.))
            .child(field)
            .child(branch)
            .child(user)
            .child(date)
            .child(paths)
            .when(!q.is_empty(), |d| d.child(chip("log-filter-clear", "✕".into(), false).on_click(cx.listener(|this, _, w, cx| this.clear_log_filters(w, cx)))))
            .into_any_element()
    }
}
