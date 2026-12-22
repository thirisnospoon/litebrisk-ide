//! The first-run setup: one window on the very first start with what people set first (the
//! language, the look, the fonts, a few switches). Everything applies at once; Start Working
//! keeps it, Esc or Skip goes back to what was there. Help › First-Run Setup opens it again.

use super::menu_ui::Entry;
use super::theme_ui;
use super::Workspace;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use gpui::prelude::*;
use gpui::{div, px, Context, KeyDownEvent, Pixels, Point, ScrollHandle, Window};
use i18n::{mark, tr};
use settings::{LineProblems, Settings};
use std::cell::Cell;
use std::rc::Rc;

/// `0` keeps the setup from opening by itself (`scripts/ui-shot.ps1`).
const VAR: &str = "LITEBRISK_IDE_FIRST_RUN";

/// A yes / no setting offered here.
struct Switch {
    label: &'static str,
    get: fn(&Settings) -> bool,
    set: fn(&mut Settings, bool),
}

/// The switches, in order. A new one is a new entry; about ten fit a small screen.
const SWITCHES: &[Switch] = &[
    Switch { label: mark("Show inlay hints (inferred types, parameter names)"), get: |s| s.inlay_hints, set: |s, on| s.inlay_hints = on },
    Switch { label: mark("Show usages above classes and functions"), get: |s| s.code_vision_usages, set: |s, on| s.code_vision_usages = on },
    Switch { label: mark("Color matching brackets by depth"), get: |s| s.rainbow_brackets, set: |s, on| s.rainbow_brackets = on },
    Switch {
        label: mark("Show problems at the end of the line"),
        get: |s| s.line_problems != LineProblems::Off,
        set: |s, on| s.line_problems = if on { LineProblems::All } else { LineProblems::Off },
    },
    Switch { label: mark("Show who last changed the caret's line"), get: |s| s.line_blame, set: |s, on| s.line_blame = on },
    Switch { label: mark("Show a map of the file in the scrollbar"), get: |s| s.scrollbar_map, set: |s, on| s.scrollbar_map = on },
    Switch { label: mark("Reformat code on save"), get: |s| s.reformat_on_save, set: |s, on| s.reformat_on_save = on },
    Switch { label: mark("Check spelling in comments and strings"), get: |s| s.spell_check, set: |s, on| s.spell_check = on },
    Switch { label: mark("Vim keys in the editor"), get: |s| s.vim_mode, set: |s, on| s.vim_mode = on },
    Switch { label: mark("Check for updates automatically"), get: |s| s.check_updates, set: |s, on| s.check_updates = on },
];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Ctl {
    Language,
    Style(bool),
    UiSize(i8),
    Font,
    Size(i8),
    Switch(usize),
    Themes,
    Skip,
    Start,
}

/// Every control, in Tab order.
fn controls() -> Vec<Ctl> {
    use Ctl::*;
    let mut v = vec![Language, Style(false), Style(true), UiSize(-1), UiSize(1), Font, Size(-1), Size(1)];
    v.extend((0..SWITCHES.len()).map(Switch));
    v.extend([Themes, Skip, Start]);
    v
}

type MenuAnchor = Rc<Cell<Point<Pixels>>>;

pub(super) struct FirstRun {
    /// The settings when it opened: what Skip goes back to.
    orig: Settings,
    draft: Settings,
    kb: Option<Ctl>,
    scroll: ScrollHandle,
    bar: crate::scrollbar::BarState,
    language_at: MenuAnchor,
    font_at: MenuAnchor,
}

/// Whether this start is the first one of a new installation. Asked before anything is written
/// to the settings folder: an updated Litebrisk IDE always finds files there, also when no
/// setting was ever changed. Not in smokes and measurements.
pub fn wanted() -> bool {
    let helper = |k: &str| k.starts_with("LITEBRISK_IDE_OPEN_") || k.starts_with("LITEBRISK_IDE_BUDGET");
    !crate::smoke::active()
        && std::env::var(VAR).as_deref() != Ok("0")
        && !std::env::vars_os().any(|(k, _)| helper(&k.to_string_lossy()))
        && platform::dirs::is_unused(&platform::dirs::config_dir())
}

