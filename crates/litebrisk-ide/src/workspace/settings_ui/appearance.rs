//! Settings › Appearance & Behavior, and Keymap.

use super::super::PopupKind;
use super::page::{check, group, page, row, Control, Page};
use i18n::{mark, tr};
use settings::{PowerSaving, ShownShortcuts};

pub(super) const PAGES: &[Page] = &[
    page("behavior", mark("Appearance & Behavior"), 0, &[]),
    page(
        "appearance",
        mark("Appearance"),
        1,
        &[
            group(
                "",
                &[
                    row("theme", mark("Theme"), Control::Themes).words("light dark high contrast color scheme look"),
                    row(
                        "theme_from_picture",
                        "",
                        Control::Open { value: |_, _| String::new(), button: mark("Theme from Picture…"), open: |t, w, cx| t.open_picture_theme(None, w, cx) },
                    ),
                    row("language", mark("Language"), Control::Language).words("locale translation"),
                    row(
                        "ui_style",
                        mark("UI style"),
                        Control::Choice { names: || vec![tr("Classic").into(), tr("Floating").into()], at: |s| s.floating as usize, set: |s, i| s.floating = i == 1 },
                    ),
                    row("ui_font_size", mark("UI font size"), Control::Stepper { show: |s| s.ui_font_size.to_string(), step: |s, d| s.ui_font_size += d }),
                ],
            ),
            group(
                mark("Window"),
                &[
                    check("animations", mark("Animate popups, dialogs and tool windows"), mark("(off: they appear at once)"), |s| &mut s.animations),
                    check("project_colors", mark("A color for every project"), mark("(on its badge in the title bar)"), |s| &mut s.project_colors),
                    check("memory_figure", mark("Show memory use in the status bar"), mark("(of Litebrisk IDE and what it started; a click lists them)"), |s| {
                        &mut s.memory_figure
                    }),
                ],
            ),
            group(
                mark("Taskbar button"),
                &[
                    check("taskbar_flash", mark("Flash when a long task ends"), mark("(while another window is active)"), |s| &mut s.taskbar_flash)
                        .when(|_| platform::taskbar::SUPPORTED),
                    check("taskbar_progress", mark("Show the progress of tests"), "", |s| &mut s.taskbar_progress).when(|_| platform::taskbar::SUPPORTED),
                    check("taskbar_recent", mark("List recent projects in its menu"), mark("(right-click the button)"), |s| &mut s.taskbar_recent)
                        .when(|_| platform::taskbar::SUPPORTED),
                ],
            ),
        ],
    ),
    page(
        "presentation",
        mark("Presentation"),
        1,
        &[group(
            "",
            &[
                row(
                    "shown_shortcuts",
                    mark("Pressed shortcuts"),
                    Control::Choice {
                        names: || {
                            let name = |s: &ShownShortcuts| match s {
                                ShownShortcuts::Off => tr("Off"),
                                ShownShortcuts::Presentation => tr("In Presentation Mode"),
                                ShownShortcuts::Always => tr("Always"),
                            };
                            ShownShortcuts::ALL.iter().map(|s| name(s).into()).collect()
                        },
                        at: |s| ShownShortcuts::ALL.iter().position(|x| *x == s.shown_shortcuts).unwrap_or(0),
                        set: |s, i| s.shown_shortcuts = ShownShortcuts::ALL[i],
                    },
                )
                .words("keys screencast"),
                row(
                    "presentation_font_size",
                    mark("Presentation size"),
                    Control::Stepper {
                        show: |s| s.presentation_font_size.to_string(),
                        step: |s, d| s.presentation_font_size = (s.presentation_font_size + d).clamp(settings::MIN_FONT_SIZE, settings::MAX_FONT_SIZE),
                    },
                )
                .words("font"),
            ],
        )],
    ),
    page(
        "notifications",
        mark("Notifications"),
        1,
        &[group(
            "",
            &[
                check("sound_when_done", mark("Play a sound when a long run ends"), mark("(while another window is active; another sound for a failure)"), |s| {
                    &mut s.sound_when_done
                }),
                check(
                    "shortcut_hints",
                    mark("Show the shortcut of what you click often"),
                    mark("(a small balloon after the third click, at most one a day)"),
                    |s| &mut s.shortcut_hints,
                ),
            ],
        )],
    ),
    page(
        "system",
        mark("System Settings"),
        1,
        &[
            group(
                "",
                &[
                    check("check_updates", mark("Check for updates automatically"), mark("(every three hours, on GitHub)"), |s| &mut s.check_updates),
                    check("my_day", mark("Count lines, tests, commits and time"), mark("(for Help › My Productivity; kept only on this computer)"), |s| &mut s.my_day)
                        .words("statistics"),
                ],
            ),
            group(
                mark("Power"),
                &[row(
                    "power_saving",
                    mark("Save power"),
                    Control::Choice {
                        names: || vec![tr("Automatic on battery").into(), tr("On").into(), tr("Off").into()],
                        at: |s| PowerSaving::ALL.iter().position(|p| *p == s.power_saving).unwrap_or(0),
                        set: |s, i| s.power_saving = PowerSaving::ALL[i],
                    },
                )
                .words("battery laptop slow animations indexing")],
            ),
            group(
                mark("Projects"),
                &[
                    check(
                        "project_setup",
                        mark("Offer to set up a project without an environment"),
                        mark("(environment, dependencies, run configurations)"),
                        |s| &mut s.project_setup,
                    ),
                    check("welcome_back", mark("Show what I was doing after a break"), mark("(in the empty editor area)"), |s| &mut s.welcome_back),
                    check(
                        "clipboard_links",
                        mark("Offer to clone a repository whose link was copied"),
                        mark("(reads the clipboard when no file is open)"),
                        |s| &mut s.clipboard_links,
                    ),
                ],
            ),
        ],
    ),
    page(
        "keymap",
        mark("Keymap"),
        0,
        &[group(
            "",
            &[row(
                "keymap",
                mark("Shortcuts"),
                Control::Open {
                    value: |t, _| t.keymap_summary(),
                    button: mark("Change Shortcuts…"),
                    open: |t, _, _| t.open_popup(PopupKind::Keymap),
                },
            )
            .words("keyboard hotkeys key bindings import")],
        )],
    ),
];
