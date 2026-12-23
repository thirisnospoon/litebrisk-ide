//! What stands beside Pull Requests for a project on GitHub: the tabs Issues and Actions, the
//! state of a commit's runs in the Git log and the branch widget, and the tasks that starting
//! work on an issue makes. Nothing is asked of GitHub before one of the tabs is used; after
//! that the marks of the project are read too (`marks`).

mod actions;
mod issue_form;
mod issues;
mod log_view;
mod marks;
#[cfg(feature = "smoke")]
mod probe;
mod run_view;
mod start;
pub(super) mod tasks;

use super::menu_ui::Entry;
use super::{BottomTool, Workspace};
use crate::editor::run_notes::RunNote;
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use actions::{ActionsModel, Cmd};
use git::github::Gh;
use gpui::prelude::*;
use gpui::{div, px, App, Context, Entity, Focusable, KeyDownEvent, Pixels, Point, Window};
use hub::issues::Issue;
use hub::runs::{Annotation, Run};
use hub::Service;
use i18n::{mark, tr};
use issues::{IssueCmd, IssuesModel};
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum HubTab {
    #[default]
    Pulls,
    Issues,
    Actions,
}

impl HubTab {
    fn title(self) -> &'static str {
        match self {
            HubTab::Pulls => mark("Pull Requests"),
            HubTab::Issues => mark("Issues"),
            HubTab::Actions => mark("Actions"),
        }
    }

    fn on(self) -> bool {
        match self {
            HubTab::Pulls => true,
            HubTab::Issues => settings::issues(),
            HubTab::Actions => settings::actions(),
        }
    }
}

/// The title of the window's header, as the tabs of what it shows. Issues and Actions come
/// only with a GitHub remote (`github`).
pub(super) fn tabs_for<T: 'static>(
    on: HubTab,
    github: bool,
    cx: &mut Context<T>,
    pick: impl Fn(&mut T, HubTab, &mut Context<T>) + Copy + 'static,
) -> gpui::AnyElement {
    let shown: Vec<HubTab> = [HubTab::Pulls, HubTab::Issues, HubTab::Actions].into_iter().filter(|t| *t == HubTab::Pulls || (github && t.on())).collect();
    if shown.len() == 1 {
        return crate::ui_kit::tool_title(tr(on.title())).into_any_element();
    }
    let tab = |t: HubTab, cx: &mut Context<T>| {
        let here = t == on;
        div()
            .id(t.title())
            .h_full()
            .flex_none()
            .pr(px(12.))
            .flex()
            .items_center()
            .whitespace_nowrap()
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(if here { Theme::text() } else { Theme::text_dim() })
            .when(!here, |d| d.cursor_pointer().hover(|s| s.text_color(Theme::text_muted())).on_click(cx.listener(move |m, _, _, cx| pick(m, t, cx))))
            .child(tr(t.title()))
    };
    div().h_full().flex_none().flex().pr(px(4.)).text_size(ui_px(13.)).children(shown.into_iter().map(|t| tab(t, cx)).collect::<Vec<_>>()).into_any_element()
}

fn tabs<T: 'static>(on: HubTab, cx: &mut Context<T>, pick: impl Fn(&mut T, HubTab, &mut Context<T>) + Copy + 'static) -> gpui::AnyElement {
    tabs_for(on, true, cx, pick)
}

/// A row of a menu a tab asks for.
pub(super) enum MenuItem {
    Row { label: String, on: bool, enabled: bool, does: Does },
    Separator,
}

#[derive(Clone)]
pub(super) enum Does {
    Actions(Cmd),
    Issues(IssueCmd),
}

impl From<Cmd> for Does {
    fn from(c: Cmd) -> Self {
        Does::Actions(c)
    }
}

impl From<IssueCmd> for Does {
    fn from(c: IssueCmd) -> Self {
        Does::Issues(c)
    }
}

impl MenuItem {
    fn new(label: &str, enabled: bool, does: impl Into<Does>) -> Self {
        MenuItem::Row { label: label.into(), on: false, enabled, does: does.into() }
    }