impl Workspace {
    /// Opens the setup once the first frame is on screen, so the start is as fast as any other.
    pub(crate) fn first_run_after_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.on_next_frame(window, |this, window, cx| this.open_first_run(window, cx));
        window.refresh();
    }

    pub(super) fn open_first_run(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let s = settings::current();
        let scroll = ScrollHandle::new();
        theme_ui::grid_reveal(&s.theme, &scroll);
        self.popup = None;
        self.first_run = Some(FirstRun { orig: s.clone(), draft: s, kb: None, scroll, bar: Default::default(), language_at: Default::default(), font_at: Default::default() });
        cx.notify();
    }

    pub(super) fn first_run_edit(&mut self, f: impl FnOnce(&mut Settings), window: &mut Window) {
        let Some(mut d) = self.first_run.take() else { return };
        f(&mut d.draft);
        self.show_settings(&mut d.draft, window);
        self.first_run = Some(d);
    }

    fn first_run_theme(&mut self, id: &'static str, window: &mut Window, _: &mut Context<Self>) {
        self.first_run_edit(|s| s.theme = id.into(), window);
    }

    fn first_run_close(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.first_run.take() else { return };
        let mut s = if keep { d.draft } else { d.orig };
        self.show_settings(&mut s, window);
        // Skipped too: the file says that the choice was made.
        if let Err(e) = settings::save(&s) {
            self.status = i18n::trf("Cannot save settings: {err}", &[("err", &e.to_string())]);
        }
        self.focus_editor(window, cx);
        cx.notify();
    }

    pub(super) fn first_run_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.first_run.as_mut() else { return };
        let k = &e.keystroke;
        match k.key.as_str() {
            "escape" => return self.first_run_close(false, window, cx),
            "enter" => {
                let keep = d.kb != Some(Ctl::Skip);
                return self.first_run_close(keep, window, cx);
            }
            "tab" => {
                let all = controls();
                let n = all.len();
                let at = d.kb.and_then(|c| all.iter().position(|x| *x == c));
                d.kb = Some(all[match (at, k.modifiers.shift) {
                    (None, false) => 0,
                    (None, true) => n - 1,
                    (Some(i), false) => (i + 1) % n,
                    (Some(i), true) => (i + n - 1) % n,
                }]);
            }
            "space" => {
                if let Some(c) = d.kb {
                    self.first_run_press(c, window, cx);
                }
            }
            // Nothing else here takes the arrows: they always move through the themes.
            key => {
                if let Some(id) = theme_ui::grid_step(&d.draft.theme, key) {
                    d.kb = Some(Ctl::Themes);
                    theme_ui::grid_reveal(id, &d.scroll);
                    self.first_run_theme(id, window, cx);
                }
            }
        }
        cx.notify();
    }

    fn first_run_press(&mut self, c: Ctl, window: &mut Window, cx: &mut Context<Self>) {
        match c {
            Ctl::Language => {
                let Some(d) = self.first_run.as_ref() else { return };
                let entries = super::settings_ui::language_entries(&d.draft.language, |this, code, window| this.first_run_edit(|s| s.language = code.into(), window));
                self.open_menu(d.language_at.get(), entries, cx);
            }
            Ctl::Font => {
                let Some(d) = self.first_run.as_ref() else { return };
                let (at, now) = (d.font_at.get(), d.draft.editor_font.clone());
                let entries = super::settings_ui::font_choices(&now, window)
                    .into_iter()
                    .map(|f| Entry::Item {
                        shortcut: if f.eq_ignore_ascii_case(&now) { "\u{2713}".into() } else { String::new() },
                        label: f.clone(),
                        enabled: true,
                        run: Rc::new(move |this: &mut Workspace, w: &mut Window, _: &mut Context<Workspace>| this.first_run_edit(|s| s.editor_font = f.clone(), w)),
                    })
                    .collect();
                self.open_menu(at, entries, cx);
            }
            Ctl::Style(floating) => self.first_run_edit(|s| s.floating = floating, window),
            Ctl::UiSize(d) => self.first_run_edit(|s| s.ui_font_size += d as f32, window),
            Ctl::Size(d) => self.first_run_edit(|s| s.font_size += d as f32, window),
            Ctl::Switch(i) => self.first_run_edit(|s| (SWITCHES[i].set)(s, !(SWITCHES[i].get)(s)), window),
            Ctl::Themes => {}
            Ctl::Skip => return self.first_run_close(false, window, cx),
            Ctl::Start => return self.first_run_close(true, window, cx),
        }
        cx.notify();
    }

    fn first_run_click(c: Ctl, cx: &mut Context<Self>) -> super::settings_ui::ClickHandler {
        Box::new(cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, window, cx| {
            if let Some(d) = this.first_run.as_mut() {
                d.kb = Some(c);
            }
            this.first_run_press(c, window, cx);
        }))
    }

    pub(super) fn render_first_run(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let d = self.first_run.as_ref()?;
        let (s, kb) = (&d.draft, d.kb);
        let chip = |id: &'static str, label: String, on: bool, c: Ctl, cx: &mut Context<Self>| {
            ui_kit::chip(id, label, on, kb == Some(c)).on_click(Self::first_run_click(c, cx))
        };
        // A button that opens a menu under it.
        let menu = |id: &'static str, label: String, at: &MenuAnchor, c: Ctl, cx: &mut Context<Self>| {
            let at = at.clone();
            div().relative().min_w_0().child(chip(id, format!("{label}  \u{25be}"), false, c, cx)).child(
                gpui::canvas(move |b, _, _| at.set(gpui::point(b.origin.x, b.origin.y + b.size.height + px(2.))), |_, _, _, _| {}).absolute().top_0().left_0().size_full(),
            )
        };
        let stepper = |ids: [&'static str; 2], value: f32, c: fn(i8) -> Ctl, cx: &mut Context<Self>| {
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(chip(ids[0], "−".into(), false, c(-1), cx))
                .child(div().w(ui_px(34.)).flex().justify_center().child(format!("{value}")))
                .child(chip(ids[1], "+".into(), false, c(1), cx))
        };
        let row = |label: &'static str, value: gpui::Div| {
            div()
                .flex_shrink_0()
                .min_h(ui_px(36.))
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().w(ui_px(120.)).flex_shrink_0().line_height(gpui::relative(1.2)).text_color(Theme::text_muted()).child(label))
                .child(value.flex_1().min_w_0())
        };
        let style = div()
            .flex()
            .gap(px(6.))
            .child(chip("fr-classic", tr("Classic").into(), !s.floating, Ctl::Style(false), cx))
            .child(chip("fr-floating", tr("Floating").into(), s.floating, Ctl::Style(true), cx));
        let font = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(menu("fr-font", s.editor_font.clone(), &d.font_at, Ctl::Font, cx))
            .child(stepper(["fr-size-less", "fr-size-more"], s.font_size, Ctl::Size, cx));
        let switches = SWITCHES.iter().enumerate().map(|(i, w)| {
            let c = Ctl::Switch(i);
            let check = ui_kit::checkbox(("fr-switch", i), (w.get)(s), kb == Some(c), tr(w.label), "").on_click(Self::first_run_click(c, cx));
            div().flex_shrink_0().min_h(ui_px(26.)).flex().items_center().child(check)
        });
        let switches = switches.collect::<Vec<_>>();
        let left = div()
            .id("fr-left")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .child(row(tr("Language"), div().flex().child(menu("fr-language", super::settings_ui::language_label(&s.language), &d.language_at, Ctl::Language, cx))))
            .child(row(tr("UI style"), style))
            .child(row(tr("UI font size"), stepper(["fr-ui-less", "fr-ui-more"], s.ui_font_size, Ctl::UiSize, cx)))
            .child(row(tr("Code font"), font))
            .child(div().flex_shrink_0().h(px(1.)).my(px(8.)).bg(Theme::divider()))
            .children(switches);
        let grid = theme_ui::theme_grid(&s.theme, kb == Some(Ctl::Themes), gpui::relative(1.).into(), (&d.scroll, &d.bar), Self::first_run_theme, None, cx);
        let button = |id: &'static str, label: &'static str, primary: bool, c: Ctl, cx: &mut Context<Self>| {
            ui_kit::button(id, label, true, primary)
                .text_size(ui_px(13.))
                .px(px(16.))
                .when(kb == Some(c), |b| b.child(ui_kit::focus_ring(ui_kit::RADIUS, if primary { 3. } else { 0. })))
                .on_click(Self::first_run_click(c, cx))
        };
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .justify_center()
                .items_center()
                .occlude()
                .child(
                    div()
                        .id("first-run")
                        .w(px(900.))
                        .max_w(gpui::relative(0.95))
                        .h(px(560.))
                        .max_h(gpui::relative(0.94))
                        .flex()
                        .flex_col()
                        .bg(Theme::panel())
                        .border_1()
                        .border_color(Theme::divider())
                        .rounded(px(12.))
                        .map(ui_kit::floating)
                        .text_size(ui_px(13.))
                        .text_color(Theme::text())
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(22.))
                                .pt(px(16.))
                                .pb(px(12.))
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .child(
                                    div()
                                        .size(ui_px(36.))
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(9.))
                                        .bg(Theme::accent())
                                        .child(crate::icons::ui_icon("zap", 18., Theme::on_accent())),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .child(div().text_size(ui_px(16.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Welcome to Litebrisk IDE")))
                                        .child(div().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(tr("Make it yours. All of this can be changed later in Settings."))),
                                ),
                        )
                        .child(div().flex_1().min_h_0().px(px(22.)).flex().gap(px(24.)).child(left).child(div().flex_shrink_0().h_full().child(grid)))
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(22.))
                                .py(px(12.))
                                .border_t_1()
                                .border_color(Theme::divider())
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(div().flex_1().min_w_0().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(tr("Light themes are below the dark ones. The arrow keys move through them all.")))
                                .child(button("fr-skip", tr("Skip"), false, Ctl::Skip, cx))
                                .child(button("fr-start", tr("Start Working"), true, Ctl::Start, cx)),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each switch reads what it writes, and changes nothing else.
    #[test]
    fn switches_set_their_own_setting() {
        for w in SWITCHES {
            let mut s = Settings::default();
            let before = (w.get)(&s);
            (w.set)(&mut s, !before);
            assert_eq!((w.get)(&s), !before, "{}", w.label);
            (w.set)(&mut s, before);
            assert_eq!(s, Settings::default(), "{}", w.label);
        }
    }
}
