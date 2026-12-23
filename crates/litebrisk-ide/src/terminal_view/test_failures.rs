//! The failed tests of a finished run, for the lines of the code they failed on.

use super::{RunEvent, RunTab, TerminalPanel};
use gpui::Context;
use run::pytest::{split_run, Repeat};
use run::test_error::TestError;
use run::{RunConfig, TestStatus};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub struct TestFailure {
    pub id: String,
    /// The test's file.
    pub file: Option<PathBuf>,
    pub error: Box<TestError>,
    /// Runs this test alone, the way it ran.
    pub cfg: RunConfig,
}

/// Failures of one run that are shown in the code; the Run window has all of them.
const MAX_FAILURES: usize = 500;
/// Characters of a message that are kept.
const MAX_MESSAGE: usize = 8000;

/// The temporary configuration that runs node `i` of `run`'s tests on its own (a test, one
/// parameter set, a class, a module).
pub(super) fn node_config(root: &Path, run: &RunTab, i: usize) -> Option<RunConfig> {
    let f = run.tests.as_ref()?.tree();
    let n = f.tree.nodes.get(i)?;
    if i == 0 {
        let mut cfg = run.cfg.clone();
        Repeat::forget(&mut cfg.env);
        return Some(cfg);
    }
    // One run of a repeated test: the test.
    let parts = run::split_nodeid(split_run(&n.id).0);
    let mut file = n.file.clone().or_else(|| f.tree.rootdir.as_ref().map(|d| d.join(parts[0])))?;
    if !file.is_absolute() {
        file = run.cmd.cwd.join(file);
    }
    // A parameter group's id is `file::test_x`; a parameter set's `file::test_x[2]`.
    let scope: Vec<String> = parts[1..].iter().map(|s| s.to_string()).collect();
    let mut cfg = RunConfig::for_tests_with(root, &file, &scope, run.cfg.kind);
    cfg.working_directory = run::relativize(root, &run.cmd.cwd);
    cfg.interpreter = run.cfg.interpreter.clone();
    cfg.env = run.cfg.env.clone();
    Repeat::forget(&mut cfg.env);
    cfg.env_files = run.cfg.env_files.clone();
    cfg.interpreter_options = run.cfg.interpreter_options.clone();
    Some(cfg)
}

/// The failed tests with what failed them; of a repeated test the first failure.
pub(super) fn failures(root: &Path, run: &RunTab) -> Vec<TestFailure> {
    let Some(tests) = &run.tests else { return Vec::new() };
    let failed: Vec<(usize, String, Option<PathBuf>, Box<TestError>)> = {
        let f = tests.tree();
        let nodes = f.tree.nodes.iter().enumerate();
        let failed = nodes.filter(|(_, n)| n.is_test && matches!(n.status, TestStatus::Failed | TestStatus::Error));
        let mut seen = HashSet::new();
        let failed = failed.filter_map(|(i, n)| Some((i, split_run(&n.id).0.to_string(), n.file.clone(), n.error.clone()?)));
        failed.filter(|f| seen.insert(f.1.clone())).take(MAX_FAILURES).collect()
    };
    let shown = failed.into_iter().filter_map(|(i, id, file, mut error)| {
        if let Some((at, _)) = error.message.char_indices().nth(MAX_MESSAGE) {
            error.message.truncate(at);
            error.message.push('…');
        }
        Some(TestFailure { id, file, error, cfg: node_config(root, run, i)? })
    });
    shown.collect()
}

impl TerminalPanel {
    /// [`node_config`] of the active tab.
    pub fn node_config(&self, i: usize) -> Option<RunConfig> {
        node_config(&self.root, self.tabs.get(self.active)?.run.as_ref()?, i)
    }

    /// The user cleared the results of tab `i`, or is closing it: they leave the code too.
    pub(super) fn test_results_cleared(&self, i: usize, cx: &mut Context<Self>) {
        if let Some(r) = self.tabs.get(i).and_then(|t| t.run.as_ref()).filter(|r| r.tests.is_some()) {
            cx.emit(RunEvent::TestResultsCleared(r.name.clone()));
        }
    }

    /// Closes tab `id` at the user's request.
    pub(super) fn close_tab_clicked(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
            self.test_results_cleared(i, cx);
        }
        self.close_tab_id(id);
    }
}
