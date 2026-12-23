//! `LITEBRISK_IDE_SMOKE_LAYOUTS=1|menu|name` (empty folder, LITEBRISK_IDE_CONFIG_DIR set): a
//! layout is saved, restored with Shift+F12 after the windows were closed and resized, renamed
//! and deleted; what a layout names and the project lacks is skipped; the default layout.
//! Exits with code 1 on a failed check.

use crate::workspace::{LeftTool, Workspace};
use gpui::{Context, Window};
use keymap::Action;
use std::time::Duration;

impl Workspace {
    pub(in crate::workspace) fn layouts_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::env::var_os("LITEBRISK_IDE_CONFIG_DIR").is_none() {
            eprintln!("smoke-layouts: FAIL set LITEBRISK_IDE_CONFIG_DIR: this writes tool-layouts.json");
            std::process::exit(1);
        }
        let mode = std::env::var("LITEBRISK_IDE_SMOKE_LAYOUTS").unwrap_or_default();
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-layouts: {}{what}", if ok { "ok " } else { "FAIL " });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            let pause = || bg.timer(Duration::from_millis(400));
            pause().await;
            let store = platform::dirs::config_dir().join("tool-layouts.json");
            let tools = |t: &Workspace| t.open_tools().join(" ");
            let _ = this.update_in(cx, |t, window, cx| {
                t.open_only(&["structure".into(), "problems".into(), "database".into()], window, cx);
                let mut sizes = t.split_sizes();
                sizes.left = Some(300.);
                sizes.bottom.insert("Problems".into(), 200.);
                t.set_split_sizes(&sizes);
                t.dispatch(Action::SaveLayoutAsNew, window, cx);
            });
            for key in ["r", "e", "v", "ї"] {
                let _ = this.update_in(cx, |t, window, cx| t.smoke_press(key, window, cx));
            }
            pause().await;
            if mode == "name" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| t.smoke_press("enter", window, cx));
            pause().await;
            let text = std::fs::read_to_string(&store).unwrap_or_default();
            check(text.contains("revї") && text.contains("structure") && text.contains("database"), "saved under its name");
            if mode == "menu" {
                let _ = this.update(cx, |t, cx| t.open_menu(gpui::point(gpui::px(300.), gpui::px(80.)), t.layout_entries(), cx));
                return;
            }

            let (closed, back, width) = this
                .update_in(cx, |t, window, cx| {
                    t.dispatch(Action::HideAllToolWindows, window, cx);
                    let closed = tools(t);
                    let mut sizes = t.split_sizes();
                    sizes.left = Some(500.);
                    t.set_split_sizes(&sizes);
                    t.smoke_press("shift-f12", window, cx);
                    (closed, tools(t), t.left_width())
                })
                .unwrap_or_default();
            check(closed.is_empty() && back == "structure problems database", &format!("Shift+F12 opens them again: {back}"));
            check(width == 300., &format!("with their sizes: {width}"));

            let labels = this.update(cx, |t, _| t.layout_entries().iter().flat_map(|e| e.labels()).collect::<Vec<_>>().join("|")).unwrap_or_default();
            check(labels.contains("✓ revї:") && labels.contains("Default Layout"), &format!("the menu: {labels}"));

            // From another project: a window this one does not have, one of a later version.
            let _ = std::fs::write(&store, text.replace("\"structure\"", "\"commit\", \"pull_requests\", \"from_the_future\""));
            let (open, zen) = this
                .update_in(cx, |t, window, cx| {
                    t.dispatch(Action::ToggleDistractionFreeMode, window, cx);
                    t.restore_current_layout(window, cx);
                    (tools(t), t.zen_on())
                })
                .unwrap_or_default();
            check(open == "commit problems database" && !zen, &format!("what the project lacks is skipped: {open}"));

            // The menu's own items, by their rows: Default Layout, then the layout's Rename and Delete.
            let run = |t: &mut Workspace, path: &[usize], window: &mut Window, cx: &mut Context<Workspace>| {
                use crate::workspace::menu_ui::Entry;
                let mut entries = t.layout_entries();
                for i in path {
                    match entries.swap_remove(*i) {
                        Entry::Submenu { entries: e, .. } => entries = e,
                        Entry::Item { run, .. } => return run(t, window, cx),
                        _ => return,
                    }
                }
            };
            let left = this.update_in(cx, |t, window, cx| {
                run(t, &[3], window, cx);
                (tools(t), t.left == Some(LeftTool::Project))
            });
            check(left.is_ok_and(|(open, project)| project && open == "project"), "the default layout");
            let _ = this.update_in(cx, |t, window, cx| {
                run(t, &[4, 2], window, cx);
                t.smoke_press("b", window, cx);
                t.smoke_press("enter", window, cx);
            });
            let text = std::fs::read_to_string(&store).unwrap_or_default();
            check(text.contains("\"b\"") && !text.contains("revї"), "renamed");
            let _ = this.update_in(cx, |t, window, cx| run(t, &[4, 4], window, cx));
            check(!std::fs::read_to_string(&store).unwrap_or_default().contains("\"b\""), "deleted");

            let _ = std::fs::write(&store, "broken");
            let _ = this.update_in(cx, |t, window, cx| t.save_layout("x", window, cx));
            check(std::fs::read_to_string(&store).is_ok_and(|t| t == "broken"), "a broken file is not written over");

            eprintln!("smoke-layouts: {}", if failed { "FAILED" } else { "OK" });
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
