//! The tool window buttons on the left and right edges: which there are, their order and
//! which are hidden (Settings `tool_button_order`, `hidden_tool_buttons`). A drag moves a
//! button within its group; a right click hides it, brings others back and restores the
//! defaults.

use super::menu_ui::Entry;
use super::{BottomTool, LeftTool, RIGHT_STRIPE_W, Tip, ToolSide, Workspace};
use crate::theme::{Theme, ui_px};
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window,
    div, prelude::*, px,
};
use i18n::{tr, trf};
use keymap::Action;
use settings::Settings;
use std::rc::Rc;

/// Where a button stands. It cannot leave its group: the group follows from the side the
/// tool window opens on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Group {
    LeftTop,
    LeftBottom,
    Right,
}

#[derive(Debug)]
struct ToolButton {
    /// The name in `settings.json`.
    id: &'static str,
    icon: &'static str,
    name: &'static str,
    action: Action,
    group: Group,
}

const fn tool(id: &'static str, icon: &'static str, name: &'static str, action: Action, group: Group) -> ToolButton {
    ToolButton { id, icon, name, action, group }
}

/// Every button, in the default order.
static TOOLS: [ToolButton; 19] = [
    tool("project", "project", "Project", Action::ToggleProjectWindow, Group::LeftTop),
    tool("commit", "commit", "Commit", Action::ToggleCommitWindow, Group::LeftTop),
    tool("structure", "structure", "Structure", Action::ToggleStructureWindow, Group::LeftTop),
    tool("bookmarks", "bookmarks", "Bookmarks", Action::ToggleBookmarksWindow, Group::LeftTop),
    tool("code_tours", "tours", "Code Tours", Action::ToggleToursWindow, Group::LeftTop),
    tool("python_console", "python-console", "Python Console", Action::TogglePythonConsole, Group::LeftBottom),
    tool("python_packages", "packages", "Python Packages", Action::TogglePythonPackages, Group::LeftBottom),
    tool("services", "services", "Services", Action::ToggleServicesWindow, Group::LeftBottom),
    tool("run", "run", "Run", Action::ToggleRunWindow, Group::LeftBottom),
    tool("terminal", "terminal", "Terminal", Action::ToggleTerminalWindow, Group::LeftBottom),
    tool("todo", "todo", "TODO", Action::ToggleTodoWindow, Group::LeftBottom),
    tool("pull_requests", "pulls", "Pull Requests", Action::TogglePullRequestsWindow, Group::LeftBottom),
    tool("endpoints", "endpoints", "Endpoints", Action::ToggleEndpointsWindow, Group::LeftBottom),
    tool("coverage", "coverage", "Coverage", Action::ToggleCoverageWindow, Group::LeftBottom),
    tool("profiler", "profiler", "Profiler", Action::ToggleProfilerWindow, Group::LeftBottom),
    tool("problems", "problems", "Problems", Action::ToggleProblemsWindow, Group::LeftBottom),
    tool("git", "git", "Git", Action::ToggleGitWindow, Group::LeftBottom),
    tool("database", "database", "Database", Action::ToggleDatabaseWindow, Group::Right),
    tool("plots", "plots", "Plots", Action::TogglePlotsWindow, Group::Right),
];

/// View › Tool Windows. Find and Debug have no button: a search and a debug session open them.
static WINDOWS: [Action; 21] = [
    Action::ToggleProjectWindow,
    Action::ToggleBookmarksWindow,
    Action::ToggleFindWindow,
    Action::ToggleRunWindow,
    Action::ToggleDebugWindow,
    Action::ToggleProblemsWindow,
    Action::ToggleStructureWindow,
    Action::ToggleServicesWindow,
    Action::ToggleGitWindow,
    Action::ToggleCommitWindow,
    Action::ToggleTerminalWindow,
    Action::ToggleCoverageWindow,
    Action::ToggleDatabaseWindow,
    Action::ToggleEndpointsWindow,
    Action::TogglePlotsWindow,
    Action::ToggleProfilerWindow,
    Action::TogglePullRequestsWindow,
    Action::TogglePythonConsole,
    Action::TogglePythonPackages,
    Action::ToggleTodoWindow,
    Action::ToggleToursWindow,
];