    /// One of several of which one is chosen.
    fn choice(label: &str, on: bool, does: impl Into<Does>) -> Self {
        MenuItem::Row { label: label.into(), on, enabled: true, does: does.into() }
    }
}

/// What the tabs ask of the workspace.
pub(super) enum HubEvent {
    Toast(String, bool),
    FocusEditor,
    Tab(HubTab),
    Menu { at: Point<Pixels>, items: Vec<MenuItem> },
    /// Runs as they were just read.
    Seen(Vec<Run>),
    /// A file at a 1-based line of the commit `sha`, and what a run said about it.
    OpenCode { path: String, sha: String, line: usize, col: usize, notes: Vec<Annotation> },
    /// Start work: the issue and the name of its branch.
    StartWork { issue: Issue, branch: String },
}

#[derive(Default)]
pub(super) struct Hub {
    pub tab: HubTab,
    /// None: not looked for yet. `Some(None)`: `gh` is not installed.
    service: Option<Option<Arc<dyn Service>>>,
    actions: Option<Entity<ActionsModel>>,
    issues: Option<Entity<IssuesModel>>,
    marks: marks::Marks,
    tasks: Option<tasks::Tasks>,
}

/// A one-line text field.
pub(super) fn field<T: 'static>(text: &str, cx: &mut Context<T>) -> Entity<Editor> {
    cx.new(|cx| {
        let mut e = Editor::scratch(text, cx);
        e.buffer.auto_pairs = false;
        e.is_field = true;
        e
    })
}

fn is_focused(e: &Entity<Editor>, window: &Window, cx: &App) -> bool {
    e.read(cx).focus_handle(cx).is_focused(window)
}

impl Workspace {
    fn hub_service(&mut self) -> Option<Arc<dyn Service>> {
        let root = self.root.clone();
        self.hub.service.get_or_insert_with(|| Gh::find(&root).map(|gh| Arc::new(hub::github::GitHub::new(gh)) as Arc<dyn Service>)).clone()
    }

    fn actions_model(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<ActionsModel> {
        if let Some(m) = &self.hub.actions {
            return m.clone();
        }
        let (service, focus) = (self.hub_service(), self.pulls.focus.clone());
        let branch = self.git(cx).and_then(|g| g.status.branch.clone()).or_else(|| self.start_branch(cx)).unwrap_or_default();
        let m = cx.new(|_| ActionsModel::new(self.root.clone(), service, focus, branch));
        cx.subscribe_in(&m, window, |this, _, ev, window, cx| this.on_hub_event(ev, window, cx)).detach();
        self.hub.actions = Some(m.clone());
        m
    }

    fn issues_model(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<IssuesModel> {
        if let Some(m) = &self.hub.issues {
            return m.clone();
        }
        let (service, focus) = (self.hub_service(), self.pulls.focus.clone());
        let m = cx.new(|cx| IssuesModel::new(self.root.clone(), service, focus, cx));
        cx.subscribe_in(&m, window, |this, _, ev, window, cx| this.on_hub_event(ev, window, cx)).detach();
        self.hub.issues = Some(m.clone());
        m
    }

    /// Shows a tab of the window, opening the window when it is closed.
    pub(super) fn show_hub(&mut self, tab: HubTab, window: &mut Window, cx: &mut Context<Self>) {
        self.hub.tab = tab;
        match tab {
            HubTab::Pulls => return self.view_pull_requests(window, cx),
            HubTab::Actions => {
                self.actions_model(window, cx);
                self.use_marks();
            }
            HubTab::Issues => {
                self.issues_model(window, cx).update(cx, |m, cx| m.first_look(cx));
            }
        }
        self.bottom = Some(BottomTool::PullRequests);
        window.focus(&self.pulls.focus);
        cx.notify();
    }

    /// The window's button opened it: the tab that was shown last. True when that is not Pull
    /// Requests, whose own code goes on otherwise.
    pub(super) fn reopen_hub_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let tab = self.hub.tab;
        if tab == HubTab::Pulls || !tab.on() || !self.pulls.on_github() || self.bottom == Some(BottomTool::PullRequests) {
            return false;
        }
        self.show_hub(tab, window, cx);
        true
    }

    pub(super) fn on_hub_event(&mut self, ev: &HubEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            HubEvent::Toast(text, error) => self.show_toast(text.clone(), *error, cx),
            HubEvent::FocusEditor => self.focus_editor(window, cx),
            HubEvent::Tab(tab) => self.show_hub(*tab, window, cx),
            HubEvent::Menu { at, items } => {
                let entries = items.iter().map(menu_entry).collect();
                self.open_menu(*at, entries, cx);
            }
            HubEvent::Seen(runs) => self.saw_runs(runs, cx),
            HubEvent::OpenCode { path, sha, line, col, notes } => self.open_run_code(path.clone(), sha.clone(), (*line, *col), notes.clone(), window, cx),
            HubEvent::StartWork { issue, branch } => self.start_work(issue.clone(), branch.clone(), cx),
        }
        cx.notify();
    }

