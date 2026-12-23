//! Smokes of the Settings dialog.

use super::super::{Tab, Workspace};
use super::*;

impl Workspace {
    /// Smoke hook (LITEBRISK_IDE_SMOKE_SETTINGS): the dialog, live preview, Cancel, OK, zoom.
    pub(in crate::workspace) fn settings_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let show = || {
            let s = settings::current();
            format!(
                "theme={} font={} size={} spacing={} line_height={}",
                s.theme,
                s.editor_font,
                settings::font_size(),
                s.line_spacing,
                settings::line_height()
            )
        };
        eprintln!("smoke-settings: start -> {}", show());
        self.dispatch(Action::Settings, window, cx);
        if std::env::var_os("LITEBRISK_IDE_SMOKE_SETTINGS_HOLD").is_some() {
            eprintln!("smoke-settings: holding with the dialog open");
            return;
        }
        eprintln!("smoke-settings: dialog open={} fonts={:?}", self.settings_dialog.is_some(), self.settings_dialog.as_ref().map(|d| d.fonts.clone()));
        self.settings_edit(|s| s.theme = "light".into(), window);
        self.settings_edit(|s| s.font_size += 2.0, window);
        eprintln!("smoke-settings: light + size+2 (live) -> {} text color {:?}", show(), Theme::editor_bg());
        self.smoke_press("escape", window, cx);
        eprintln!("smoke-settings: escape -> open={} {}", self.settings_dialog.is_some(), show());
        self.dispatch(Action::Settings, window, cx);
        self.settings_edit(|s| s.inlay_hints = false, window);
        eprintln!("smoke-settings: inlay hints off (live) -> {}", settings::inlay_hints());
        self.settings_edit(|s| s.floating = true, window);
        eprintln!("smoke-settings: ui style floating (live) -> floating={}", crate::theme::floating());
        self.settings_edit(|s| (s.smooth_scrolling, s.caret_blinking, s.smooth_caret) = (false, false, true), window);
        eprintln!(
            "smoke-settings: smooth scrolling / caret blinking / smooth caret (live) -> {} {} {}",
            settings::smooth_scrolling(),
            settings::caret_blinking(),
            settings::smooth_caret()
        );
        self.smoke_press("escape", window, cx);
        eprintln!(
            "smoke-settings: escape -> inlay hints {} floating={} smooth scrolling {} caret blinking {} smooth caret {}",
            settings::inlay_hints(),
            crate::theme::floating(),
            settings::smooth_scrolling(),
            settings::caret_blinking(),
            settings::smooth_caret()
        );
        // Keyboard focus: Tab / Shift+Tab move the ring, Space presses the focused control,
        // Enter on Cancel cancels.
        self.dispatch(Action::Settings, window, cx);
        let theme0 = settings::current().theme;
        self.smoke_press("tab right", window, cx);
        let (at, theme) = (self.settings_dialog.as_ref().map(|d| d.focus), settings::current().theme);
        self.smoke_press("shift-tab", window, cx);
        let back = self.settings_dialog.as_ref().map(|d| d.focus);
        self.smoke_press("shift-tab shift-tab", window, cx);
        let wrapped = self.settings_dialog.as_ref().map(|d| d.focus);
        self.smoke_press("enter", window, cx);
        eprintln!(
            "smoke-settings: tab right -> {at:?} theme {theme0}->{theme}; shift-tab -> {back:?}; twice more -> {wrapped:?}; Cancel+Enter -> open={} theme={}",
            self.settings_dialog.is_some(),
            settings::current().theme
        );
        self.dispatch(Action::Settings, window, cx);
        let font = self.settings_dialog.as_ref().and_then(|d| d.fonts.last().cloned()).unwrap_or_default();
        self.settings_edit(
            |s| {
                s.theme = "light".into();
                s.font_size = 15.0;
                s.line_spacing = 1.2;
                s.editor_font = font;
            },
            window,
        );
        self.smoke_press("enter", window, cx);
        let saved = std::fs::read_to_string(db::config_dir().join("settings.json")).unwrap_or_default();
        eprintln!("smoke-settings: OK -> {} saved={}", show(), saved.replace(['\n', ' '], ""));
        self.smoke_press("alt-shift-. alt-shift-.", window, cx);
        eprintln!("smoke-settings: alt-shift-. x2 -> size {}", settings::font_size());
        self.smoke_press("alt-shift-,", window, cx);
        eprintln!("smoke-settings: alt-shift-, -> size {}", settings::font_size());
        // The zoom survives editing another setting and Cancel.
        let zoomed = settings::font_size();
        self.dispatch(Action::Settings, window, cx);
        self.settings_edit(|s| s.inlay_hints = !s.inlay_hints, window);
        self.smoke_press("escape", window, cx);
        let kept = settings::font_size();
        eprintln!("smoke-settings: zoom {zoomed} after an edit and Cancel -> {kept}{}", if kept == zoomed { "" } else { " FAIL" });
        self.dispatch(Action::ResetFontSize, window, cx);
        eprintln!("smoke-settings: reset -> size {}", settings::font_size());
        // .editorconfig: indent from the config, trailing spaces and final newline on save.
        let dir = self.root.join("ec_smoke");
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(
            self.root.join(".editorconfig"),
            "root = true\n[*]\ninsert_final_newline = true\ntrim_trailing_whitespace = true\n[ec_smoke/*.py]\nindent_size = 2\nend_of_line = crlf\n",
        );
        let file = dir.join("ec.py");
        let _ = std::fs::write(&file, "def f():\n        return 1   \nx = 2   ");
        let detect = self.root.join("tabs.mk");
        let _ = std::fs::write(&detect, "all:\n\tcc a\n\tcc b\n");
        self.open_file(&detect, window, cx);
        let tab_label = self.active_editor().map(|e| e.read(cx).indent_label());
        self.open_file(&file, window, cx);
        if let Some(ed) = self.active_editor().cloned() {
            eprintln!("smoke-settings: editorconfig -> indent {:?}, tabs.mk detected {:?}", ed.read(cx).indent_label(), tab_label);
            ed.update(cx, |e, _| {
                let p = e.buffer.line_col_to_pos(2, 0);
                e.buffer.set_caret(p, false);
            });
            self.dispatch(Action::EditorTab, window, cx);
            ed.update(cx, |e, _| e.buffer.set_caret(0, false));
            self.dispatch(Action::SaveAll, window, cx);
            let disk = std::fs::read_to_string(&file).unwrap_or_default();
            eprintln!("smoke-settings: tab + save -> {disk:?}");
        }
        let _ = std::fs::remove_file(self.root.join(".editorconfig"));