/// Whether View › Tool Windows has `a`.
#[cfg(test)]
pub(super) fn is_tool_window(a: Action) -> bool {
    WINDOWS.contains(&a)
}

/// The buttons in the saved order. One the saved order lacks (added by a later version)
/// comes after the button it follows by default.
fn arranged(order: &[String]) -> Vec<&'static ToolButton> {
    let mut out: Vec<&'static ToolButton> = Vec::with_capacity(TOOLS.len());
    for t in order.iter().filter_map(|id| TOOLS.iter().find(|t| t.id == id)) {
        if !out.iter().any(|o| o.id == t.id) {
            out.push(t);
        }
    }
    for (i, t) in TOOLS.iter().enumerate() {
        if !out.iter().any(|o| o.id == t.id) {
            let before = TOOLS[..i].iter().rev().find_map(|p| out.iter().position(|o| o.id == p.id));
            out.insert(before.map_or(0, |p| p + 1), t);
        }
    }
    out
}

/// The order after `id` is dropped on `onto`, whose place it takes; None when nothing moves.
fn moved(order: &[String], id: &str, onto: &str) -> Option<Vec<String>> {
    let mut v = arranged(order);
    let from = v.iter().position(|t| t.id == id)?;
    let to = v.iter().position(|t| t.id == onto)?;
    if from == to || v[from].group != v[to].group {
        return None;
    }
    let t = v.remove(from);
    v.insert(to, t);
    Some(v.iter().map(|t| t.id.to_string()).collect())
}

