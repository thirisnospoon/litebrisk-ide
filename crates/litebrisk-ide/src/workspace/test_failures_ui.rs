//! Failed tests in the code: the failures of the last test runs, kept until the test passes
//! or its results are cleared, and given to the editors of the files they happened in.

use super::run_marks_ui::norm;
use super::Workspace;
use crate::editor::test_failures::{FailedLine, FailedTest};
use crate::editor::Editor;
use crate::terminal_view::{TestFailure, TestsOutcome};
use gpui::{Context, Entity, Window};
use run::TestStatus;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// The failures by the name of the configuration that ran them last.
#[derive(Default)]
pub(super) struct TestFailures(Vec<(String, TestFailure)>);

/// `test_add`, or `[2-5]` for one parameter set, or the parameters of a subtest.
fn label(f: &TestFailure) -> String {
    let name = run::split_nodeid(&f.id).last().map(|n| n.to_string()).unwrap_or_default();
    if !f.error.label.is_empty() {
        return f.error.label.clone();
    }
    match name.find('[').filter(|_| name.ends_with(']')) {
        Some(i) => name[i..].to_string(),
        None => name,
    }
}

impl TestFailures {
    /// A run of `name` ended: what it ran replaces what was known, and so do tests it no
    /// longer has.
    fn take(&mut self, name: &str, complete: bool, results: &[(Option<std::path::PathBuf>, String, TestStatus)], failures: &[TestFailure]) {
        let ran: HashSet<&str> = results.iter().filter(|r| !matches!(r.2, TestStatus::Pending | TestStatus::Running)).map(|r| r.1.as_str()).collect();
        let known: HashSet<&str> = results.iter().map(|r| r.1.as_str()).collect();
        self.0.retain(|(n, f)| !ran.contains(f.id.as_str()) && !(complete && n == name && !known.contains(f.id.as_str())));
        self.0.extend(failures.iter().map(|f| (name.to_string(), f.clone())));
    }

    /// The failures on the lines of the file `path`.
    fn lines(&self, root: &Path, path: &Path) -> Vec<FailedLine> {
        let path = norm(path);
        let mut lines: Vec<FailedLine> = Vec::new();
        let mut at: HashMap<usize, usize> = HashMap::new();
        for (_, f) in &self.0 {
            for place in f.error.places(root, f.file.as_deref()) {
                if norm(&place.file) != path {
                    continue;
                }
                let line = place.line - 1;
                let i = *at.entry(line).or_insert_with(|| {
                    lines.push(FailedLine { line, code: place.code.clone(), tests: Vec::new() });
                    lines.len() - 1
                });
                let kind = &f.error.kind;
                let message = f.error.message.trim_end();
                // An assertion's message says what it is.
                let message = match (kind.as_str(), message.is_empty()) {
                    (_, true) => kind.clone(),
                    ("AssertionError" | "Failed", false) => message.to_string(),
                    _ => format!("{kind}: {message}"),
                };
                lines[i].tests.push(FailedTest { id: f.id.clone(), label: label(f), reason: f.error.reason(), message: message.into() });
            }
        }
        lines
    }
}

impl Workspace {
    pub(super) fn take_test_failures(&mut self, name: &str, stopped: bool, tests: &TestsOutcome, cx: &mut Context<Self>) {
        self.test_failures.take(name, !stopped, &tests.results, &tests.failures);
        self.push_all_test_failures(cx);
    }

    /// Clear All on a tab with test results, or the tab was closed.
    pub(super) fn clear_test_failures(&mut self, name: &str, cx: &mut Context<Self>) {
        self.test_failures.0.retain(|(n, _)| n != name);
        self.push_all_test_failures(cx);
    }

    fn push_all_test_failures(&self, cx: &mut Context<Self>) {
        let editors: Vec<_> = self.editors().cloned().collect();
        for ed in editors {
            self.push_test_failures(&ed, cx);
        }
    }

    pub(super) fn push_test_failures(&self, ed: &Entity<Editor>, cx: &mut Context<Self>) {
        let Some(path) = ed.read(cx).path.clone() else { return };
        let lines = self.test_failures.lines(&self.root, &path);
        ed.update(cx, |e, cx| e.set_test_failures(lines, cx));
    }

    /// Rerun Test on a failure in the code.
    pub(super) fn rerun_failed_test(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cfg) = self.test_failures.0.iter().find(|(_, f)| f.id == id).map(|(_, f)| f.cfg.clone()) else { return };
        self.launch_context(cfg, false, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use run::test_error::{Frame, TestError};

    fn failure(id: &str, line: usize) -> TestFailure {
        let root = std::env::temp_dir();
        let frames = vec![Frame { file: root.join("test_a.py"), line, name: String::new(), code: String::new() }];
        let error = TestError { kind: "ValueError".into(), message: "bad".into(), frames, ..Default::default() };
        TestFailure { id: id.into(), file: Some(root.join("test_a.py")), error: Box::new(error), cfg: Default::default() }
    }

    fn ran(id: &str, status: TestStatus) -> (Option<std::path::PathBuf>, String, TestStatus) {
        (None, id.into(), status)
    }

    #[test]
    fn failures_go_when_the_test_passes_or_is_gone() {
        let ids = |f: &TestFailures| f.0.iter().map(|(_, f)| f.id.clone()).collect::<Vec<_>>();
        let mut f = TestFailures::default();
        f.take("all", true, &[ran("t::a", TestStatus::Failed), ran("t::b", TestStatus::Failed)], &[failure("t::a", 1), failure("t::b", 2)]);
        // One of them alone, under another configuration.
        f.take("a", true, &[ran("t::a", TestStatus::Passed)], &[]);
        assert_eq!(ids(&f), ["t::b"]);
        // A run that did not reach it says nothing about it.
        f.take("all", true, &[ran("t::a", TestStatus::Passed), ran("t::b", TestStatus::Pending)], &[]);
        assert_eq!(ids(&f), ["t::b"]);
        f.take("all", false, &[ran("t::a", TestStatus::Passed)], &[]);
        assert_eq!(ids(&f), ["t::b"]);
        // It was renamed.
        f.take("all", true, &[ran("t::a", TestStatus::Passed)], &[]);
        assert!(ids(&f).is_empty());
    }

    #[test]
    fn parameter_sets_share_a_line() {
        let root = std::env::temp_dir();
        let mut f = TestFailures::default();
        let results = [ran("t::p[1]", TestStatus::Failed), ran("t::p[2]", TestStatus::Failed)];
        f.take("all", true, &results, &[failure("t::p[1]", 3), failure("t::p[2]", 3)]);
        let lines = f.lines(&root, &root.join("test_a.py"));
        assert_eq!(lines.len(), 1);
        assert_eq!((lines[0].line, lines[0].tests.iter().map(|t| t.label.as_str()).collect::<Vec<_>>()), (2, vec!["[1]", "[2]"]));
        assert_eq!(lines[0].tests[0].message, "ValueError: bad");
        assert!(f.lines(&root, &root.join("test_b.py")).is_empty());
    }
}
