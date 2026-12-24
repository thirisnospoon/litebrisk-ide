//! Run tabs without a process: a run from the Test History and an analyzed stack trace.

use super::{RunTab, Tab, TerminalPanel};
use i18n::tr;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

/// The files a stack trace names, by the paths it prints.
pub type TracePaths = HashMap<String, PathBuf>;

pub struct RunningProcess {
    pub name: String,
    pub pid: u32,
    pub cmd: run::Command,
}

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
            common: None,
            notes: Default::default(),
            _files: Default::default(),
        };
        (Tab { id, session, title: String::new(), number: 0, shell: String::new(), dir: self.root.clone(), run: None }, run)
    }

    /// Shows a stack trace with links to `paths`, in the tab of the last one unless that is
    /// pinned.
    pub fn open_trace(&mut self, text: &str, paths: TracePaths, cx: &mut gpui::Context<Self>) {
        let id = self.open_places(tr("Stack Trace"), text, paths);
        self.look_at_output(id, true, cx);
    }

    /// The same for any text with places in files, in a tab called `name`, whose id it returns.
    pub fn open_places(&mut self, name: &str, text: &str, paths: TracePaths) -> u64 {
        let (mut tab, mut run) = self.offline_tab(name.into(), run::RunKind::Python, text);
        let id = tab.id;
        run.trace = Some(Rc::new(paths));
        tab.run = Some(run);
        match self.tabs.iter().position(|t| t.run.as_ref().is_some_and(|r| r.trace.is_some() && !r.pinned && r.name == name)) {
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
        id
    }

    /// Shows the first lines of the active tab instead of the last.
    pub fn show_start(&self) {
        if let Some(t) = self.tabs.get(self.active) {
            t.session.scroll(1 << 30);
        }
    }

    /// The program of a Run tab while it runs on this computer.
    pub fn running_process(&self, id: u64) -> Option<RunningProcess> {
        let t = self.tabs.iter().find(|t| t.id == id)?;
        let r = t.run.as_ref().filter(|r| r.running)?;
        Some(RunningProcess { name: r.name.clone(), pid: t.session.pid()?, cmd: r.cmd.clone() })
    }

    pub fn active_id(&self) -> Option<u64> {
        self.tabs.get(self.active).map(|t| t.id)
    }

    /// The whole text of a tab.
    pub fn text_of(&self, id: u64) -> Option<String> {
        self.tabs.iter().find(|t| t.id == id).map(|t| t.session.text())
    }

    /// The active tab shows a stack trace: its links.
    pub(super) fn active_trace(&self) -> Option<&Rc<TracePaths>> {
        self.tabs.get(self.active)?.run.as_ref()?.trace.as_ref()
    }
}
