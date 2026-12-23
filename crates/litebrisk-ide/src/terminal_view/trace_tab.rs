//! Run tabs without a process: a run from the Test History and an analyzed stack trace.

use super::{RunTab, Tab, TerminalPanel};
use i18n::tr;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

/// The files a stack trace names, by the paths it prints.
pub type TracePaths = HashMap<String, PathBuf>;

impl TerminalPanel {
    /// A tab that shows `text` and has nothing to run.
    pub(super) fn offline_tab(&mut self, name: String, kind: run::RunKind, text: &str) -> (Tab, RunTab) {
        let (cols, rows) = self.tabs.get(self.active).map(|t| t.session.size()).unwrap_or((120, 12));
        let session = terminal::Session::offline(text, cols, rows);
        let id = self.next_id;
        self.next_id += 1;
        let now = std::time::Instant::now();
        let run = RunTab {
            cfg: run::RunConfig { name: name.clone(), kind, ..Default::default() },
            name,
            cmd: run::Command { program: PathBuf::new(), args: Vec::new(), cwd: self.root.clone(), env: Default::default() },
            running: false,
            code: None,
            tests: None,
            started: now,
            ended: Some(now),
            pinned: false,
            auto_test: false,
            follower: None,
            stopped: false,
            raised: None,
            trace: None,
            notes: Default::default(),
        };
        (Tab { id, session, title: String::new(), number: 0, shell: String::new(), dir: self.root.clone(), run: None }, run)
    }

    /// Shows a stack trace with links to `paths`, in the tab of the last one unless that is
    /// pinned.
    pub fn open_trace(&mut self, text: &str, paths: TracePaths, cx: &mut gpui::Context<Self>) {
        let (mut tab, mut run) = self.offline_tab(tr("Stack Trace").into(), run::RunKind::Python, text);
        run.trace = Some(Rc::new(paths));
        tab.run = Some(run);
        let id = tab.id;
        match self.tabs.iter().position(|t| t.run.as_ref().is_some_and(|r| r.trace.is_some() && !r.pinned)) {
            Some(i) => {
                self.tabs[i] = tab;
                self.active = i;
            }
            None => {
                self.tabs.push(tab);
                self.active = self.tabs.len() - 1;
                self.trim_run_tabs();
            }
        }
        self.h_scroll = 0;
        self.look_at_output(id, true, cx);
    }

    /// The active tab shows a stack trace: its links.
    pub(super) fn active_trace(&self) -> Option<&Rc<TracePaths>> {
        self.tabs.get(self.active)?.run.as_ref()?.trace.as_ref()
    }
}
