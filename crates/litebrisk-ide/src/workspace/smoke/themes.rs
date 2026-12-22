//! `LITEBRISK_IDE_SMOKE_THEMES=1` on an empty folder: the color themes. Makes a small git
//! project and goes through every theme with the keys of Switch Theme…: each must reach the
//! editor's background, the file map and the text of the terminal. Then Esc restores the
//! theme, a typed name filters the list and Enter saves, and Settings › Appearance does the same with its
//! grid. Exits with code 1 on a failed check. `=hold` stops with the list open over the
//! project. With `LITEBRISK_IDE_TOUR_SYNC=<dir>` it asks for two pictures of each theme (`<theme>-code`,
//! `<theme>-diff`) the way the tour does.

use super::git::{commit_as, sh};
use super::picker::shot;
use crate::theme::Theme;
use crate::workspace::{BottomTool, Workspace};
use gpui::{Context, KeyDownEvent, Keystroke, Window};
use keymap::Action;
use std::time::Duration;

const SCRIPT: &str = r#""""Orders of the shop."""
import re
from dataclasses import dataclass, field

LIMIT = 100  # rows on a page


@dataclass
class Order:
    """One order."""

    number: int
    total: float = 0.0
    tags: list[str] = field(default_factory=list)

    @property
    def title(self) -> str:
        return f"Order #{self.number:05d}\n" if self.total > 1.5 else "free"

    def match(self, pattern: str, *, strict: bool = False) -> bool:
        # TODO: compare the tags too
        found = re.search(pattern, self.title)
        return found is not None and not strict


def page(orders: list[Order], size: int = LIMIT):
    for i in range(0, len(orders), size):
        yield orders[i : i + size]
"#;

const LINE: &str = "value = compute(1, 'two')\n";

/// Prints "ink<n>" in each of the 16 terminal colors, in the default shell; last, so that it
/// stays on screen.
const INKS: &str = if cfg!(windows) {
    "clear; git status --short; $e=[char]27; (30..37 + 90..97 | % { \"$e[${_}mink$_\" }) -join ' '; \"$e[0mplain\""
} else {
    r#"clear; git status --short; for i in 30 31 32 33 34 35 36 37 90 91 92 93 94 95 96 97; do printf '\033[%smink%s ' $i $i; done; printf '\033[0m\nplain\n'"#
};