    /// Opens a place a run named. The file may have changed since that commit: the line is
    /// looked for in the working copy, and a line that is gone is shown in the commit's file.
    fn open_run_code(&mut self, rel: String, sha: String, at: (usize, usize), notes: Vec<Annotation>, window: &mut Window, cx: &mut Context<Self>) {
        // The path was written by a job: it stays inside the project.
        if !std::path::Path::new(&rel).components().all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir)) {
            return self.show_toast(i18n::trf("{file} is not in the project", &[("file", &rel)]), true, cx);
        }
        self.save_all(cx);
        let repo = self.git(cx).map(|g| g.repo.clone());
        let path = repo.as_ref().map_or_else(|| self.root.join(&rel), |r| r.abs(&rel));
        let file = path.clone();
        let (rel2, sha2) = (rel.clone(), sha.clone());
        let task = cx.background_executor().spawn(async move {
            let base = repo.and_then(|r| r.file_at(&sha2, &rel2).ok().flatten());
            let changes = std::fs::read_to_string(&file).ok().zip(base.as_ref()).map(|(now, base)| git::line_changes(base, &now));
            (base, changes)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (base, changes) = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let line = at.0.saturating_sub(1);
                let here = |l: usize| match &changes {
                    Some(c) => git::changed_line(c, l),
                    // The commit is not in this repository: the numbers are the best there is.
                    None => Some(l),
                };
                let notes = |here: &dyn Fn(usize) -> Option<usize>| -> Vec<RunNote> {
                    notes.iter().filter_map(|a| Some(RunNote { line: here(a.line.saturating_sub(1))?, level: a.level, text: a.message.trim().to_string() })).collect()
                };
                let ed = match (here(line).filter(|_| path.is_file()), &base) {
                    (Some(l), _) => {
                        self::go(this, super::lsp_ui::NavPos { path: path.clone(), line: l, col: at.1.saturating_sub(1) }, window, cx);
                        this.active_editor().cloned().map(|e| (e, notes(&here)))
                    }
                    (None, Some(text)) => {
                        this.open_revision(rel, sha, text, Vec::new(), window, cx);
                        let ed = this.active_editor().cloned();
                        if let Some(e) = &ed {
                            e.update(cx, |e, cx| {
                                e.set_annotation(None, cx);
                                e.move_to_line(line, cx);
                            });
                        }
                        ed.map(|e| (e, notes(&Some)))
                    }
                    (None, None) => {
                        this.show_toast(i18n::trf("{file} is not in the project", &[("file", &rel)]), true, cx);
                        None
                    }
                };
                if let Some((ed, notes)) = ed {
                    ed.update(cx, |e, cx| e.set_run_notes(notes, cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn hub_fields(&self, cx: &App) -> Vec<Entity<Editor>> {
        let mut v = Vec::new();
        if let Some(a) = self.hub.actions.as_ref().map(|m| m.read(cx)) {
            v.extend(a.log_search.as_ref().map(|s| s.field.clone()));
            v.extend(a.form.iter().flat_map(|f| f.fields()));
        }
        if let Some(m) = &self.hub.issues {
            v.extend(m.read(cx).fields());
        }
        v
    }

    /// A key in one of the tabs; true when it was used.
    pub(super) fn hub_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.hub.tab {
            HubTab::Pulls => self.pr_key(e, window, cx),
            HubTab::Actions => self.actions_key(e, window, cx),
            HubTab::Issues => {
                let Some(m) = self.hub.issues.clone() else { return false };
                m.update(cx, |m, cx| m.on_key(e, window, cx))
            }
        }
    }

    fn actions_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(m) = self.hub.actions.clone() else { return false };
        let (k, mods) = (e.keystroke.key.as_str(), &e.keystroke.modifiers);
        let plain = !mods.control && !mods.alt && !mods.platform;
        let (searching, form) = {
            let a = m.read(cx);
            let searching = a.log_search.as_ref().is_some_and(|s| is_focused(&s.field, window, cx));
            let fields = a.form.as_ref().map(|f| f.fields()).unwrap_or_default();
            (searching, fields.iter().position(|f| is_focused(f, window, cx)).map(|i| (i, fields)))
        };
        if searching {
            return match k {
                "enter" | "f3" if plain => {
                    m.update(cx, |m, cx| m.next_hit(mods.shift, cx));
                    true
                }
                "escape" if plain => {
                    m.update(cx, |m, cx| m.close_log_search(window, cx));
                    true
                }
                _ => false,
            };
        }
        if let Some((i, fields)) = form {
            match k {
                "enter" if mods.control || fields.len() == 1 || i + 1 == fields.len() => m.update(cx, |m, cx| m.submit_form(cx)),
                "escape" if plain => m.update(cx, |m, cx| m.close_form(window, cx)),
                "tab" | "enter" if plain => {
                    let next = if mods.shift { i + fields.len() - 1 } else { i + 1 } % fields.len();
                    window.focus(&fields[next].read(cx).focus_handle(cx));
                    cx.notify();
                }
                _ => return false,
            }
            return true;
        }
        if !self.pulls.focus.is_focused(window) {
            return false;
        }
        let log = m.read(cx).tab == actions::RunTab::Log;
        match (k, mods.control) {
            ("f", true) if log && !mods.shift => m.update(cx, |m, cx| m.open_log_search(window, cx)),
            ("c", true) if log => return m.update(cx, |m, cx| m.copy_log(cx)),
            ("f2", false) if log && plain => m.update(cx, |m, cx| m.next_error(mods.shift, cx)),
            _ if plain => return m.update(cx, |m, cx| m.key(k, cx)),
            _ => return false,
        }
        true
    }

    pub(super) fn render_hub_window(&self) -> gpui::AnyElement {
        match (self.hub.tab, &self.hub.issues, &self.hub.actions) {
            (HubTab::Issues, Some(m), _) => m.clone().into_any_element(),
            (HubTab::Actions, _, Some(m)) => m.clone().into_any_element(),
            _ => self.render_pull_requests(),
        }
    }
}

fn go(this: &mut Workspace, to: super::lsp_ui::NavPos, window: &mut Window, cx: &mut Context<Workspace>) {
    this.navigate_to(to, window, cx);
    this.focus_editor(window, cx);
}

fn menu_entry(item: &MenuItem) -> Entry {
    let MenuItem::Row { label, on, enabled, does } = item else { return Entry::Separator };
    let does = does.clone();
    Entry::Item {
        label: label.clone(),
        shortcut: if *on { "✓".into() } else { String::new() },
        enabled: *enabled,
        run: Rc::new(move |this, window, cx| match does.clone() {
            Does::Actions(c) => {
                if let Some(m) = this.hub.actions.clone() {
                    m.update(cx, |m, cx| m.run_cmd(c, window, cx));
                }
            }
            Does::Issues(c) => {
                if let Some(m) = this.hub.issues.clone() {
                    m.update(cx, |m, cx| m.run_cmd(c, window, cx));
                }
            }
        }),
    }
}
