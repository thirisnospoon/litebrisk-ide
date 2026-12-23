//! What changed since the user's last work here: others' commits, in the "Where you left off"
//! card (`welcome_back_ui`) and as a filter of the Git log. Read from what is in the repository;
//! fetching is a click of the user.

use super::{BottomTool, Workspace};
use crate::last_session::Session;
use gpui::Context;
use i18n::tr;

/// Without a break on record: a day.
const DAY: u64 = 24 * 60 * 60;

impl Workspace {
    /// When the work here stopped before the last break, seconds since 1970.
    pub(super) fn last_work(&self) -> i64 {
        self.welcome_back.since.unwrap_or_else(|| update::now().saturating_sub(DAY)) as i64
    }

    /// The Git log with others' commits since then.
    pub(super) fn show_others_commits(&mut self, cx: &mut Context<Self>) {
        self.bottom = Some(BottomTool::Git);
        self.set_log_news(Some(self.last_work()), cx);
    }

    /// The card's Fetch: asks the remote, then looks again.
    pub(super) fn fetch_news(&mut self, cx: &mut Context<Self>) {
        // Fetching runs what the repository's configuration names for its remotes.
        if !self.require_trust(cx) {
            return;
        }
        self.git_op(tr("Fetch"), |r| r.fetch_summary(), |this, cx| this.read_news(cx), cx);
    }

    fn read_news(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.welcome_back.card.as_ref().map(|c| c.at) else { return };
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move {
            let last = Session::load(&root).unwrap_or_default();
            crate::last_session::others(&root, &Session { at, ..last })
        });
        cx.spawn(async move |this, cx| {
            let news = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(c) = this.welcome_back.card.as_mut() {
                    c.others = news;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