/// A tool window button while it is dragged along its strip.
#[derive(Clone)]
struct DraggedTool(&'static ToolButton);

impl gpui::Render for DraggedTool {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size(ui_px(30.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .bg(Theme::selection_row())
            .opacity(0.9)
            .map(crate::ui_kit::floating)
            .child(crate::icons::tool_icon(self.0.icon, 16., Theme::text()))
    }
}

impl Workspace {
    fn tool_open(&self, a: Action) -> bool {
        let bottom = |t| self.bottom == Some(t);
        match a {
            Action::ToggleProjectWindow => self.left == Some(LeftTool::Project),
            Action::ToggleCommitWindow => self.left == Some(LeftTool::Commit),
            Action::ToggleStructureWindow => self.left == Some(LeftTool::Structure),
            Action::ToggleBookmarksWindow => self.left == Some(LeftTool::Bookmarks),
            Action::ToggleToursWindow => self.left == Some(LeftTool::Tours),
            Action::TogglePythonConsole => bottom(BottomTool::PythonConsole),
            Action::TogglePythonPackages => bottom(BottomTool::Packages),
            Action::ToggleServicesWindow => bottom(BottomTool::Services),
            Action::ToggleRunWindow => bottom(BottomTool::Run),
            Action::ToggleTerminalWindow => bottom(BottomTool::Terminal),
            Action::ToggleTodoWindow => bottom(BottomTool::Todo),
            Action::TogglePullRequestsWindow => bottom(BottomTool::PullRequests),
            Action::ToggleEndpointsWindow => bottom(BottomTool::Endpoints),
            Action::ToggleCoverageWindow => bottom(BottomTool::Coverage),
            Action::ToggleProfilerWindow => bottom(BottomTool::Profiler),
            Action::ToggleProblemsWindow => bottom(BottomTool::Problems),
            Action::ToggleGitWindow => bottom(BottomTool::Git),
            Action::ToggleDatabaseWindow => self.db.open,
            Action::TogglePlotsWindow => self.plots.open,
            _ => false,
        }
    }

    /// Some buttons come only with something to show: a remote on GitHub or GitLab, routes, a report.
    fn tool_available(&self, a: Action, cx: &gpui::App) -> bool {
        match a {
            Action::TogglePullRequestsWindow => self.pulls.service.is_some(),
            Action::ToggleToursWindow => self.tours.shown(),
            Action::ToggleEndpointsWindow => self.web.index.as_ref().is_some_and(|i| !i.routes.is_empty()),
            Action::ToggleCoverageWindow => self.coverage.report(cx).is_some(),
            Action::ToggleProfilerWindow => self.profile.has_profile(cx),
            _ => true,
        }
    }

    /// View › Tool Windows: those this project has something to show in, also with a hidden button.
    pub(super) fn tool_window_entries(&self, cx: &gpui::App) -> Vec<Entry> {
        WINDOWS.iter().filter(|a| self.tool_available(**a, cx)).map(|a| self.action_entry(tr(self.action_title(*a)), *a, true, false)).collect()
    }

    /// The names of the open tool windows, for a saved layout.
    pub(super) fn open_tools(&self) -> Vec<String> {
        TOOLS.iter().filter(|t| self.tool_open(t.action)).map(|t| t.id.to_string()).collect()
    }

    /// Opens the tool windows named, as far as this project has them, and closes the others.
    pub(super) fn open_only(&mut self, ids: &[String], window: &mut Window, cx: &mut Context<Self>) {
        self.left = None;
        self.bottom = None;
        self.db.open = false;
        self.plots.open = false;
        for t in TOOLS.iter().filter(|t| ids.iter().any(|id| id == t.id)) {
            if self.tool_available(t.action, cx) {
                self.dispatch(t.action, window, cx);
            }
        }
    }

    fn tool_name(&self, t: &ToolButton) -> &'static str {
        if t.action == Action::TogglePullRequestsWindow { self.action_title(t.action) } else { t.name }
    }

    /// The buttons a strip draws. A hidden one shows while its tool window is open, so the
    /// window can be closed where it was opened.
    fn strip_tools(&self, s: &Settings, group: Group, cx: &gpui::App) -> Vec<&'static ToolButton> {
        arranged(&s.tool_button_order)
            .into_iter()
            .filter(|t| t.group == group && self.tool_available(t.action, cx))
            .filter(|t| !s.hidden_tool_buttons.iter().any(|h| h == t.id) || self.tool_open(t.action))
            .collect()
    }

    fn stripe_button(&self, t: &'static ToolButton, cx: &mut Context<Self>) -> AnyElement {
        let active = self.tool_open(t.action);
        let shortcut = self.resolver.keymap().shortcut_label(t.action).unwrap_or_default();
        let tooltip: SharedString = format!("{}  {shortcut}", tr(self.tool_name(t))).into();
        let button = div()
            .id(SharedString::from(format!("st-{}", t.id)))
            .w(px(30.))
            .h(ui_px(30.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.))
            .when(active && !crate::theme::floating(), |d| d.bg(Theme::selection_row()))
            .when(crate::theme::floating(), |d| d.size(ui_px(32.)).rounded(px(8.)))
            .when(active && crate::theme::floating(), |d| d.bg(Theme::text().opacity(0.14)))
            .when(!active, |d| d.hover(|s| s.bg(Theme::hover_row())))
            .active(|s| s.bg(Theme::press()))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                if active {
                    this.hide_tool_window(ToolSide::of(t.action), window, cx);
                } else {
                    this.dispatch_clicked(t.action, window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_strip_menu(Some(t), e.position, cx);
                }),
            )
            // Not over an open menu.
            .when(self.menu.is_none(), |d| d.tooltip(move |_window, cx| cx.new(|_| Tip(tooltip.clone())).into()))
            .child(crate::icons::tool_icon(t.icon, 16., if active { Theme::text() } else { Theme::text_muted() }))
            .map(|d| crate::ui_kit::pill_in(d, gpui::ElementId::Name(format!("pill-st-{}", t.id).into()), active, Theme::text().opacity(0.14)));
        // The drag lives on a wrapper, as for editor tabs: the pill's fade-in changes the
        // button's element id path, and GPUI would forget the pending drag.
        div()
            .id(SharedString::from(format!("st-dnd-{}", t.id)))
            .rounded(px(5.))
            .on_drag(DraggedTool(t), |d, _, _, cx| cx.new(|_| d.clone()))
            .can_drop(move |d, _, _| d.downcast_ref::<DraggedTool>().is_some_and(|d| d.0.group == t.group))
            .drag_over::<DraggedTool>(|s, _, _, _| s.bg(Theme::accent().opacity(0.3)))
            .on_drop(cx.listener(move |this, d: &DraggedTool, _, cx| this.move_tool_button(d.0.id, t.id, cx)))
            .child(button)
            .into_any_element()
    }

    fn strip(&self, id: &'static str, w: f32, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .w(px(w))
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .py(px(6.))
            .gap(px(4.))
            .bg(if crate::theme::floating() { Theme::frame() } else { Theme::panel() })
            .on_mouse_down(MouseButton::Right, cx.listener(|this, e: &MouseDownEvent, _, cx| this.open_strip_menu(None, e.position, cx)))
    }

    pub(super) fn render_left_stripe(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = settings::current();
        let top: Vec<_> = self.strip_tools(&s, Group::LeftTop, cx).into_iter().map(|t| self.stripe_button(t, cx)).collect();
        let bottom: Vec<_> = self.strip_tools(&s, Group::LeftBottom, cx).into_iter().map(|t| self.stripe_button(t, cx)).collect();
        self.strip("strip-left", 40., cx)
            .when(!crate::theme::floating(), |d| d.border_r_1().border_color(Theme::border()))
            .children(top)
            .child(div().flex_1())
            .children(bottom)
    }

    pub(super) fn render_right_stripe(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = settings::current();
        let tools: Vec<_> = self.strip_tools(&s, Group::Right, cx).into_iter().map(|t| self.stripe_button(t, cx)).collect();
        self.strip("strip-right", RIGHT_STRIPE_W, cx)
            .when(!crate::theme::floating(), |d| d.border_l_1().border_color(Theme::border()))
            .children(tools)
    }

    fn open_strip_menu(&mut self, on: Option<&'static ToolButton>, pos: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let mut v = Vec::new();
        if let Some(t) = on {
            v.push(Entry::Item {
                label: trf("Hide {name}", &[("name", tr(self.tool_name(t)))]),
                shortcut: String::new(),
                enabled: true,
                run: Rc::new(move |this, window, cx| this.show_tool_button(t, false, window, cx)),
            });
        }
        v.extend(self.tool_button_entries());
        self.open_menu(pos, v, cx);
    }

    /// Restore Defaults, then every button with a check mark when shown (the strips' own menu
    /// and View › Appearance › Tool Window Buttons).
    pub(super) fn tool_button_entries(&self) -> Vec<Entry> {
        let s = settings::current();
        // First, so a short window that scrolls the list still shows it.
        let mut v = vec![
            Entry::Item {
                label: tr("Restore Defaults").into(),
                shortcut: String::new(),
                enabled: !(s.tool_button_order.is_empty() && s.hidden_tool_buttons.is_empty()),
                run: Rc::new(|this, _, cx| {
                    this.edit_tool_buttons(
                        |s| {
                            s.tool_button_order.clear();
                            s.hidden_tool_buttons.clear();
                        },
                        cx,
                    )
                }),
            },
            Entry::Separator,
        ];
        v.extend(arranged(&s.tool_button_order).into_iter().map(|t| {
            let shown = !s.hidden_tool_buttons.iter().any(|h| h == t.id);
            Entry::Item {
                label: format!("{}{}", if shown { "✓ " } else { "   " }, tr(self.tool_name(t))),
                shortcut: self.resolver.keymap().shortcut_label(t.action).unwrap_or_default(),
                enabled: true,
                run: Rc::new(move |this, window, cx| this.show_tool_button(t, !shown, window, cx)),
            }
        }));
        v
    }

    /// Shows or hides a button; hiding it closes its tool window.
    fn show_tool_button(&mut self, t: &'static ToolButton, show: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_tool_buttons(
            |s| {
                s.hidden_tool_buttons.retain(|h| h != t.id);
                if !show {
                    s.hidden_tool_buttons.push(t.id.into());
                }
            },
            cx,
        );
        if !show && self.tool_open(t.action) {
            self.hide_tool_window(ToolSide::of(t.action), window, cx);
        }
    }

    fn move_tool_button(&mut self, id: &str, onto: &str, cx: &mut Context<Self>) {
        if let Some(order) = moved(&settings::current().tool_button_order, id, onto) {
            self.edit_tool_buttons(|s| s.tool_button_order = order, cx);
        }
    }

    fn edit_tool_buttons(&mut self, f: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        let mut s = settings::current();
        f(&mut s);
        settings::apply(&s);
        if let Err(e) = settings::save(&s) {
            self.status = trf("Cannot save settings: {error}", &[("error", &e.to_string())]);
        }
        cx.notify();
    }

    /// Smokes: the ids of the buttons drawn, group by group.
    #[cfg(feature = "smoke")]
    pub(super) fn strip_ids(&self, cx: &gpui::App) -> [Vec<&'static str>; 3] {
        let s = settings::current();
        [Group::LeftTop, Group::LeftBottom, Group::Right].map(|g| self.strip_tools(&s, g, cx).iter().map(|t| t.id).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(order: &[&str]) -> Vec<&'static str> {
        let order: Vec<String> = order.iter().map(|s| s.to_string()).collect();
        arranged(&order).iter().map(|t| t.id).collect()
    }

    fn mv(order: &[&str], id: &str, onto: &str) -> Option<Vec<String>> {
        moved(&order.iter().map(|s| s.to_string()).collect::<Vec<_>>(), id, onto)
    }

    #[test]
    fn default_order_and_ids_are_unique() {
        let all = ids(&[]);
        assert_eq!(all, TOOLS.iter().map(|t| t.id).collect::<Vec<_>>());
        assert_eq!(all.iter().collect::<std::collections::HashSet<_>>().len(), TOOLS.len());
    }

    #[test]
    fn saved_order_with_unknown_repeated_and_missing_ids() {
        let v = ids(&["commit", "gone", "project", "commit"]);
        assert_eq!(v.len(), TOOLS.len());
        // Structure follows Commit by default, so it comes right after it.
        assert_eq!(&v[..5], ["commit", "structure", "bookmarks", "code_tours", "python_console"]);
        assert_eq!(v.last(), Some(&"project"));
    }

    #[test]
    fn a_dropped_button_takes_the_place_of_the_one_under_it() {
        let down = mv(&[], "project", "structure").unwrap();
        assert_eq!(&down[..4], ["commit", "structure", "project", "bookmarks"]);
        let up = mv(&[], "git", "run").unwrap();
        let run = up.iter().position(|i| i == "run").unwrap();
        assert_eq!(up[run - 1], "git");
        assert_eq!(up.len(), TOOLS.len());
        // Moved back, the order is the default one again.
        let back: Vec<&str> = down.iter().map(String::as_str).collect();
        assert_eq!(mv(&back, "project", "commit").unwrap(), ids(&[]));
    }

    #[test]
    fn a_button_stays_in_its_group() {
        assert_eq!(mv(&[], "project", "git"), None);
        assert_eq!(mv(&[], "database", "project"), None);
        assert_eq!(mv(&[], "git", "git"), None);
    }
}
