//! The shortcuts that are pressed, shown on the screen with the names of their actions: for
//! lessons, calls and recordings. In Presentation Mode, always or never (Settings ›
//! Appearance; Show Pressed Shortcuts).
//!
//! What is typed is never shown: only keys with Ctrl, Alt or Win and the keys that type
//! nothing, and none at all in a password field.

use super::Workspace;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use gpui::prelude::*;
use gpui::{div, px, Context, Keystroke, Task, Window};
use i18n::{tr, trf};
use keymap::Action;
use settings::ShownShortcuts;
use std::time::Duration;

/// How long a shortcut stays after it was pressed.
const STAY: Duration = Duration::from_millis(1800);

/// Keys that type nothing, so they are shown without a modifier too.
const SPECIAL: [&str; 12] = ["escape", "enter", "tab", "backspace", "delete", "insert", "up", "down", "left", "right", "home", "end"];

/// Where a key was pressed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    Ide,
    /// The terminal or a program's console. It may be asking for a password, which only the
    /// program knows: Enter and Backspace would tell its length.
    Process,
    Password,
}

/// How the key is shown. None for one that types, or whose place is private.
fn shown(k: &Keystroke, place: Place) -> Option<String> {
    // AltGr arrives as Ctrl+Alt and still types.
    if place == Place::Password || crate::keys::typed_text(k).is_some() {
        return None;
    }
    let stroke = crate::keys::convert(k);
    if stroke.is_modifier_only() || stroke.key.is_empty() {
        return None;
    }
    let with_modifier = stroke.mods.ctrl || stroke.mods.alt || stroke.mods.meta;
    let function_key = stroke.key.strip_prefix('f').is_some_and(|n| n.parse::<u8>().is_ok());
    let special = function_key || SPECIAL.contains(&stroke.key.as_str()) || stroke.key.starts_with("page");
    (with_modifier || (special && place == Place::Ide)).then(|| stroke.to_string())
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Line {
    keys: String,
    /// What they did, when that was an action.
    title: Option<String>,
    times: u32,
}

#[derive(Default)]
pub(super) struct Overlay {
    line: Option<Line>,
    /// The line before this key press, to count repeated ones.
    before: Option<Line>,
    /// The first keys of a two-step shortcut.
    chord: Option<String>,
    hide: Option<Task<()>>,
}

impl Overlay {
    fn press(&mut self, keys: String) {
        let keys = match self.chord.take() {
            Some(first) => format!("{first}, {keys}"),
            None => keys,
        };
        self.before = self.line.take().filter(|l| l.keys == keys);
        let times = self.before.as_ref().filter(|l| l.title.is_none()).map_or(1, |l| l.times + 1);
        self.line = Some(Line { keys, title: None, times });
    }

    /// The keys pressed last started an action.
    fn name(&mut self, title: String) {
        if let Some(l) = self.line.as_mut() {
            l.times = self.before.as_ref().filter(|b| b.title.as_ref() == Some(&title)).map_or(1, |b| b.times + 1);
            l.title = Some(title);
        }
    }
}

/// What the action Show Pressed Shortcuts makes of the setting: it shows them when they do
/// not show now, and hides them when they do.
fn toggled(now: ShownShortcuts, presenting: bool) -> ShownShortcuts {
    match (now, presenting) {
        (ShownShortcuts::Always | ShownShortcuts::Presentation, true) => ShownShortcuts::Off,
        (ShownShortcuts::Always, false) | (ShownShortcuts::Off, true) => ShownShortcuts::Presentation,
        (ShownShortcuts::Off | ShownShortcuts::Presentation, false) => ShownShortcuts::Always,
    }
}

impl Workspace {
    pub(super) fn shortcuts_shown(&self) -> bool {
        match settings::shown_shortcuts() {
            ShownShortcuts::Off => false,
            ShownShortcuts::Presentation => self.presenting(),
            ShownShortcuts::Always => true,
        }
    }

    /// Called with every key press, before anything handles it.
    pub(super) fn note_key(&mut self, k: &Keystroke, window: &Window, cx: &mut Context<Self>) {
        if !self.shortcuts_shown() {
            return;
        }
        let place = if self.db.in_password(cx) {
            Place::Password
        } else if self.terminal_focused(window, cx) || self.run_panel_focused(window, cx) || self.python_console_focused(window, cx) {
            Place::Process
        } else {
            Place::Ide
        };
        match shown(k, place) {
            Some(keys) => {
                self.look.shortcuts.press(keys);
                self.shortcut_stays(cx);
            }
            // The second step of a shortcut that types is not one: it was given up.
            None if !crate::keys::convert(k).is_modifier_only() => self.look.shortcuts.chord = None,
            None => {}
        }
    }

    /// The keys pressed are the first step of a two-step shortcut.
    pub(super) fn note_chord(&mut self) {
        let o = &mut self.look.shortcuts;
        o.chord = o.line.as_ref().map(|l| l.keys.clone());
    }

    /// A shortcut started `action`; `tapped` for a modifier pressed twice, which is no key press.
    pub(super) fn note_action(&mut self, action: Action, tapped: bool, cx: &mut Context<Self>) {
        if !self.shortcuts_shown() || action == Action::ToggleShownShortcuts {
            return;
        }
        if tapped {
            let Some(keys) = self.resolver.keymap().shortcut_label(action) else { return };
            self.look.shortcuts.press(keys);
        }
        self.look.shortcuts.name(tr(action.info().title).trim_end_matches(['.', '…']).to_string());
        self.shortcut_stays(cx);
    }

    fn shortcut_stays(&mut self, cx: &mut Context<Self>) {
        self.look.shortcuts.hide = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STAY).await;
            let _ = this.update(cx, |this, cx| {
                this.look.shortcuts = Overlay::default();
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn toggle_shown_shortcuts(&mut self, cx: &mut Context<Self>) {
        let to = toggled(settings::shown_shortcuts(), self.presenting());
        let s = settings::Settings { shown_shortcuts: to, ..settings::current() };
        settings::apply(&s);
        self.status = match settings::save(&s) {
            Ok(()) => match to {
                ShownShortcuts::Off => tr("Pressed shortcuts are not shown").into(),
                ShownShortcuts::Presentation => tr("Pressed shortcuts are shown in Presentation Mode").into(),
                ShownShortcuts::Always => tr("Pressed shortcuts are shown").into(),
            },
            Err(e) => trf("Cannot save settings: {err}", &[("err", &e.to_string())]),
        };
        self.look.shortcuts = Overlay::default();
        cx.notify();
    }

    pub(super) fn render_shown_shortcuts(&self) -> Option<gpui::AnyElement> {
        let l = self.look.shortcuts.line.as_ref()?;
        let k = if self.presenting() { 1.4 } else { 1. };
        Some(
            div()
                .absolute()
                .left_0()
                .bottom(ui_px(44.))
                .w_full()
                .flex()
                .justify_center()
                .child(
                    div()
                        .max_w(gpui::relative(0.9))
                        .px(ui_px(16. * k))
                        .py(ui_px(9. * k))
                        .flex()
                        .items_center()
                        .gap(ui_px(12. * k))
                        .rounded(px(10.))
                        .bg(Theme::panel())
                        .border_1()
                        .border_color(Theme::divider())
                        .map(ui_kit::floating)
                        .text_size(ui_px(17. * k))
                        .text_color(Theme::text())
                        .child(div().flex_none().font_weight(gpui::FontWeight::SEMIBOLD).child(l.keys.clone()))
                        .children(l.title.clone().map(|t| div().min_w_0().truncate().text_color(Theme::text_muted()).child(t)))
                        .when(l.times > 1, |d| d.child(div().flex_none().text_color(Theme::accent()).child(format!("×{}", l.times)))),
                )
                .into_any_element(),
        )
    }

    /// Smokes: what the overlay says.
    #[cfg(feature = "smoke")]
    pub(super) fn shown_shortcut_for_smoke(&self) -> String {
        self.look.shortcuts.line.as_ref().map_or(String::new(), |l| format!("{} | {} | {}", l.keys, l.title.as_deref().unwrap_or(""), l.times))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &str, types: Option<&str>) -> Keystroke {
        Keystroke { key_char: types.map(String::from), ..Keystroke::parse(s).unwrap() }
    }

    #[test]
    fn typed_text_is_never_shown() {
        for (k, types) in [("a", Some("a")), ("shift-a", Some("A")), ("space", None), ("5", Some("5")), ("ctrl-alt-q", Some("@")), ("я", Some("я")), ("a", None), ("shift-ё", None)] {
            for place in [Place::Ide, Place::Process, Place::Password] {
                assert_eq!(shown(&key(k, types), place), None, "{k}");
            }
        }
    }

    #[test]
    fn shortcuts_and_special_keys_are_shown() {
        for (k, label) in [("ctrl-shift-f", "Ctrl+Shift+F"), ("alt-enter", "Alt+Enter"), ("f2", "F2"), ("shift-f10", "Shift+F10"), ("escape", "Esc"), ("ctrl-?", "Ctrl+Shift+/"), ("pageup", "PageUp")] {
            assert_eq!(shown(&key(k, None), Place::Ide).as_deref(), Some(label));
        }
        // Enter comes with a control character.
        assert!(shown(&key("enter", Some("\n")), Place::Ide).is_some());
    }

    #[test]
    fn private_places() {
        for k in ["ctrl-shift-f", "enter", "backspace", "ctrl-v", "f2"] {
            assert_eq!(shown(&key(k, None), Place::Password), None, "{k}");
        }
        assert_eq!(shown(&key("backspace", None), Place::Process), None);
        assert_eq!(shown(&key("enter", None), Place::Process), None);
        assert!(shown(&key("ctrl-c", None), Place::Process).is_some());
    }

    #[test]
    fn repeats_are_counted() {
        let mut o = Overlay::default();
        let line = |o: &Overlay| o.line.clone().map(|l| (l.keys, l.title, l.times)).unwrap();
        o.press("Down".into());
        o.press("Down".into());
        assert_eq!(line(&o), ("Down".into(), None, 2));
        for n in 1..=3 {
            o.press("Ctrl+D".into());
            o.name("Duplicate".into());
            assert_eq!(line(&o), ("Ctrl+D".into(), Some("Duplicate".into()), n));
        }
        // The same keys did something else.
        o.press("Ctrl+D".into());
        o.name("Compare".into());
        assert_eq!(line(&o).2, 1);
        o.press("Ctrl+D".into());
        assert_eq!(line(&o), ("Ctrl+D".into(), None, 1));
    }

    #[test]
    fn two_step_shortcuts_are_one_line() {
        let mut o = Overlay::default();
        o.press("Ctrl+K".into());
        o.chord = Some("Ctrl+K".into());
        o.press("Ctrl+C".into());
        assert_eq!(o.line.as_ref().map(|l| l.keys.as_str()), Some("Ctrl+K, Ctrl+C"));
        o.press("Ctrl+C".into());
        assert_eq!(o.line.as_ref().map(|l| l.keys.as_str()), Some("Ctrl+C"));
    }

    #[test]
    fn the_action_shows_what_is_hidden_and_hides_what_is_shown() {
        use ShownShortcuts::*;
        let visible = |s, presenting| s == Always || (s == Presentation && presenting);
        for s in ShownShortcuts::ALL {
            for presenting in [false, true] {
                assert_ne!(visible(s, presenting), visible(toggled(s, presenting), presenting), "{s:?} {presenting}");
            }
        }
    }
}
