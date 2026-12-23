//! Shortcut hints: the third time the same action is started with the mouse, the status bar
//! names its shortcut. Once per action, and never for one whose shortcut was already used.
//! What was clicked and used is kept in `shortcut-hints.json` of the settings folder.

use super::Workspace;
use gpui::{Context, Window};
use i18n::tr;
use keymap::Action;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The click that brings the hint.
const CLICKS: u64 = 3;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Hints {
    clicks: BTreeMap<String, u64>,
    /// Actions that never get a hint (again).
    done: BTreeSet<String>,
}

fn state_path() -> PathBuf {
    platform::dirs::config_dir().join("shortcut-hints.json")
}

impl Hints {
    fn load(path: &Path) -> Self {
        let v: serde_json::Value = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self {
            clicks: v["clicks"].as_object().into_iter().flatten().filter_map(|(k, n)| Some((k.clone(), n.as_u64()?))).collect(),
            done: v["done"].as_array().into_iter().flatten().filter_map(|k| k.as_str().map(String::from)).collect(),
        }
    }

    fn save(&self, path: &Path) -> std::io::Result<()> {
        platform::fs::write_atomic(path, serde_json::json!({ "clicks": self.clicks, "done": self.done }).to_string().as_bytes())
    }

    /// What was read from the file, under what happened before it was read.
    fn merge(&mut self, saved: Self) {
        self.done.extend(saved.done);
        for (action, n) in saved.clicks {
            *self.clicks.entry(action).or_default() += n;
        }
        self.clicks.retain(|a, _| !self.done.contains(a));
    }

    /// `action`, which has a shortcut, was started with the mouse: whether to name it now.
    fn clicked(&mut self, action: &str) -> bool {
        if self.done.contains(action) {
            return false;
        }
        let n = self.clicks.entry(action.to_string()).or_default();
        *n += 1;
        *n >= CLICKS && self.finish(action)
    }

    /// `action` needs no hint any more; false if that was known.
    fn finish(&mut self, action: &str) -> bool {
        self.clicks.remove(action);
        self.done.insert(action.to_string())
    }
}

impl Workspace {
    pub(super) fn load_shortcut_hints(&self, cx: &mut Context<Self>) {
        let task = cx.background_executor().spawn(async { Hints::load(&state_path()) });
        cx.spawn(async move |this, cx| {
            let saved = task.await;
            let _ = this.update(cx, |this, _| this.shortcut_hints.merge(saved));
        })
        .detach();
    }

    fn save_shortcut_hints(&self, cx: &mut Context<Self>) {
        let hints = self.shortcut_hints.clone();
        // A state file that cannot be written only means that a hint may come twice.
        cx.background_executor().spawn(async move { hints.save(&state_path()) }).detach();
    }

    /// Starts an action whose button or menu item was clicked.
    pub(super) fn dispatch_clicked(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(action, window, cx);
        self.action_clicked(action, cx);
    }

    /// `action` was started with the mouse.
    pub(super) fn action_clicked(&mut self, action: Action, cx: &mut Context<Self>) {
        if !settings::current().shortcut_hints {
            return;
        }
        let Some(shortcut) = self.resolver.keymap().shortcut_label(action) else { return };
        let info = action.info();
        if self.shortcut_hints.done.contains(info.id) {
            return;
        }
        if self.shortcut_hints.clicked(info.id) {
            let hint = format!("{}: {shortcut}", tr(info.title).trim_end_matches(['.', '…']));
            // What the action itself has just reported stays readable.
            let news = self.status != self.status_log.last() && !self.status.trim().is_empty();
            self.status = if news { format!("{}  ·  {hint}", self.status) } else { hint };
        }
        self.save_shortcut_hints(cx);
        cx.notify();
    }

    /// `action` was started with its shortcut: the user knows it. `tapped`: a modifier pressed
    /// twice.
    pub(super) fn shortcut_used(&mut self, action: Action, tapped: bool, cx: &mut Context<Self>) {
        self.note_action(action, tapped, cx);
        if self.shortcut_hints.finish(action.info().id) {
            self.save_shortcut_hints(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_third_click_brings_the_hint_once() {
        let mut h = Hints::default();
        assert_eq!([(); 6].map(|_| h.clicked("Run")), [false, false, true, false, false, false]);
        assert!(!h.clicked("Debug"));
        assert!(h.clicks.contains_key("Debug") && !h.clicks.contains_key("Run"));
    }

    #[test]
    fn a_used_shortcut_needs_no_hint() {
        let mut h = Hints::default();
        h.clicked("Run");
        h.clicked("Run");
        assert!(h.finish("Run"));
        assert!(!h.finish("Run"));
        assert!(!h.clicked("Run"));
    }

    #[test]
    fn kept_in_a_file() {
        let path = std::env::temp_dir().join(format!("litebrisk-hints-{}.json", std::process::id()));
        let mut h = Hints::default();
        h.clicked("Run");
        h.finish("Stop");
        h.save(&path).unwrap();
        assert_eq!(Hints::load(&path), h);
        // Clicks from before the file was read count too.
        let mut early = Hints::default();
        early.clicked("Run");
        early.clicked("Stop");
        early.merge(Hints::load(&path));
        assert!(early.clicked("Run"));
        assert!(!early.clicks.contains_key("Stop"));
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(Hints::load(&path), Hints::default());
        let _ = std::fs::remove_file(&path);
        assert_eq!(Hints::load(&path), Hints::default());
    }
}
