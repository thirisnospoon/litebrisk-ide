//! `LITEBRISK_IDE_SMOKE_FIRSTRUN=1` on any folder: the first-run setup. It must not open by
//! itself under a smoke; opened from Help, the keys change the theme and a switch at once, Skip puts everything
//! back and saves the settings as they were, Enter saves the choice. Exits with code 1 on a failed check. `=hold` stops with the window open.

use crate::theme::Theme;
use crate::workspace::Workspace;
use gpui::{Context, Window};
use keymap::Action;
use settings::Settings;
use std::time::Duration;

impl Workspace {
    pub(in crate::workspace) fn first_run_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_FIRSTRUN").as_deref() == Ok("hold");
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-firstrun: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            bg.timer(Duration::from_millis(1500)).await;
            let _ = this.update_in(cx, |t, window, cx| {
                check(t.first_run.is_none(), "a smoke does not start with the setup");
                t.dispatch(Action::FirstRunSetup, window, cx);
                check(t.first_run.is_some(), "Help opens the setup");
            });
            bg.timer(Duration::from_millis(500)).await;
            if hold {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| {
                let start = settings::current();
                t.smoke_press("right", window, cx);
                let shown = themes::active();
                check(shown.id != start.theme && Theme::panel() == gpui::rgb(shown.ui.panel).into(), &format!("an arrow shows {}", shown.id));
                t.smoke_press("tab tab tab", window, cx);
                check(t.first_run.is_some(), "Tab moves on from the themes");
                t.smoke_press("escape", window, cx);
                check(t.first_run.is_none() && settings::current() == start, "Esc puts everything back");
                check(settings::load() == start, "and saves the settings as they were");

                t.dispatch(Action::FirstRunSetup, window, cx);
                t.smoke_press("tab tab tab tab tab space tab tab tab tab space down", window, cx);
                let now = settings::current();
                check(now.ui_font_size == start.ui_font_size + 1., &format!("+ enlarges the interface: {}", now.ui_font_size));
                check(now.inlay_hints != start.inlay_hints, "a switch works at once");
                t.smoke_press("enter", window, cx);
                check(t.first_run.is_none() && settings::load() == now && now.theme != start.theme, "Enter saves the choice");

                let defaults = Settings::default();
                settings::apply(&defaults);
                let _ = settings::save(&defaults);
            });
            eprintln!("smoke-firstrun: {}", if failed { "FAILED" } else { "ok, all checks passed" });
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