        // Local History: revisions on open and save, diff, revert.
        if let Some(ed) = self.active_editor().cloned() {
            // Saves record their revision on the local-history thread: wait for both (the
            // UI thread may block here, the recording does not run on it).
            let wait_revisions = |want: usize| {
                let t0 = std::time::Instant::now();
                while history::revisions(&file).len() < want && t0.elapsed() < std::time::Duration::from_secs(5) {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                history::revisions(&file).len()
            };
            let before = wait_revisions(2);
            for line in ["y = 3\n", "z = 4\n"] {
                ed.update(cx, |e, _| {
                    let end = e.buffer.len_chars();
                    e.buffer.set_caret(end, false);
                    e.buffer.insert(line);
                });
                self.dispatch(Action::SaveAll, window, cx);
            }
            if wait_revisions(before + 2) < before + 2 {
                eprintln!("smoke-history: FAIL the two saves were not recorded within 5 s");
            }
            self.dispatch(Action::ShowLocalHistory, window, cx);
            let n = self.popup.as_ref().map(|p| p.items.len()).unwrap_or(0);
            eprintln!("smoke-history: popup -> {} ({n} revisions)", self.smoke_popup());
            let details: Vec<String> = self.popup.as_ref().map(|p| p.items.iter().map(|i| i.detail.clone()).collect()).unwrap_or_default();
            eprintln!("smoke-history: vs now -> {details:?}");
            self.smoke_press("down enter", window, cx);
            let tab = self.active.and_then(|i| match self.tabs.get(i) {
                Some(Tab::Diff(d)) => Some(d.read(cx).title.clone()),
                _ => None,
            });
            eprintln!("smoke-history: enter -> diff tab {tab:?}");
            self.open_file(&file, window, cx);
            self.dispatch(Action::ShowLocalHistory, window, cx);
            let last = n.saturating_sub(1);
            if let Some(p) = self.popup.as_mut() {
                p.selected = last;
            }
            self.smoke_press("ctrl-enter", window, cx);
            eprintln!("smoke-history: ctrl-enter on the oldest -> editor {:?} status {:?}", ed.read(cx).buffer.text(), self.status);
            self.dispatch(Action::Undo, window, cx);
            eprintln!("smoke-history: undo -> {:?}, revisions now {}", ed.read(cx).buffer.text(), history::revisions(&file).len());
        }
        let back = settings::load();
        eprintln!("smoke-settings: reloaded from disk -> theme={} size={}", back.theme, back.font_size);
        settings::apply(&Settings::default());
        let _ = settings::save(&Settings::default());
        eprintln!("smoke-settings: done");
        cx.quit();
    }

