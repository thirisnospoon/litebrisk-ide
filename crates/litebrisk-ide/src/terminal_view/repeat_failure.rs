//! "Run Again and Stop Here": a link under the traceback of a Python run that ended with an
//! exception and under the report of a failed test, and an entry in the test's context menu.

use super::tests_view::{node_location, TestsView};
use super::{is_python, RunEvent, TerminalPanel};
use gpui::prelude::*;
use gpui::{div, px, Context, Pixels, Point};
use i18n::tr;
use run::failure::{raised, Raised};
use run::pytest::TestStatus;
use run::RunKind;
use std::path::PathBuf;

/// The target of the link in the console. A program can print one too: a click then repeats
/// that program's own failure, or does nothing.
const LINK: &str = "litebrisk:repeat-failure";

/// Characters of a test's report that are read: this happens each time the window is drawn.
const MAX_REPORT: usize = 20_000;

/// What to debug until it fails again.
#[derive(Clone)]
pub struct FailureToRepeat {
    pub cfg: run::RunConfig,
    /// One test of a run: its configuration is a temporary one.
    pub test: bool,
    /// What the output said about the exception.
    pub exception: Raised,
}

/// What the context menu of a node of the test tree offers.
#[derive(Clone)]
pub struct TestMenu {
    pub at: Point<Pixels>,
    pub name: String,
    pub run: Option<run::RunConfig>,
    pub failure: Option<FailureToRepeat>,
    /// The id of a Python test that failed.
    pub failed: Option<String>,
    pub source: Option<(PathBuf, usize)>,
}

/// The exception a run that is not a tree of tests ended with. A shell command (Before
/// launch) and Node.js have no Python debugger.
pub(super) fn raised_by_run(cfg: &run::RunConfig, cmd: &run::Command, output: &str) -> Option<Raised> {
    let python = is_python(&cmd.program) || run::ssh::is_remote(cmd) && !cfg.kind.is_node();
    (python && !cfg.kind.is_tests()).then(|| raised(output)).flatten()
}

/// The link for the console, under the traceback.
pub(super) fn console_link() -> String {
    format!("\r\n\x1b[0;94m\x1b]8;;{LINK}\x1b\\{}\x1b]8;;\x1b\\\x1b[0m", tr("Run Again and Stop Here"))
}

impl TerminalPanel {
    /// What Run Again and Stop Here would do now: the failure of the selected test, or of the
    /// run in the active tab.
    pub fn failure_to_repeat(&self) -> Option<FailureToRepeat> {
        let r = self.tabs.get(self.active)?.run.as_ref().filter(|r| !r.running)?;
        match &r.tests {
            Some(t) => self.failed_test(t, t.selected),
            None => Some(FailureToRepeat { cfg: r.cfg.clone(), test: false, exception: r.raised.clone()? }),
        }
    }

    /// The failure of node `i` when it is a test that raised something. A doctest compares
    /// output: nothing is raised in the user's code.
    fn failed_test(&self, t: &TestsView, i: usize) -> Option<FailureToRepeat> {
        let r = self.tabs.get(self.active)?.run.as_ref().filter(|r| !r.running)?;
        if !matches!(r.cfg.kind, RunKind::Pytest | RunKind::Unittest) {
            return None;
        }
        let exception = {
            let feed = t.tree();
            let node = feed.tree.nodes.get(i).filter(|n| n.is_test && matches!(n.status, TestStatus::Failed | TestStatus::Error))?;
            // The end of a long report names the exception.
            let from = node.message.char_indices().rev().nth(MAX_REPORT).map_or(0, |(i, _)| i);
            raised(&node.message[from..])?
        };
        Some(FailureToRepeat { cfg: self.node_config(i)?, test: true, exception })
    }

    /// What a click on a hyperlink of the console does when the link is ours.
    pub(super) fn repeat_link(&self, uri: &str) -> Option<Option<RunEvent>> {
        (uri == LINK).then(|| Some(RunEvent::RepeatFailure(Box::new(self.failure_to_repeat()?))))
    }

    /// The id of node `i`, without the number of a repeated run, when it is a Python test that failed.
    fn failed_id(&self, t: &TestsView, i: usize) -> Option<String> {
        let r = self.tabs.get(self.active)?.run.as_ref().filter(|r| !r.running && !r.cfg.kind.is_node())?;
        let feed = t.tree();
        let node = feed.tree.nodes.get(i).filter(|n| r.tests.is_some() && n.is_test && matches!(n.status, TestStatus::Failed | TestStatus::Error))?;
        Some(run::pytest::split_run(&node.id).0.to_string())
    }

    /// What Changed Since It Passed under a failed test's report.
    pub(super) fn render_compare_link(&self, t: &TestsView, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let id = self.failed_id(t, t.selected)?;
        let link = div()
            .id("compare-good-run")
            .text_color(super::hsla(super::link_color()))
            .underline()
            .cursor_pointer()
            .child(tr("What Changed Since It Passed"))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(RunEvent::CompareWithGoodRun(id.clone()))));
        Some(div().min_h(px(super::CELL_H)).flex().child(link).into_any_element())
    }

    /// The link under a failed test's report.
    pub(super) fn render_repeat_link(&self, t: &TestsView, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let failure = self.failed_test(t, t.selected).filter(|_| settings::repeat_failure())?;
        let link = div()
            .id("repeat-failure")
            .text_color(super::hsla(super::link_color()))
            .underline()
            .cursor_pointer()
            .child(tr("Run Again and Stop Here"))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(RunEvent::RepeatFailure(Box::new(failure.clone())))));
        Some(div().min_h(px(super::CELL_H)).flex().child(link).into_any_element())
    }

    /// Right click on node `i` of the test tree.
    pub(super) fn test_menu(&mut self, i: usize, at: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(t) = self.tests_mut() {
            t.selected = i;
        }
        let Some(t) = self.tests() else { return };
        let (name, source) = {
            let f = t.tree();
            let Some(n) = f.tree.nodes.get(i) else { return };
            (n.name.clone(), node_location(&f.tree, i))
        };
        let menu = TestMenu { at, name, run: self.node_config(i), failure: self.failed_test(t, i), failed: self.failed_id(t, i), source };
        cx.emit(RunEvent::TestMenu(Box::new(menu)));
        cx.notify();
    }
}
