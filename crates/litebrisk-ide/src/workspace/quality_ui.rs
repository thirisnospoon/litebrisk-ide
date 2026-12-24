//! Code › Inspect Code…: the reports on the whole project next to its problems — unused code,
//! how much is typed, complex functions, files changed and repaired often, import cycles, a
//! newer Python. Each is worked out in the background
//! when its tab is first opened or ↻ is clicked, from the files and the unsaved text of open
//! editors, by the `quality` crate; the findings are rows of a [`ReportList`].

mod complexity;
mod cycles;
mod hot_spots;
mod seen;
mod typed;
mod unused;
mod upgrade;

use super::lsp_ui::NavPos;
use super::problems_ui::ProblemsTab;
use super::report_list::{Line, ReportEvent, ReportList};
use super::{BottomTool, Workspace};
use super::refactor_ui::plural;
use crate::diff_view::DiffView;
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Entity, FocusHandle, Subscription, Window};
use i18n::{mark, tr, trf};
use quality::Project;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Report {
    Unused,
    Typed,
    Complexity,
    HotSpots,
    Cycles,
    Upgrade,
}

pub(super) use seen::Watched;

impl Report {
    pub(super) const ALL: [Report; 6] = [Report::Unused, Report::Typed, Report::Complexity, Report::HotSpots, Report::Cycles, Report::Upgrade];

    pub(super) fn title(self) -> &'static str {
        match self {
            Report::Unused => mark("Unused Code"),
            Report::Typed => mark("Typed Code"),
            Report::Complexity => mark("Complexity"),
                Report::Typed => (typed::summary(q), self.seen_controls(cx)),
                Report::Cycles => (cycles::summary(q), Vec::new()),
                Report::HotSpots => (hot_spots::summary(q), self.hot_controls(cx)),
                _ => (complexity::summary(q), self.complexity_controls(cx)),
            },
            _ => (String::new(), Vec::new()),
        };
        let bar = div()
            .flex_none()
            .min_h(ui_px(30.))
            .px(px(12.))
            .py(px(2.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .text_size(ui_px(12.))
            .child(div().flex_1().min_w(ui_px(160.)).one_line().text_color(Theme::text_muted()).child(summary))
            .children(controls);
        let body = match self.quality.states.get(&r) {
            Some(State::Ready) if !self.quality.rows.is_empty() => {
                div().flex_1().min_h_0().children(self.quality.list.clone()).into_any_element()
            }
            Some(State::Ready) if r == Report::Cycles => ui_kit::empty_state("circle-check", tr("No Python files import each other in a circle").to_string()).into_any_element(),
            Some(State::Ready) => ui_kit::empty_state("circle-check", tr("Nothing found").to_string()).into_any_element(),
            Some(State::Failed(e)) => ui_kit::empty_state("triangle-alert", e.clone()).into_any_element(),
            Some(State::Running(_)) | None => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .child(super::packages_ui::spinner("report-spin"))
                .child(div().text_color(Theme::text_muted()).child(tr("Reading the project…")))
                .child(ui_kit::button("report-cancel", tr("Cancel"), true, false).on_click(cx.listener(move |this, _, _, cx| this.cancel_report(r, cx))))
                .into_any_element(),
        };
        div().flex_1().min_h_0().flex().flex_col().child(bar).child(body).into_any_element()
    }

    #[cfg(feature = "smoke")]
    pub(super) fn seen_shown(&self) -> Vec<(String, u64, bool)> {
        self.quality.typed.offers.shown()
    }

    #[cfg(feature = "smoke")]
    pub(super) fn add_seen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.annotate_seen(None, window, cx);
    }

    /// Move Import on the first import of `file` in the first circle.
    #[cfg(feature = "smoke")]
    pub(super) fn move_first_import(&mut self, file: &str, window: &mut Window, cx: &mut Context<Self>) {
        let step = self.quality.cycles.first().and_then(|c| c.steps.iter().position(|s| s.from == file));
        if let Some(s) = step {
            self.move_import(0, s, false, window, cx);
        }
    }

    #[cfg(feature = "smoke")]
    pub(super) fn report_lines<'a>(&self, cx: &'a gpui::App) -> &'a [Line] {
        self.quality.list.as_ref().map_or(&[], |l| l.read(cx).lines())
    }

    pub(super) fn report_running(&self, r: Report) -> bool {
        self.quality.running(r)
    }
}

/// Sees the first change of an editor: what was asked to go from it may be gone.
struct Watch {
    version: u64,
    _sub: Subscription,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_definition_is_found_where_it_is_now() {
        let text = "import os\n\n\nclass A:\n    def go(self):\n        pass\n\n\ndef go():\n    pass\n";
        assert_eq!(place_of(text, "A.go", 1, 0), (4, 8));
        assert_eq!(place_of(text, "go", 0, 0), (8, 4));
        assert_eq!(place_of(text, "gone", 3, 2), (3, 2));
        assert_eq!(place_of("def x(:\n", "go", 7, 1), (7, 1));
    }
}