    /// LITEBRISK_IDE_SMOKE_SETPAGES: all pages, the search, the keyboard, a row opened by its name,
    /// the remembered page. With "hold:<page>" the dialog stays open on that page.
    pub(in crate::workspace) fn settings_pages_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = std::env::var("LITEBRISK_IDE_SMOKE_SETPAGES").unwrap_or_default();
        if let Some(id) = mode.strip_prefix("hold:") {
            self.open_settings_page(id, window);
            return cx.notify();
        }
        let failed = std::rc::Rc::new(std::cell::Cell::new(false));
        let bad = failed.clone();
        let check = move |ok: bool, what: &str| {
            bad.set(bad.get() || !ok);
            eprintln!("smoke-setpages: {what} -> {}", if ok { "ok" } else { "FAIL" });
        };
        let page = |t: &Self| t.settings_dialog.as_ref().map_or("closed", |d| PAGES[d.page].id);
        let before = settings::current();
        self.dispatch(Action::Settings, window, cx);
        check(page(self) == "appearance", "the first time it opens on Appearance");

        // The arrows go over all pages, Tab over every row of each and back to the search.
        self.smoke_press("up", window, cx);
        let (mut pages, mut rows) = (Vec::new(), Vec::new());
        for _ in 0..PAGES.len() {
            pages.push(page(self));
            for _ in 0..100 {
                self.smoke_press("tab", window, cx);
                match self.settings_dialog.as_ref().map(|d| d.focus) {
                    Some(Focus::Row(id)) => rows.push(id),
                    Some(Focus::Search) | None => break,
                    _ => {}
                }
            }
            self.smoke_press("down", window, cx);
        }
        check(pages == PAGES.iter().map(|p| p.id).collect::<Vec<_>>(), "down goes over every page");
        let shown: Vec<_> = PAGES.iter().flat_map(|p| p.groups).flat_map(|g| g.rows).filter(|r| r.takes_focus() && (r.when)(&before)).map(|r| r.id).collect();
        check(rows == shown, &format!("Tab goes over the {} rows in the order they are drawn", rows.len()));

        // Typing anywhere searches; the found row is marked and one Tab away.
        self.smoke_press("ctrl-f", window, cx);
        for c in "sticky".chars() {
            let keystroke = gpui::Keystroke { modifiers: Default::default(), key: c.to_string(), key_char: Some(c.to_string()) };
            self.on_key_down(&gpui::KeyDownEvent { keystroke, is_held: false }, window, cx);
        }
        let found = self.settings_dialog.as_ref().map(|d| (d.found.rows.clone(), d.shown_pages().len())).unwrap_or_default();
        check(page(self) == "editor.general" && found.0 == ["sticky_lines"] && found.1 == 2, &format!("the search finds a row: {found:?}"));
        self.smoke_press("tab space", window, cx);
        check(settings::sticky_lines() != before.sticky_lines, "Space turns the setting over at once");
        self.smoke_press("escape", window, cx);
        check(settings::sticky_lines() == before.sticky_lines && page(self) == "closed", "Escape takes it back and closes");
        self.dispatch(Action::Settings, window, cx);
        check(page(self) == "editor.general", "the page is remembered");

        // A choice goes by the arrows, a setting on another page shows by its name.
        self.settings_show_row("line_problems", window, cx);
        let d = self.settings_dialog.as_ref().map(|d| (d.focus, d.marked));
        check(page(self) == "editor.appearance" && d == Some((Focus::Row("line_problems"), Some("line_problems"))), "a row opens by its name, marked");
        self.smoke_press("left", window, cx);
        check(settings::current().line_problems != before.line_problems, "left takes the choice before");
        self.smoke_press("escape", window, cx);

        // What a page opens lies over the dialog and gives the keyboard back.
        self.open_settings_page("keymap", window);
        self.smoke_press("tab space", window, cx);
        check(self.popup.is_some(), "Keymap opens over the settings");
        self.smoke_press("escape", window, cx);
        check(self.popup.is_none() && page(self) == "keymap", "Escape closes only that");
        self.smoke_press("escape", window, cx);

        self.dispatch(Action::ProjectStructure, window, cx);
        check(page(self) == "project.structure", "Project Structure has its page");
        self.smoke_press("escape", window, cx);
        check(settings::to_json(&settings::current()) == settings::to_json(&before), "nothing was changed");
        eprintln!("smoke-setpages: {}", if failed.get() { "FAIL" } else { "all ok" });
        cx.quit();
    }
}
