//! `LITEBRISK_IDE_SMOKE_CHANGES=1` on an empty folder: Stop When Value Changes. A script is
//! debugged to a breakpoint, a local variable, a list, an attribute and an item are watched,
//! and each stop names the line that changed it and both values; a property is refused with
//! the reason; a muted, an unticked and a removed one do not stop. Needs Python 3.12. Exits
//! with code 1 on a failed check. `=stop` and `=window` stop there and leave the window open.

use crate::workspace::debug::{BpRow, DebugModel, State};
use crate::workspace::Workspace;
use gpui::{AsyncWindowContext, Context, Entity, WeakEntity, Window};
use keymap::Action;
use run::RunConfig;
use std::time::Duration;

const PROGRAM: &str = "class Box:
    def __init__(self):
        self.size = 1

    @property
    def double(self):
        return self.size * 2


def grow(items):
    items.append('чай')


def main():
    total = 0
    items = [1]
    box = Box()
    prices = {'чай': 40}
    print('ready')
    total = 0
    total = 5
    grow(items)
    box.size = 2
    prices['чай'] = 45
    box.size = 3
    box.size = 4
    prices['чай'] = 50
    print('end')


main()
";

async fn wait(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, until: impl Fn(&DebugModel) -> bool) -> bool {
    for _ in 0..400 {
        if this.update(cx, |t, cx| until(t.debug.read(cx))).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    false
}

fn paused(d: &DebugModel) -> bool {
    matches!(d.state(), Some(State::Paused(_))) && !d.frames.is_empty()
}

impl Workspace {
    pub(in crate::workspace) fn changes_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_CHANGES").unwrap_or_default();
        let _ = std::fs::write(self.root.join("shop.py"), PROGRAM);
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-changes: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            for _ in 0..300 {
                if this.update(cx, |t, cx| t.interpreter(cx).is_some()).unwrap_or(false) {
                    break;
                }
                pause(100).await;
            }
            let _ = this.update_in(cx, |t, window, cx| {
                let file = t.root.join("shop.py");
                t.open_file(&file, window, cx);
                if let Some(ed) = t.active_editor().cloned() {
                    ed.update(cx, |e, cx| e.go_to_line(18, cx));
                }
                t.dispatch(Action::ToggleBreakpoint, window, cx);
                let cfg = RunConfig::for_file(&t.root, &file);
                t.start_debug(cfg, window, cx);
            });
            check(wait(&this, cx, |d| paused(d) && d.vars.iter().any(|r| r.var.name == "prices")).await, "the program stops at the breakpoint");
            let model: Option<Entity<DebugModel>> = this.update(cx, |t, _| t.debug.clone()).ok();
            let Some(model) = model else { std::process::exit(1) };

            // Attributes and items are rows once the variable is open.
            for name in ["prices", "box"] {
                let _ = model.update(cx, |d, cx| {
                    if let Some(i) = d.vars.iter().position(|r| r.var.name == name) {
                        d.toggle_var(i, cx);
                    }
                });
                pause(500).await;
            }
            for (n, name) in ["total", "items", "prices['чай']", "box.size"].iter().enumerate() {
                let menu = this.update(cx, |t, cx| t.watch_value_of(name, cx)).unwrap_or(false);
                check(menu && wait(&this, cx, |d| d.value_stops.len() == n + 1).await, &format!("{name} is watched"));
            }
            let _ = this.update(cx, |t, cx| t.watch_value_of("box.double", cx));
            let refused = |d: &DebugModel| d.console.iter().any(|(l, _)| l.contains("box.double") && l.contains("property"));
            check(wait(&this, cx, refused).await, "a property is refused, with the reason");
            let costs = model.update(cx, |d, _| d.value_stops.iter().map(|v| v.only).collect::<Vec<_>>());
            check(costs.is_ok_and(|c| c == [true, false, false, false]), "a number of one function is checked in that function only");

            let go = |cx: &mut AsyncWindowContext| this.update_in(cx, |t, window, cx| t.dispatch(Action::Resume, window, cx));
            let change = |d: &DebugModel| d.value_change.as_ref().map(|c| c.text.clone()).unwrap_or_default();
            for (text, line) in [
                ("total: 0 → 5, changed in shop.py, line 21", 22),
                ("items: [1] → [1, 'чай'], changed in shop.py, line 11", 0),
                ("box.size: 1 → 2, changed in shop.py, line 23", 24),
                ("prices['чай']: 40 → 45, changed in shop.py, line 24", 25),
            ] {
                let _ = go(cx);
                let ok = wait(&this, cx, |d| paused(d) && change(d) == text && (line == 0 || d.frames[0].line + 1 == line)).await;
                let now = model.update(cx, |d, _| (change(d), d.frames.first().map(|f| f.line + 1)));
                check(ok, &format!("stops with: {text}{}", if ok { String::new() } else { format!(" (now {now:?})") }));
                if hold == "stop" {
                    return;
                }
            }
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::ViewBreakpoints, window, cx));
            let rows = this.update(cx, |t, cx| t.bp_rows(cx).into_iter().filter(|r| matches!(r, BpRow::Value(..))).collect::<Vec<_>>()).unwrap_or_default();
            check(rows.len() == 4, "the Breakpoints window lists them");
            if hold == "window" {
                let _ = this.update(cx, |t, cx| {
                    let last = t.bp_rows(cx).len() - 1;
                    if let Some(d) = t.debugs.breakpoints.as_mut(cx).dialog.as_mut() {
                        d.sel = last;
                    }
                });
                return;
            }
            let _ = this.update(cx, |t, cx| t.debugs.breakpoints.as_mut(cx).dialog = None);
            // Unticked and removed: lines 25 to 27 do not stop.
            let id = |d: &DebugModel, name: &str| d.value_stops.iter().find(|v| v.name == name).map_or(0, |v| v.id);
            let _ = model.update(cx, |d, cx| {
                let (size, price) = (id(d, "box.size"), id(d, "prices['чай']"));
                d.set_value_stop(size, false, cx);
                d.remove_value_stop(price, cx);
            });
            let _ = go(cx);
            let ended = wait(&this, cx, |d| d.state() == Some(State::Ended)).await;
            let out = model.update(cx, |d, _| d.console.iter().any(|(l, _)| l.contains("end"))).unwrap_or(false);
            let now = model.update(cx, |d, _| (d.state(), change(d), d.console.iter().rev().take(4).map(|(l, _)| l.clone()).collect::<Vec<_>>()));
            check(ended && out, &format!("an unticked and a removed one do not stop{}", if ended && out { String::new() } else { format!(" (now {now:?})") }));
            check(model.update(cx, |d, _| d.value_stops.is_empty()).unwrap_or(false), "nothing is left after the session");
            std::process::exit(failed as i32);
        })
        .detach();
    }

    /// Chooses the item of the Variables menu for the row with this expression.
    fn watch_value_of(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        let row = {
            let d = self.debug.read(cx);
            (0..d.vars.len()).find(|i| d.row_expression(*i).is_some_and(|e| e.replace('"', "'") == name))
        };
        let Some(row) = row else { return false };
        self.debug.update(cx, |d, cx| d.watch_value(row, cx));
        true
    }
}
