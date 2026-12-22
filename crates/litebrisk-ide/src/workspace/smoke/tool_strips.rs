//! `LITEBRISK_IDE_SMOKE_STRIPS=1` (any project): the tool window buttons with real mouse
//! input. Project dragged onto Structure takes its place; a click still opens a tool window;
//! a right click offers Hide, which removes the button and closes its window; a hidden tool
//! opened by its action shows its button while open; Restore Defaults brings all back. The
//! order and the hidden buttons must be in `settings.json`. Needs a settings folder of its
//! own (`LITEBRISK_IDE_CONFIG_DIR`), else it stops. Exits with code 1 on a failed check.

use crate::workspace::smoke::win_input::{Mouse, click, post, right_click};
use crate::workspace::{BottomTool, LeftTool, Workspace};
use gpui::{Context, Window};
use keymap::Action;
use std::time::Duration;

impl Workspace {
    /// Runs the open menu's item with this label, whatever its check mark.
    fn strips_smoke_pick(&mut self, label: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use crate::workspace::menu_ui::Entry;
        let Some(m) = self.menu.take() else { return false };
        let run = m.entries.iter().find_map(|e| match e {
            Entry::Item { label: l, enabled: true, run, .. } if l.trim_start_matches(['✓', ' ']) == label => Some(run.clone()),
            _ => None,
        });
        let found = run.is_some();
        if let Some(run) = run {
            run(self, window, cx);
        }
        found
    }

    pub(in crate::workspace) fn tool_strips_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::env::var_os("LITEBRISK_IDE_CONFIG_DIR").is_none() {
            eprintln!("smoke-strips: FAIL set LITEBRISK_IDE_CONFIG_DIR: this changes settings.json");
            std::process::exit(1);
        }
        let scale = window.scale_factor();
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-strips: {what}: {}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            let settle = async || bg.timer(Duration::from_millis(400)).await;
            // The middle of the i-th button from the top of the left strip.
            let ui = crate::theme::ui_scale();
            let at = move |i: usize| (20. * scale, (40. * ui + 6. + i as f32 * (30. * ui + 4.) + 15. * ui) * scale);
            settle().await;
            settle().await;
            let top = this.update(cx, |t, cx| t.strip_ids(cx)[0].clone()).unwrap_or_default();
            check(top == ["project", "commit", "structure", "bookmarks"], &format!("default order: {top:?}"));

            let (x, y0) = at(0);
            let (_, y2) = at(2);
            post(Mouse::Move, x, y0, false);
            post(Mouse::Down, x, y0, true);
            for i in 1..=6 {
                bg.timer(Duration::from_millis(40)).await;
                post(Mouse::Move, x, y0 + (y2 - y0) * i as f32 / 6., true);
            }
            settle().await;
            post(Mouse::Up, x, y2, false);
            settle().await;
            let (top, left) = this.update(cx, |t, cx| (t.strip_ids(cx)[0].clone(), t.left)).unwrap_or_default();
            check(top == ["commit", "structure", "project", "bookmarks"], &format!("Project dragged onto Structure: {top:?}"));
            check(left == Some(LeftTool::Project), "the drag is not a click");

            click(x, at(0).1);
            settle().await;
            let left = this.update(cx, |t, _| t.left).ok().flatten();
            check(left == Some(LeftTool::Commit), "a click opens Commit");

            right_click(x, at(0).1);
            settle().await;
            let labels: Vec<String> = this.update(cx, |t, _| t.menu.as_ref().map(|m| m.entries.iter().flat_map(|e| e.labels()).collect())).ok().flatten().unwrap_or_default();
            check(labels.first().is_some_and(|l| l == "Hide Commit") && labels.get(1).is_some_and(|l| l == "Restore Defaults"), &format!("menu: {labels:?}"));
            let hid = this.update_in(cx, |t, w, cx| t.strips_smoke_pick("Hide Commit", w, cx)).unwrap_or(false);
            settle().await;
            let (top, left) = this.update(cx, |t, cx| (t.strip_ids(cx)[0].clone(), t.left)).unwrap_or_default();
            check(hid && top == ["structure", "project", "bookmarks"] && left.is_none(), &format!("Hide Commit: {top:?}, open: {left:?}"));

            let _ = this.update_in(cx, |t, w, cx| {
                t.right_strip_smoke_menu(cx);
                t.strips_smoke_pick("TODO", w, cx);
            });
            let bottom = this.update(cx, |t, cx| t.strip_ids(cx)[1].clone()).unwrap_or_default();
            check(!bottom.contains(&"todo") && bottom.contains(&"git"), &format!("TODO unticked: {bottom:?}"));
            let _ = this.update_in(cx, |t, w, cx| t.dispatch(Action::ToggleTodoWindow, w, cx));
            settle().await;
            let (bottom, open) = this.update(cx, |t, cx| (t.strip_ids(cx)[1].clone(), t.bottom)).unwrap_or_default();
            check(open == Some(BottomTool::Todo) && bottom.contains(&"todo"), "a hidden tool shows its button while open");

            let saved = std::fs::read_to_string(platform::dirs::config_dir().join("settings.json")).unwrap_or_default();
            let saved: serde_json::Value = serde_json::from_str(&saved).unwrap_or_default();
            check(saved["tool_button_order"][0] == "commit" && saved["hidden_tool_buttons"] == serde_json::json!(["commit", "todo"]), "saved in settings.json");

            let _ = this.update_in(cx, |t, w, cx| {
                t.right_strip_smoke_menu(cx);
                t.strips_smoke_pick("Restore Defaults", w, cx);
            });
            let all = this.update(cx, |t, cx| t.strip_ids(cx)).unwrap_or_default();
            check(
                all[0] == ["project", "commit", "structure", "bookmarks"] && all[1].contains(&"todo") && all[2] == ["database", "plots"],
                &format!("Restore Defaults: {all:?}"),
            );
            eprintln!("smoke-strips: done");
            std::process::exit(i32::from(failed));
        })
        .detach();
    }

    /// The menu of an empty place on the strips.
    fn right_strip_smoke_menu(&mut self, cx: &mut Context<Self>) {
        let entries = self.tool_button_entries();
        self.open_menu(gpui::point(gpui::px(100.), gpui::px(100.)), entries, cx);
    }
}
