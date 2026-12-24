//! What the Services tool window (Run Dashboard) needs from the Run window: every Run tab
//! with its status, and Stop / select by tab.

use super::TerminalPanel;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct RunInfo {
    pub id: u64,
    pub name: String,
    pub running: bool,
    /// Exit code; `None` while running or when it was killed.
    pub code: Option<i32>,
    /// Run time so far, or until it finished.
    pub elapsed: Duration,
    /// pytest: the summary line ("Tests passed: 3").
    pub tests: Option<String>,
    pub active: bool,
}

impl TerminalPanel {
    /// Every Run tab, in tab order.
    pub fn runs_info(&self) -> Vec<RunInfo> {
        self.tabs
            .iter()
            .enumerate()
            .filter_map(|(i, t)| {
                let r = t.run.as_ref().filter(|r| r.trace.is_none())?;
                Some(RunInfo {
                    id: t.id,
                    name: r.name.clone(),
                    running: r.running,
                    code: r.code,
                    elapsed: r.ended.unwrap_or_else(std::time::Instant::now).duration_since(r.started),
                    tests: r.tests.as_ref().filter(|t| t.finished).map(|t| t.tree().tree.summary(true)),
                    active: i == self.active,
                })
            })
            .collect()
    }

    /// The running runs: tab, name and process id.
    pub fn running_pids(&self) -> Vec<(u64, String, u32)> {
        let running = self.tabs.iter().filter(|t| t.run.as_ref().is_some_and(|r| r.running));
        running.filter_map(|t| Some((t.id, t.label(), t.session.pid()?))).collect()
    }

    /// The shells of the Terminal's tabs; a tab whose shell has ended is closed.
    pub fn shell_pids(&self) -> Vec<(String, u32)> {
        self.tabs.iter().filter(|t| t.run.is_none()).filter_map(|t| Some((t.label(), t.session.pid()?))).collect()
    }

    /// Show a tab (Services selects it to show its console).
    pub fn select_run(&mut self, id: u64) -> bool {
        match self.tabs.iter().position(|t| t.id == id) {
            Some(i) => {
                self.active = i;
                true
            }
            None => false,
        }
    }

    /// The end of what the run of tab `id` printed.
    pub fn last_output(&self, id: u64) -> String {
        self.tabs.iter().find(|t| t.id == id).map(|t| t.session.last_lines(run::failure::TAIL)).unwrap_or_default()
    }

    /// Whether the run of tab `id` is still running.
    pub fn is_run_alive(&self, id: u64) -> bool {
        self.tabs.iter().any(|t| t.id == id && t.run.as_ref().is_some_and(|r| r.running))
    }

    /// Some run is still running.
    pub fn any_running(&self) -> bool {
        self.tabs.iter().any(|t| t.run.as_ref().is_some_and(|r| r.running))
    }

    /// A run of configuration `name` is still running.
    pub fn running_named(&self, name: &str) -> bool {
        self.tabs.iter().any(|t| t.run.as_ref().is_some_and(|r| r.running && r.name == name))
    }

    /// Stop every running run of configuration `name` ("Stop and Rerun").
    pub fn stop_named(&mut self, name: &str) {
        for t in self.tabs.iter_mut().filter(|t| t.run.as_ref().is_some_and(|r| r.running && r.name == name)) {
            t.stop_run();
        }
        self.stop_members();
    }

    /// Stop one tab's process.
    pub fn stop_run(&mut self, id: u64) -> bool {
        let Some(t) = self.tabs.iter_mut().find(|t| t.id == id && t.run.as_ref().is_some_and(|r| r.running)) else { return false };
        t.stop_run();
        self.stop_members();
        true
    }
}