impl Workspace {
    pub(in crate::workspace) fn themes_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let script = root.join("app").join("orders.py");
        for (name, text) in [
            ("app/orders.py", SCRIPT.to_string()),
            ("app/old.py", LINE.repeat(3)),
            ("README.md", "# Shop\n\nSome *text* and `code`.\n".into()),
            ("pyproject.toml", "[project]\nname = \"shop\"\n".into()),
            ("data.json", "{\"a\": 1}\n".into()),
        ] {
            let path = root.join(name);
            let _ = std::fs::create_dir_all(path.parent().unwrap_or(&root));
            let _ = std::fs::write(path, text);
        }
        sh(&root, &["init", "-q"]);
        commit_as(&root, "Ann", "2026-01-01T10:00:00", "Orders");
        // A changed line, a removed one, new ones and a new file for the diff and the tree.
        let changed = SCRIPT.replace("LIMIT = 100", "LIMIT = 250").replace("import re\n", "").replace("    for i in", "    size = max(size, 1)\n    for i in");
        let _ = std::fs::write(&script, changed);
        let _ = std::fs::write(root.join("app").join("new.py"), LINE);
        // The repository was made after the project opened.
        if let Some(repo) = git::Repo::discover(&root) {
            self.set_git(Some(crate::workspace::git_ui::Git::new(repo, cx)), cx);
            self.refresh_git(cx);
        }
        self.reload_tree_near(&root);
        let start = settings::Settings { scrollbar_map: true, ..settings::current() };
        settings::apply(&start);
        let _ = settings::save(&start);
        self.open_file(&script, window, cx);
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_THEMES").as_deref() == Ok("hold");
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-themes: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            pause(2500).await;
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::ToggleTerminalWindow, window, cx));
            pause(2500).await;
            let _ = this.update_in(cx, |t, window, cx| {
                if let Some(p) = &t.terminal {
                    p.read(cx).type_line(INKS);
                }
                t.focus_editor(window, cx);
            });
            pause(1500).await;
            let before = settings::current().theme;
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::QuickSwitchTheme, window, cx));
            if hold {
                return;
            }

            let mut seen = Vec::new();
            let mut maps = Vec::new();
            for i in 0..themes::COUNT {
                let _ = this.update_in(cx, |t, window, cx| t.smoke_press(if i == 0 { "home" } else { "down" }, window, cx));
                pause(250).await;
                let theme = themes::active();
                let drawn = this.update(cx, |t, cx| {
                    let map = t.active_editor().and_then(|e| e.read(cx).map_ink_for_smoke(3)).map(|(_, _, rgb)| rgb);
                    let green = t.terminal.as_ref().and_then(|p| p.read(cx).fg_of("ink32"));
                    (map, green)
                });
                let (map, green) = drawn.unwrap_or_default();
                let bytes = |c: u32| [(c >> 16) as u8, (c >> 8) as u8, c as u8];
                let ok = Theme::editor_bg() == gpui::rgb(theme.ui.editor_bg).into() && green == Some(bytes(theme.ansi[2])) && map.is_some();
                check(ok, &format!("{}: editor {:06x}, terminal {green:?}, map {map:?}", theme.id, theme.ui.editor_bg));
                seen.push(theme.id);
                maps.push(map);
            }
            seen.sort_unstable();
            seen.dedup();
            check(seen.len() == themes::COUNT, &format!("Down goes through all {} themes", seen.len()));
            maps.sort_unstable();
            maps.dedup();
            check(maps.len() > themes::COUNT / 2, &format!("the map follows the theme: {} different colors", maps.len()));

            let _ = this.update_in(cx, |t, window, cx| {
                t.smoke_press("escape", window, cx);
                check(themes::active().id == before && settings::load().theme == before, "Esc brings the theme back");
                t.dispatch(Action::QuickSwitchTheme, window, cx);
                for c in "nord".chars() {
                    let keystroke = Keystroke { modifiers: Default::default(), key: c.to_string(), key_char: Some(c.to_string()) };
                    t.on_key_down(&KeyDownEvent { keystroke, is_held: false }, window, cx);
                }
                check(themes::active().id == "nord", "a typed name shows the theme");
                t.smoke_press("enter", window, cx);
                check(t.theme_switch.is_none() && settings::load().theme == "nord", "Enter saves the theme");

                t.dispatch(Action::Settings, window, cx);
                t.smoke_press("tab tab home right", window, cx);
                let moved = themes::active().id;
                check(moved != "nord" && settings::load().theme == "nord", &format!("the arrows show {moved} from Settings, unsaved"));
                t.smoke_press("escape", window, cx);
                check(themes::active().id == "nord", "Esc in Settings brings the theme back");
            });

            if std::env::var_os("LITEBRISK_IDE_TOUR_SYNC").is_some() {
                for theme in &themes::THEMES {
                    let _ = this.update_in(cx, |t, window, cx| {
                        settings::apply(&settings::Settings { theme: theme.id.into(), ..settings::current() });
                        t.open_file(&script, window, cx);
                        t.bottom = Some(BottomTool::Terminal);
                        t.install_offer = None;
                        t.select_in_tree(&script);
                        if let Some(e) = t.active_editor().cloned() {
                            e.update(cx, |e, cx| {
                                e.move_to_line(17, cx);
                            });
                        }
                        t.smoke_press("ctrl-right ctrl-right ctrl-shift-right", window, cx);
                        window.refresh();
                    });
                    pause(400).await;
                    shot(&format!("{}-code", theme.id), cx).await;
                    let _ = this.update_in(cx, |t, window, cx| {
                        t.dispatch(Action::ToggleGitWindow, window, cx);
                        // The diff opens at the caret: the changed lines at the top.
                        if let Some(e) = t.active_editor().cloned() {
                            e.update(cx, |e, cx| e.move_to_line(3, cx));
                        }
                        let change = t.active_editor().cloned().and_then(|e| t.editor_file_change(&e, cx));
                        if let Some(c) = change {
                            t.show_change_diff(&c, window, cx);
                        }
                    });
                    pause(900).await;
                    let _ = this.update_in(cx, |t, window, cx| {
                        if let Some(id) = t.tree.find(&script) {
                            t.tree_menu(id, gpui::point(gpui::px(20.), gpui::px(200.)), window, cx);
                        }
                        cx.notify();
                    });
                    pause(400).await;
                    shot(&format!("{}-diff", theme.id), cx).await;
                    let _ = this.update(cx, |t, _| t.menu = None);
                }
            }
            eprintln!("smoke-themes: {}", if failed { "FAILED" } else { "ok, all checks passed" });
            if failed {
                std::process::exit(1);
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
