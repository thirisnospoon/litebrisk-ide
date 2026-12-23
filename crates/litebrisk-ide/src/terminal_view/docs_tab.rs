//! The Terminal tab that runs the commands of Markdown files.

use super::TerminalPanel;
use std::path::PathBuf;

impl TerminalPanel {
    /// The process of tab `id`'s shell while the tab is open with the shell `label`.
    pub fn shell_pid(&self, id: u64, label: &str) -> Option<u32> {
        self.tabs.iter().find(|t| t.id == id && t.shell == label)?.session.pid()
    }

    pub fn select_tab(&mut self, id: u64) {
        if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
            self.active = i;
        }
    }

    /// A new tab with shell `which` (an index into [`super::shells`]) in `dir`; its id. In a panel
    /// opened just for it (`first`) it takes the place of the first shell.
    pub fn new_docs_tab(&mut self, which: usize, dir: PathBuf, first: bool) -> Option<u64> {
        let old = self.tabs.first().map(|t| t.id).filter(|_| first);
        if first && which == 0 {
            return old;
        }
        let before = self.tabs.len();
        self.start_dir = Some(dir);
        self.new_tab_with(Some(which));
        if self.tabs.len() == before {
            return None;
        }
        if let Some(id) = old {
            self.close_tab_id(id);
        }
        self.active = self.tabs.len() - 1;
        self.tabs.last().map(|t| t.id)
    }
}
