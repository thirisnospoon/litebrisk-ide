//! Shortcut hints: the third time the same action is started with the mouse, a small balloon
//! names its shortcut. At most one a day, never while the user types, debugs or presents, and
//! never again for an action whose shortcut was used or that was declined. What was clicked and
//! used is kept in `shortcut-hints.json` of the settings folder.

use super::update_ui::button;
use super::Workspace;
use crate::theme::{ui_px, Theme};
use gpui::prelude::*;
use gpui::{div, px, Context, Window};
use i18n::{tr, trf};
use keymap::Action;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The click that brings the hint.
const CLICKS: u64 = 3;
/// Between two hints, in seconds.
const PAUSE: u64 = 24 * 60 * 60;
/// A key pressed this long ago still counts as typing.
const TYPING: Duration = Duration::from_secs(3);
/// The balloon goes by itself.
const SHOWN: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Hints {
    clicks: BTreeMap<String, u64>,
    /// Actions that never get a hint (again).
    done: BTreeSet<String>,
    /// When the last hint came, in seconds since 1970.
    last: u64,
}

/// The balloon, and what decides whether it may come now.
#[derive(Default)]
pub(super) struct Trainer {
    balloon: Option<(Action, String)>,
    /// Counts the balloons: the timer of an earlier one leaves a later one alone.
    count: u64,
    last_key: Option<Instant>,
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
            last: v["last"].as_u64().unwrap_or(0),
        }
    }

    fn save(&self, path: &Path) -> std::io::Result<()> {
        platform::fs::write_atomic(path, serde_json::json!({ "clicks": self.clicks, "done": self.done, "last": self.last }).to_string().as_bytes())
    }

    /// What was read from the file, under what happened before it was read.
    fn merge(&mut self, saved: Self) {
        self.done.extend(saved.done);
        self.last = self.last.max(saved.last);
        for (action, n) in saved.clicks {
            *self.clicks.entry(action).or_default() += n;
        }
        self.clicks.retain(|a, _| !self.done.contains(a));
    }

    /// `action`, which has a shortcut, was started with the mouse: whether to name it now.
    /// When this is no moment for it (`quiet`), a later click brings it.
    fn clicked(&mut self, action: &str, quiet: bool, now: u64) -> bool {
        if self.done.contains(action) {
            return false;
        }
        let n = self.clicks.entry(action.to_string()).or_default();
        *n += 1;
        // A clock set back must not silence the hints for years.
        let rested = now < self.last || now - self.last >= PAUSE;
        if *n < CLICKS || quiet || !rested {
            return false;
        }
        self.clicks.remove(action);
        self.last = now;
        true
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
        let id = action.info().id;
        if self.shortcut_hints.done.contains(id) {
            return;
        }
        let typing = self.trainer.last_key.is_some_and(|t| t.elapsed() < TYPING);
        let quiet = typing || self.zen_on() || self.debug.read(cx).is_live() || !self.room_for_shortcut_balloon();
        if self.shortcut_hints.clicked(id, quiet, update::now()) {
            self.trainer.balloon = Some((action, shortcut));
            self.trainer.count += 1;
            let mine = self.trainer.count;
            let timer = cx.background_executor().timer(SHOWN);
            cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |this, cx| {
                    if this.trainer.count == mine && this.trainer.balloon.take().is_some() {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        self.save_shortcut_hints(cx);
        cx.notify();
    }

    /// A key was pressed: no balloon stays in the way of typing.
    pub(super) fn shortcut_hint_typing(&mut self) {
        self.trainer.last_key = Some(Instant::now());
        self.trainer.balloon = None;
    }

    /// Nothing else asks for attention.
    fn room_for_shortcut_balloon(&self) -> bool {
        !(self.support_balloon
            || self.trust_balloon
            || self.update.balloon
            || self.update.dialog
            || self.about
            || self.install_offer.is_some()
            || self.setup_offered()
            || self.startup.busy()
            || self.toast.is_some()
            || self.settings_dialog.is_some()
            || self.first_run.is_some()
            || self.popup.is_some())
    }

    #[cfg(feature = "smoke")]
    pub(super) fn shortcut_balloon(&self) -> Option<(Action, String)> {
        self.trainer.balloon.clone()
    }

    pub(super) fn render_shortcut_balloon(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (action, shortcut) = self.trainer.balloon.clone().filter(|_| self.room_for_shortcut_balloon())?;
        let title = tr(action.info().title).trim_end_matches(['.', '…']).to_string();
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.trainer.balloon = None;
            cx.notify();
        };
        Some(
            div()
                .id("shortcut-balloon")
                .occlude()
                .absolute()
                .bottom(ui_px(28.) + px(12.))
                .right(super::toast_right())
                .w(ui_px(360.))
                .p(px(12.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .rounded(px(8.))
                .bg(Theme::panel())
                .border_1()
                .border_color(Theme::divider())
                .map(crate::ui_kit::floating)
                .text_size(ui_px(13.))
                .text_color(Theme::text())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().flex_1().min_w_0().child(trf("{action} has a shortcut", &[("action", &title)])))
                        .child(
                            div()
                                .flex_none()
                                .px(px(7.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .border_1()
                                .border_color(Theme::border())
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(shortcut),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .justify_end()
                        .gap(px(8.))
                        .child(button("shortcut-off", tr("Turn Off Hints"), false).on_click(cx.listener(move |this, _, _, cx| {
                            let mut s = settings::current();
                            s.shortcut_hints = false;
                            settings::apply(&s);
                            if let Err(e) = settings::save(&s) {
                                this.status = trf("Cannot save the settings: {error}", &[("error", &e.to_string())]);
                            }
                            close(this, cx);
                        })))
                        .child(button("shortcut-never", tr("Don't Show Again"), false).on_click(cx.listener(move |this, _, _, cx| {
                            this.shortcut_hints.finish(action.info().id);
                            this.save_shortcut_hints(cx);
                            close(this, cx);
                        })))
                        .child(button("shortcut-ok", tr("Got It"), true).on_click(cx.listener(move |this, _, _, cx| close(this, cx)))),
                )
                .into_any_element(),
        )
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

    const NOW: u64 = 1_800_000_000;

    #[test]
    fn the_third_click_brings_the_hint_and_one_a_day() {
        let mut h = Hints::default();
        assert_eq!([(); 6].map(|_| h.clicked("Run", false, NOW)), [false, false, true, false, false, false]);
        assert_eq!([(); 3].map(|_| h.clicked("Debug", false, NOW + 60)), [false; 3]);
        // The next day the next click brings what waited.
        assert!(h.clicked("Debug", false, NOW + PAUSE));
        assert!(!h.clicked("Run", false, NOW + PAUSE + 60));
        // A clock that was set back.
        assert!(h.clicked("Run", false, 5));
    }

    #[test]
    fn a_busy_moment_only_puts_it_off() {
        let mut h = Hints::default();
        assert_eq!([(); 4].map(|_| h.clicked("Run", true, NOW)), [false; 4]);
        assert!(h.clicked("Run", false, NOW));
    }

    #[test]
    fn a_used_shortcut_needs_no_hint() {
        let mut h = Hints::default();
        h.clicked("Run", false, NOW);
        h.clicked("Run", false, NOW);
        assert!(h.finish("Run"));
        assert!(!h.finish("Run"));
        assert!(!h.clicked("Run", false, NOW));
    }

    #[test]
    fn kept_in_a_file() {
        let path = std::env::temp_dir().join(format!("litebrisk-hints-{}.json", std::process::id()));
        let mut h = Hints::default();
        h.clicked("Run", false, NOW);
        h.finish("Stop");
        h.last = NOW;
        h.save(&path).unwrap();
        assert_eq!(Hints::load(&path), h);
        // Clicks from before the file was read count too.
        let mut early = Hints::default();
        early.clicked("Run", false, NOW);
        early.clicked("Stop", false, NOW);
        early.merge(Hints::load(&path));
        assert!(!early.clicked("Run", false, NOW), "one came today already");
        assert!(early.clicked("Run", false, NOW + PAUSE));
        assert!(!early.clicks.contains_key("Stop"));
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(Hints::load(&path), Hints::default());
        let _ = std::fs::remove_file(&path);
        assert_eq!(Hints::load(&path), Hints::default());
    }
}
