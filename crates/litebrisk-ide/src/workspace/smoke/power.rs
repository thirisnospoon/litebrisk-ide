//! LITEBRISK_IDE_SMOKE_POWER=1 on an empty folder: the battery takes over (told by hand, as the
//! system would), animations stop, the pauses grow, a language server gets two threads, a new
//! file waits for a search before it is indexed; the action turns the mode off on battery and
//! back to automatic; the mains end it and the index catches up. Exits with 1 on a failure.

use crate::workspace::power_ui::{disk_pause, lint_delay};
use crate::workspace::Workspace;
use gpui::{Context, Window};
use settings::PowerSaving;
use std::time::Duration;

impl Workspace {
    fn knows_symbol(&self, name: &str) -> bool {
        self.symbols.list.as_ref().is_some_and(|l| l.0.iter().any(|s| s.name == name))
    }

    pub(in crate::workspace) fn power_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-power: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            macro_rules! ws {
                ($f:expr) => {
                    this.update_in(cx, $f).expect("the window")
                };
            }
            macro_rules! until {
                ($f:expr) => {{
                    let mut ok = false;
                    for _ in 0..200 {
                        bg.timer(Duration::from_millis(100)).await;
                        if ws!($f) {
                            ok = true;
                            break;
                        }
                    }
                    ok
                }};
            }
            let s = |ms| Duration::from_millis(ms);
            // Once the disk was looked at: the next look finds the file.
            bg.timer(s(2500)).await;
            let _ = std::fs::write(root.join("first.py"), "def first_one():\n    pass\n");
            check(until!(|t, _, _| t.knows_symbol("first_one")), "on the mains the project is indexed by itself");
            check(settings::animations() && disk_pause(s(1500)) == s(1500), "and nothing is slowed down");
            ws!(|t, _, cx| t.power_source(true, cx));
            check(settings::power_saving() && !settings::animations() && !settings::code_vision_usages(), "on battery: no animations, no counting");
            check(disk_pause(s(1500)) > s(5000) && lint_delay(s(400)) > s(1000) && lint_delay(s(0)).is_zero(), "slower checks, but at once when asked");
            let _ = std::fs::write(root.join("second.py"), "def second_one():\n    pass\n");
            check(until!(|t, _, _| t.files.as_ref().is_some_and(|f| f.files.iter().any(|p| p.ends_with("second.py")))), "the new file is listed");
            bg.timer(s(1000)).await;
            check(ws!(|t, _, _| !t.knows_symbol("second_one")), "but not read yet");
            ws!(|t, window, cx| t.dispatch(keymap::Action::GotoSymbol, window, cx));
            check(until!(|t, _, _| t.knows_symbol("second_one")), "a search reads it");
            ws!(|t, window, cx| {
                t.popup = None;
                t.dispatch(keymap::Action::PowerSaveMode, window, cx);
            });
            check(!settings::power_saving() && settings::current().power_saving == PowerSaving::Off, "the action turns it off on battery");
            ws!(|t, window, cx| t.dispatch(keymap::Action::PowerSaveMode, window, cx));
            check(settings::power_saving() && settings::current().power_saving == PowerSaving::OnBattery, "and back to automatic");
            let _ = std::fs::write(root.join("third.py"), "def third_one():\n    pass\n");
            check(until!(|t, _, _| t.files.as_ref().is_some_and(|f| f.files.iter().any(|p| p.ends_with("third.py")))), "one more file");
            ws!(|t, _, cx| t.power_source(false, cx));
            check(settings::animations() && until!(|t, _, _| t.knows_symbol("third_one")), "the mains: what waited is read");
            ws!(|t, window, cx| t.dispatch(keymap::Action::PowerSaveMode, window, cx));
            check(settings::power_saving() && settings::current().power_saving == PowerSaving::On, "the action turns it on without a battery");
            ws!(|t, window, cx| t.dispatch(keymap::Action::PowerSaveMode, window, cx));
            eprintln!("smoke-power: {}", if failed { "FAILED" } else { "passed" });
            if failed {
                std::process::exit(1);
            }
            ws!(|_, _, cx| cx.quit());
        })
        .detach();
    }
}
