//! The Issues tab: the list with its search and filters on the left, the chosen issue with its
//! comments on the right. What is written (a comment, a new issue) and the questions before
//! anything is sent are in `issue_form`.

use super::issue_form::{IssueForm, StartBar};
use super::run_view::note;
use super::{actions, field, is_focused, tabs, HubEvent, HubTab, MenuItem};
use crate::editor::Editor;
use crate::markdown_view::{OnLink, Parsed, Prepared};
use crate::theme::{ui_px, Theme};
use crate::ui_kit::{self, OneLine};
use actions::{now, tip};
use git::github::{ago, ago_short};
use gpui::prelude::*;
use gpui::{
    div, px, uniform_list, AnyElement, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton, ScrollHandle,
    ScrollStrategy, UniformListScrollHandle, Window,
};
use hub::issues::{Issue, IssueDetail, IssueQuery, IssueState, IssueWrite, Label, LinkedPull};
use hub::Service;
use i18n::{mark, tr, trf};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

const ROW_H: f32 = 42.;

#[derive(Clone, Debug)]
pub(in crate::workspace) enum IssueCmd {
    State(IssueState),
    Label(Option<String>),
    Ask(IssueWrite),
    /// A label of the new issue, on or off.
    FormLabel(String),
}

/// The issue on the right.
pub(super) struct Shown {
    pub number: u64,
    pub detail: Option<IssueDetail>,
    /// The description, then the comments, ready to draw.
    texts: Vec<Prepared>,
    error: Option<String>,
}

pub(super) struct IssuesModel {
    pub root: PathBuf,
    pub service: Option<Arc<dyn Service>>,
    pub focus: FocusHandle,
    query: IssueQuery,
    search: Entity<Editor>,
    list: Vec<Issue>,
    loading: bool,
    loaded: bool,
    error: Option<String>,
    scroll: UniformListScrollHandle,
    pub shown: Option<Shown>,
    detail_scroll: ScrollHandle,
    generation: u64,
    shown_gen: u64,
    pub labels: Vec<Label>,
    pub people: Vec<String>,
    pub me: Option<String>,
    pub comment: Option<Entity<Editor>>,
    pub form: Option<IssueForm>,
    pub start: Option<StartBar>,
    pub confirm: Option<IssueWrite>,
    pub sending: bool,
}

impl EventEmitter<HubEvent> for IssuesModel {}

fn look(i: &Issue) -> (&'static str, &'static str, gpui::Hsla) {
    match (i.open, i.declined) {
        (true, _) => (mark("Open"), "circle-alert", Theme::run_passed()),
        (false, false) => (mark("Closed"), "circle-check", Theme::accent()),
        (false, true) => (mark("Closed as not planned"), "circle-slash", Theme::text_muted()),
    }
}

/// A label: its own colour as a dot only, so that any colour can be read in both themes.
pub(super) fn label_chip(l: &Label) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .h(ui_px(18.))
        .px(px(6.))
        .rounded_full()
        .border_1()
        .border_color(Theme::divider())
        .text_size(ui_px(11.))
        .text_color(Theme::text_muted())
        .child(div().size(px(7.)).flex_none().rounded_full().bg(gpui::rgb(l.color)))
        .child(l.name.clone())
}

impl IssuesModel {
    pub fn new(root: PathBuf, service: Option<Arc<dyn Service>>, focus: FocusHandle, cx: &mut Context<Self>) -> Self {
        Self {
            root,
            service,
            focus,
            query: IssueQuery::default(),
            search: field("", cx),
            list: Vec::new(),
            loading: false,
            loaded: false,
            error: None,
            scroll: UniformListScrollHandle::new(),
            shown: None,
            detail_scroll: ScrollHandle::new(),
            generation: 0,
            shown_gen: 0,
            labels: Vec::new(),
            people: Vec::new(),
            me: None,
            comment: None,
            form: None,
            start: None,
            confirm: None,
            sending: false,
        }
    }

