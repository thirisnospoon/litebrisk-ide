//! Asking for support, quietly: Help › Support Litebrisk IDE (a star, a donation, a bug
//! report), and once in the life of a profile a small balloon asking for a star, shown only
//! after the IDE has been in use for a while. Launches are counted locally in `support.json`;
//! nothing is sent anywhere.

use super::update_ui::button;
use super::{PopupItem, PopupKind, Target, Workspace};
use crate::theme::{ui_px, Theme};
use gpui::prelude::*;
use gpui::{div, px, Context};
use i18n::tr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub(super) const STAR_PAGE: &str = "https://github.com/thirisnospoon/litebrisk-ide";
const DONATE_PAGE: &str = "https://send.monobank.ua/jar/9awV7RDgFa";
const ISSUES_PAGE: &str = "https://github.com/thirisnospoon/litebrisk-ide/issues/new/choose";

/// The balloon waits for this many launches...
const MIN_LAUNCHES: u64 = 10;
/// ...a week after the first one...
const MIN_AGE_SECS: u64 = 7 * 24 * 60 * 60;
/// ...and for a few minutes of work in the window, so it never greets anyone at startup.
const DELAY: Duration = Duration::from_secs(5 * 60);

/// One count per process, however many windows open.
static COUNTED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Default, PartialEq)]
struct State {
    launches: u64,
    /// Seconds since 1970 of the first counted launch.
    first: u64,
    /// The balloon was shown: it never comes again.
    asked: bool,
}

impl State {
    fn load(path: &Path) -> State {
        let Ok(text) = std::fs::read_to_string(path) else { return State::default() };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return State::default() };
        State {
            launches: v["launches"].as_u64().unwrap_or(0),
            first: v["first"].as_u64().unwrap_or(0),
            asked: v["asked"].as_bool().unwrap_or(false),
        }
    }

    fn save(&self, path: &Path) -> std::io::Result<()> {
        let v = serde_json::json!({ "launches": self.launches, "first": self.first, "asked": self.asked });
        std::fs::write(path, v.to_string())
    }

    fn count_launch(&mut self, now: u64) {
        self.launches += 1;
        if self.first == 0 {
            self.first = now;
        }
    }

    fn due(&self, now: u64) -> bool {
        !self.asked && self.launches >= MIN_LAUNCHES && now.saturating_sub(self.first) >= MIN_AGE_SECS
    }
}

fn state_path() -> PathBuf {
    platform::dirs::config_dir().join("support.json")
}

impl Workspace {
    /// At startup: count the launch, and when the time has come, show the balloon a few
    /// minutes later. Never under a smoke test unless it asks for the balloon.
    pub(super) fn support_on_start(&mut self, cx: &mut Context<Self>) {
        #[cfg(feature = "smoke")]
        let forced = std::env::var_os("LITEBRISK_IDE_SMOKE_SUPPORT").is_some();
        #[cfg(not(feature = "smoke"))]
        let forced = false;
        if (crate::smoke::active() && !forced) || COUNTED.swap(true, Ordering::Relaxed) {
            return;
        }
        let path = state_path();
        let mut state = State::load(&path);
        let now = update::now();
        state.count_launch(now);
        let _ = state.save(&path);
        if !(state.due(now) || forced) {
            return;
        }
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            bg.timer(if forced { Duration::from_secs(1) } else { DELAY }).await;
            let _ = this.update(cx, |this, cx| {
                // Whatever happens next, this was the one time.
                let mut state = State::load(&path);
                state.asked = true;
                let _ = state.save(&path);
                this.support_balloon = true;
                cx.notify();
            });
        })
        .detach();
    }

    /// Help › Support Litebrisk IDE.
    pub(super) fn support_items() -> Vec<PopupItem> {
        let item = |label: &str, detail: &str, url| PopupItem { label: label.into(), detail: detail.into(), hint: String::new(), target: Target::Url(url) };
        vec![
            item(tr("Star on GitHub"), tr("helps other developers find it"), STAR_PAGE),
            item(tr("Support Development"), tr("a donation through a Monobank jar, any card"), DONATE_PAGE),
            item(tr("Report a Problem or Suggest an Idea"), tr("GitHub issues"), ISSUES_PAGE),
        ]
    }

    pub(super) fn open_support(&mut self) {
        self.open_popup(PopupKind::Support);
    }

    pub(super) fn render_support_balloon(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        // Gives way to anything the user is busy with.
        if !self.support_balloon || self.update.balloon || self.update.dialog || self.about || self.settings_dialog.is_some() || self.first_run.is_some() || self.popup.is_some() {
            return None;
        }
        Some(
            div()
                .id("support-balloon")
                .occlude()
                .absolute()
                .bottom(ui_px(28.) + px(60.))
                .right(super::toast_right())
                .w(ui_px(340.))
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
                        .child(crate::icons::ui_icon("star", 15., Theme::accent()))
                        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Enjoying Litebrisk IDE?"))),
                )
                .child(div().text_size(ui_px(12.5)).text_color(Theme::text_muted()).child(tr(
                    "It is free and made by one person. A star on GitHub helps other developers find it.",
                )))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(button("support-no", tr("No Thanks"), false).on_click(cx.listener(|this, _, _, cx| {
                            this.support_balloon = false;
                            cx.notify();
                        })))
                        .child(button("support-star", tr("Star on GitHub"), true).on_click(cx.listener(|this, _, _, cx| {
                            this.support_balloon = false;
                            let _ = crate::links::open_url(cx, STAR_PAGE);
                            cx.notify();
                        }))),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 60 * 60;

    #[test]
    fn asks_once_after_ten_launches_and_a_week() {
        let mut s = State::default();
        for _ in 0..9 {
            s.count_launch(1000);
        }
        assert!(!s.due(1000 + 30 * DAY), "nine launches: not yet");
        s.count_launch(1000 + DAY);
        assert_eq!(s.first, 1000, "the first launch stays");
        assert!(!s.due(1000 + 6 * DAY), "under a week: not yet");
        assert!(s.due(1000 + 7 * DAY));
        s.asked = true;
        assert!(!s.due(1000 + 365 * DAY), "never twice");
    }

    #[test]
    fn state_round_trips_and_survives_junk() {
        let d = std::env::temp_dir().join(format!("litebrisk-support-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("support.json");
        let s = State { launches: 12, first: 5, asked: true };
        s.save(&p).unwrap();
        assert_eq!(State::load(&p), s);
        std::fs::write(&p, "not json").unwrap();
        assert_eq!(State::load(&p), State::default());
        let _ = std::fs::remove_dir_all(&d);
    }
}