    /// The tab was opened: the list is read once, later on Refresh.
    pub fn first_look(&mut self, cx: &mut Context<Self>) {
        if !self.loaded && !self.loading {
            self.refresh(cx);
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(service) = self.service.clone() else {
            self.error = Some(git::github::NO_GH.into());
            return cx.notify();
        };
        self.loading = true;
        self.generation += 1;
        let gen = self.generation;
        let query = self.query.clone();
        // Labels and people are for the menus: without them those are just empty.
        let names = self.labels.is_empty().then(|| {
            let service = service.clone();
            cx.background_executor().spawn(async move { (service.labels().unwrap_or_default(), service.assignees().unwrap_or_default(), service.me().ok()) })
        });
        let task = cx.background_executor().spawn(async move { service.issues(&query) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |t, cx| {
                if t.generation != gen {
                    return;
                }
                (t.loading, t.loaded) = (false, true);
                match res {
                    Ok(list) => {
                        t.error = None;
                        t.list = list;
                        match t.shown.as_ref().map(|s| s.number) {
                            Some(n) => t.show(n, cx),
                            None => t.select(0, cx),
                        }
                    }
                    Err(e) => t.error = Some(e.text),
                }
                cx.notify();
            });
            let Some(names) = names else { return };
            let (labels, people, me) = names.await;
            let _ = this.update(cx, |t, cx| {
                (t.labels, t.people, t.me) = (labels, people, me);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn filter(&mut self, change: impl FnOnce(&mut IssueQuery), cx: &mut Context<Self>) {
        change(&mut self.query);
        self.list.clear();
        self.shown = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.refresh(cx);
    }

    fn select(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(n) = self.list.get(i).map(|i| i.number) else { return };
        self.scroll.scroll_to_item(i, ScrollStrategy::Center);
        if self.shown.as_ref().is_none_or(|s| s.number != n) {
            self.show(n, cx);
        }
    }

    /// Reads an issue; one that is shown already stays on screen until the answer.
    pub fn show(&mut self, number: u64, cx: &mut Context<Self>) {
        let Some(service) = self.service.clone() else { return };
        if self.shown.as_ref().is_none_or(|s| s.number != number) {
            self.shown = Some(Shown { number, detail: None, texts: Vec::new(), error: None });
            (self.comment, self.start, self.confirm) = (None, None, None);
            self.detail_scroll.set_offset(gpui::point(px(0.), px(0.)));
        }
        self.shown_gen += 1;
        let (gen, root) = (self.shown_gen, self.root.clone());
        let task = cx.background_executor().spawn(async move {
            let d = service.issue(number)?;
            let texts = std::iter::once(&d.body).chain(d.comments.iter().map(|c| &c.body)).map(|t| Parsed::new(t, &root)).collect::<Vec<_>>();
            Ok::<_, hub::Failure>((d, texts))
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |t, cx| {
                let Some(s) = t.shown.as_mut().filter(|_| t.shown_gen == gen) else { return };
                match res {
                    Ok((d, texts)) => {
                        (s.detail, s.texts, s.error) = (Some(d), texts.into_iter().map(Parsed::prepared).collect(), None);
                    }
                    Err(e) => s.error = Some(e.text),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    #[cfg(feature = "smoke")]
    pub fn count(&self) -> usize {
        self.list.len()
    }

    pub fn issue(&self) -> Option<&Issue> {
        let s = self.shown.as_ref()?;
        s.detail.as_ref().map(|d| &d.issue).or_else(|| self.list.iter().find(|i| i.number == s.number))
    }

    pub fn run_cmd(&mut self, cmd: IssueCmd, _: &mut Window, cx: &mut Context<Self>) {
        match cmd {
            IssueCmd::State(s) => self.filter(|q| q.state = s, cx),
            IssueCmd::Label(l) => self.filter(|q| q.label = l, cx),
            IssueCmd::Ask(w) => {
                self.confirm = Some(w);
                cx.notify();
            }
            IssueCmd::FormLabel(l) => self.toggle_form_label(l, cx),
        }
    }

    /// The text fields on screen.
    pub fn fields(&self) -> Vec<Entity<Editor>> {
        let mut v = vec![self.search.clone()];
        v.extend(self.comment.clone());
        v.extend(self.form.iter().flat_map(|f| [f.title.clone(), f.body.clone()]));
        v.extend(self.start.as_ref().map(|s| s.branch.clone()));
        v
    }

    pub fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (k, mods) = (e.keystroke.key.as_str(), &e.keystroke.modifiers);
        let plain = !mods.control && !mods.alt && !mods.platform;
        if is_focused(&self.search, window, cx) {
            match k {
                "enter" if plain => {
                    let text = self.search.read(cx).text_string().trim().to_string();
                    self.filter(|q| q.text = text, cx);
                }
                "down" | "escape" if plain => window.focus(&self.focus),
                _ => return false,
            }
            return true;
        }
        if self.write_key(k, mods, window, cx) {
            return true;
        }
        if !self.focus.is_focused(window) {
            return false;
        }
        if k == "f" && mods.control && !mods.shift {
            window.focus(&self.search.read(cx).focus_handle(cx));
            cx.notify();
            return true;
        }
        if !plain {
            return false;
        }
        let at = self.shown.as_ref().and_then(|s| self.list.iter().position(|i| i.number == s.number)).unwrap_or(0);
        let last = self.list.len().saturating_sub(1);
        match k {
            "up" => self.select(at.saturating_sub(1), cx),
            "down" => self.select((at + 1).min(last), cx),
            "home" => self.select(0, cx),
            "end" => self.select(last, cx),
            "escape" if self.confirm.take().is_some() => cx.notify(),
            "escape" => cx.emit(HubEvent::FocusEditor),
            _ => return false,
        }
        true
    }

    // --- Rendering -------------------------------------------------------------------------

    fn menu_button(&self, id: &'static str, label: String, set: bool, items: fn(&Self) -> Vec<MenuItem>, cx: &mut Context<Self>) -> impl IntoElement {
        toggle(id, set)
            .max_w(px(150.))
            .child(div().min_w_0().one_line().child(label))
            .child(crate::icons::ui_icon("chevron-down", 12., Theme::text_dim()))
            .on_click(cx.listener(move |t, e: &ClickEvent, _, cx| cx.emit(HubEvent::Menu { at: e.position(), items: items(t) })))
    }

    fn state_items(&self) -> Vec<MenuItem> {
        IssueState::ALL.map(|s| MenuItem::choice(tr(s.label()), self.query.state == s, IssueCmd::State(s))).into()
    }

    fn label_items(&self) -> Vec<MenuItem> {
        let mut v = vec![MenuItem::choice(tr("Any label"), self.query.label.is_none(), IssueCmd::Label(None))];
        v.extend(self.labels.iter().map(|l| MenuItem::choice(&l.name, self.query.label.as_ref() == Some(&l.name), IssueCmd::Label(Some(l.name.clone())))));
        v
    }

    fn render_toolbar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let q = &self.query;
        let label = q.label.clone().unwrap_or_else(|| tr("Any label").into());
        let note = match &self.error {
            Some(e) if !self.list.is_empty() => (e.clone(), Theme::warning()),
            _ if self.loading => (tr("Loading…").to_string(), Theme::text_dim()),
            _ => (String::new(), Theme::text_dim()),
        };
        ui_kit::tool_header()
            .border_b_1()
            .border_color(Theme::divider())
            .child(tabs(HubTab::Issues, cx, |_, tab, cx| cx.emit(HubEvent::Tab(tab))))
            .child(
                ui_kit::editor_field(&self.search, tr("Search, then Enter"), is_focused(&self.search, window, cx), false, 22., cx)
                    .w(ui_px(190.))
                    .mr(px(4.)),
            )
            .child(self.menu_button("issues-state", tr(q.state.label()).into(), q.state != IssueState::Open, Self::state_items, cx))
            .child(self.menu_button("issues-label", label, q.label.is_some(), Self::label_items, cx))
            .child(
                toggle("issues-mine", q.mine)
                    .child(tr("Mine"))
                    .tooltip(tip(tr("Only the issues assigned to you")))
                    .on_click(cx.listener(|t, _, _, cx| t.filter(|q| q.mine = !q.mine, cx))),
            )
            .child(div().flex_1().min_w_0().px(px(8.)).one_line().text_size(ui_px(12.)).text_color(note.1).child(note.0))
            .child(
                ui_kit::header_action("issues-new")
                    .child(crate::icons::ui_icon("plus", 15., Theme::text_muted()))
                    .tooltip(tip(tr("New issue")))
                    .on_click(cx.listener(|t, _, w, cx| t.open_new(String::new(), String::new(), w, cx))),
            )
            .child(
                ui_kit::header_action("issues-refresh")
                    .child(crate::icons::ui_icon("rotate-cw", 14., Theme::text_muted()))
                    .tooltip(tip(tr("Refresh")))
                    .on_click(cx.listener(|t, _, _, cx| t.refresh(cx))),
            )
    }

    fn row(&self, i: usize, it: &Issue, now: u64, cx: &mut Context<Self>) -> AnyElement {
        let on = self.shown.as_ref().is_some_and(|s| s.number == it.number);
        let (_, icon, color) = look(it);
        let mut about = format!("#{} · {}", it.number, it.author);
        if !it.assignees.is_empty() {
            about.push_str(" → ");
            about.push_str(&it.assignees.join(", "));
        }
        div()
            .id(("issue-row", i))
            .w_full()
            .h(ui_px(ROW_H))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(9.))
            .cursor_pointer()
            .when(on, |d| d.bg(Theme::selection_row()))
            .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
            .child(crate::icons::ui_icon(icon, 16., color))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(div().one_line().text_size(ui_px(13.)).text_color(Theme::text()).child(it.title.clone()))
                    .child(div().one_line().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(about)),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(5.))
                    .child(div().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(ago_short(&it.updated, now)))
                    .child(div().flex().gap(px(3.)).h(px(7.)).children(it.labels.iter().take(5).map(|l| div().size(px(7.)).rounded_full().bg(gpui::rgb(l.color))))),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |t, _, w, cx| {
                    w.focus(&t.focus);
                    t.form = None;
                    t.select(i, cx);
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let body = match &self.error {
            Some(e) if self.list.is_empty() => note(e.clone()),
            _ if self.list.is_empty() => {
                let text = if self.loading {
                    mark("Loading…")
                } else if self.query == IssueQuery::default() {
                    mark("No open issues")
                } else {
                    mark("No issues match the filter")
                };
                note(tr(text).into())
            }
            _ => {
                let now = now();
                uniform_list(
                    "issue-rows",
                    self.list.len(),
                    cx.processor(move |t, range: std::ops::Range<usize>, _, cx| {
                        range.filter_map(|i| t.list.get(i).cloned().map(|it| t.row(i, &it, now, cx))).collect::<Vec<_>>()
                    }),
                )
                .size_full()
                .track_scroll(self.scroll.clone())
                .into_any_element()
            }
        };
        div()
            .id("issue-list")
            .track_focus(&self.focus)
            .flex_none()
            .w(gpui::relative(0.34))
            .min_w(px(230.))
            .max_w(px(440.))
            .h_full()
            .border_r_1()
            .border_color(Theme::divider())
            .child(body)
            .into_any_element()
    }

    fn close_items(&self) -> Vec<MenuItem> {
        let Some(number) = self.issue().map(|i| i.number) else { return Vec::new() };
        vec![
            MenuItem::new(tr("Close as Completed…"), true, IssueCmd::Ask(IssueWrite::Close { number, declined: false })),
            MenuItem::new(tr("Close as Not Planned…"), true, IssueCmd::Ask(IssueWrite::Close { number, declined: true })),
        ]
    }

    fn assign_items(&self) -> Vec<MenuItem> {
        let Some(i) = self.issue() else { return Vec::new() };
        let mut names: Vec<&String> = self.me.iter().chain(&i.assignees).chain(&self.people).collect();
        let mut seen = std::collections::HashSet::new();
        names.retain(|n| seen.insert(*n));
        if names.is_empty() {
            return vec![MenuItem::new(tr("Nobody can be assigned"), false, IssueCmd::Label(None))];
        }
        names
            .into_iter()
            .take(40)
            .map(|n| {
                let on = i.assignees.contains(n);
                MenuItem::choice(n, on, IssueCmd::Ask(IssueWrite::Assign { number: i.number, user: n.clone(), on: !on }))
            })
            .collect()
    }

    fn render_issue(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let empty = || div().flex_1().into_any_element();
        let (Some(s), Some(i)) = (&self.shown, self.issue()) else {
            return self.shown.as_ref().and_then(|s| s.error.clone()).map_or_else(empty, |e| div().flex_1().child(note(e)).into_any_element());
        };
        let (state, icon, color) = look(i);
        let number = i.number;
        let url = i.url.clone();
        let menu = |id: &'static str, label: &'static str, items: fn(&Self) -> Vec<MenuItem>, cx: &mut Context<Self>| {
            ui_kit::button(id, label, true, false)
                .h(ui_px(24.))
                .on_click(cx.listener(move |t, e: &ClickEvent, _, cx| cx.emit(HubEvent::Menu { at: e.position(), items: items(t) })))
        };
        let title = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .id("issue-title")
                    .flex_1()
                    .min_w_0()
                    .one_line()
                    .text_size(ui_px(14.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(Theme::text())
                    .tooltip(tip(i.title.clone()))
                    .child(i.title.clone()),
            )
            .child(
                ui_kit::header_action("issue-web")
                    .child(crate::icons::ui_icon("external-link", 14., Theme::text_muted()))
                    .tooltip(tip(tr("Open on GitHub")))
                    .on_click(move |_, _, cx| {
                        let _ = crate::links::open_url(cx, &url);
                    }),
            );
        // Below the title: beside it they would leave a small window three words of it.
        let actions = div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .when(i.open, |d| {
                d.child(ui_kit::button("issue-start", tr("Start Work…"), true, true).h(ui_px(24.)).on_click(cx.listener(|t, _, w, cx| t.open_start(w, cx))))
            })
            .child(ui_kit::button("issue-comment", tr("Comment"), true, false).h(ui_px(24.)).on_click(cx.listener(|t, _, w, cx| t.open_comment(w, cx))))
            .child(menu("issue-assign", tr("Assign"), Self::assign_items, cx))
            .child(if i.open {
                menu("issue-close", tr("Close"), Self::close_items, cx)
            } else {
                ui_kit::button("issue-reopen", tr("Reopen"), true, false).h(ui_px(24.)).on_click(cx.listener(move |t, _, _, cx| {
                    t.confirm = Some(IssueWrite::Reopen { number });
                    cx.notify();
                }))
            });
        let mut about = vec![format!("#{number}"), i.author.clone()];
        if let Some(d) = &s.detail {
            about.push(trf("opened {ago}", &[("ago", &ago(&d.created, now()))]));
            about.extend(Some(d.milestone.clone()).filter(|m| !m.is_empty()));
        }
        if !i.assignees.is_empty() {
            about.push(trf("assigned to {names}", &[("names", &i.assignees.join(", "))]));
        }
        let facts = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .text_size(ui_px(12.))
            .text_color(Theme::text_muted())
            .child(div().flex().flex_none().items_center().gap(px(4.)).text_color(color).child(crate::icons::ui_icon(icon, 13., color)).child(tr(state)))
            .child(div().min_w_0().one_line().child(about.join(" · ")))
            .children(i.labels.iter().map(label_chip));
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(div().flex_none().px(px(12.)).py(px(8.)).flex().flex_col().gap(px(5.)).border_b_1().border_color(Theme::divider()).child(title).child(actions))
            .child(self.render_texts(s, facts))
            .children(self.render_start(window, cx))
            .children(self.render_comment(window, cx))
            .into_any_element()
    }

    fn render_texts(&self, s: &Shown, facts: gpui::Div) -> AnyElement {
        let Some(d) = &s.detail else {
            return div().flex_1().px(px(12.)).py(px(8.)).child(facts).child(note(s.error.clone().unwrap_or_else(|| tr("Loading…").into()))).into_any_element();
        };
        let on_link: OnLink = Rc::new(|url, cx| {
            let _ = crate::links::open_url(cx, url);
        });
        let now = now();
        let mut texts = s.texts.iter();
        let body = texts.next().filter(|_| !d.body.trim().is_empty());
        let comments = d.comments.iter().zip(texts).map(|(c, text)| {
            div()
                .pt(px(10.))
                .border_t_1()
                .border_color(Theme::divider())
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .text_size(ui_px(12.))
                        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).text_color(Theme::text()).child(c.author.clone()))
                        .child(div().text_color(Theme::text_dim()).child(ago(&c.created, now))),
                )
                .child(text.render(on_link.clone()))
        });
        div()
            .id("issue-texts")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.detail_scroll)
            .child(
                div()
                    .px(px(12.))
                    .py(px(10.))
                    .max_w(px(820.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(facts)
                    .when(!d.pulls.is_empty(), |v| v.child(div().flex().flex_col().gap(px(3.)).children(d.pulls.iter().enumerate().map(|(i, p)| pull_row(i, p)))))
                    .child(match body {
                        Some(b) => b.render(on_link.clone()),
                        None => div().text_size(ui_px(13.)).text_color(Theme::text_dim()).child(tr("No description")).into_any_element(),
                    })
                    .children(comments),
            )
            .into_any_element()
    }
}

/// A filter that is on or off.
fn toggle(id: &'static str, on: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(ui_px(22.))
        .min_w_0()
        .px(px(7.))
        .flex()
        .items_center()
        .gap(px(3.))
        .rounded(px(4.))
        .cursor_pointer()
        .text_size(ui_px(12.5))
        .text_color(if on { Theme::text() } else { Theme::text_muted() })
        .when(on, |d| d.bg(Theme::selection_row()))
        .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
}

/// A pull request that mentions the issue.
fn pull_row(i: usize, p: &LinkedPull) -> AnyElement {
    let (state, color) = match (p.merged, p.open) {
        (true, _) => (tr("Merged"), Theme::accent()),
        (_, true) => (tr("Open"), Theme::run_passed()),
        _ => (tr("Closed"), Theme::text_muted()),
    };
    let url = p.url.clone();
    div()
        .id(("issue-pull", i))
        .flex()
        .items_center()
        .gap(px(6.))
        .cursor_pointer()
        .text_size(ui_px(12.5))
        .text_color(Theme::text_muted())
        .hover(|s| s.text_color(Theme::text()))
        .child(crate::icons::ui_icon("git-pull-request", 13., color))
        .child(div().flex_none().child(format!("#{}", p.number)))
        .child(div().min_w_0().one_line().child(p.title.clone()))
        .child(div().flex_none().text_color(color).child(state))
        .on_click(move |_, _, cx| {
            let _ = crate::links::open_url(cx, &url);
        })
        .into_any_element()
}

impl Render for IssuesModel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let right = if self.form.is_some() { self.render_new(window, cx) } else { self.render_issue(window, cx) };
        div()
            .id("issues-window")
            .size_full()
            .flex()
            .flex_col()
            .child(self.render_toolbar(window, cx))
            .child(div().flex_1().min_h_0().flex().child(self.render_list(cx)).child(right))
            .children(self.render_question(cx))
    }
}
