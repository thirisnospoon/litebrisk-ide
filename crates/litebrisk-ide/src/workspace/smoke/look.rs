//! LITEBRISK_IDE_SMOKE_LOOK=1 with the settings in an empty temporary folder: Theme from
//! Picture (a file that is no picture, a picture, saved, changed, deleted), Presentation Mode
//! and the shown shortcuts, My Productivity's counting, and the history slider over a file with
//! commits and saves. Exits with 1 on a failure. `=theme`, `=presentation`, `=myday` and
//! `=slider` stay open there (for ui-shot).

use crate::my_day::Stats;
use crate::workspace::Workspace;
use gpui::{AsyncWindowContext, Context, WeakEntity, Window};
use keymap::Action;
use std::path::Path;
use std::time::Duration;

const PAST: [&str; 3] = ["def one():\n    return 1\n", "def one():\n    return 1\n\n\ndef two():\n    return 2\n", "def first():\n    return 1\n\n\ndef two():\n    return 2\n\n\nprint(first() + two())\n"];

fn run_git(dir: &Path, args: &[&str]) -> bool {
    let mut c = std::process::Command::new("git");
    platform::process::no_window(&mut c);
    c.arg("-C").arg(dir).args(["-c", "user.name=Ada Example", "-c", "user.email=ada@example.com", "-c", "core.autocrlf=false"]).args(args);
    c.output().is_ok_and(|o| o.status.success())
}

/// A dark blue night with a small orange moon.
fn picture(path: &Path) -> bool {
    let p = image::RgbaImage::from_fn(320, 200, |x, y| {
        let moon = x.abs_diff(230).pow(2) + y.abs_diff(60).pow(2) < 900;
        image::Rgba(if moon { [240, 140, 50, 255] } else { [20, 32 + (y / 8) as u8, 70, 255] })
    });
    p.save(path).is_ok()
}

impl Workspace {
    pub(in crate::workspace) fn look_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let which = std::env::var("LITEBRISK_IDE_SMOKE_LOOK").unwrap_or_default();
        let root = self.root.clone();
        let file = root.join("night.py");
        let (png, text) = (root.join("night_sky.png"), root.join("not a picture.png"));
        let made = run_git(&root, &["init", "-q", "-b", "main"])
            && PAST.iter().enumerate().all(|(i, t)| std::fs::write(&file, t).is_ok() && run_git(&root, &["add", "night.py"]) && run_git(&root, &["commit", "-q", "-m", &format!("Step {}", i + 1)]))
            && std::fs::write(&text, "text").is_ok()
            && picture(&png);
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            let mut failed = false;
            let mut check = |ok: bool, what: String| {
                eprintln!("smoke-look: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            check(made, "a repository with three commits, a picture".into());
            pause(400).await;
            let run = |cx: &mut AsyncWindowContext, this: &WeakEntity<Workspace>, a: Action| {
                let _ = this.update_in(cx, |t, window, cx| t.dispatch(a, window, cx));
            };
            let press = |cx: &mut AsyncWindowContext, this: &WeakEntity<Workspace>, keys: &str| {
                let _ = this.update_in(cx, |t, window, cx| t.smoke_press(keys, window, cx));
            };
            let _ = this.update_in(cx, |t, window, cx| {
                t.set_git(git::Repo::discover(&t.root).map(|repo| crate::workspace::git_ui::Git::new(repo, cx)), cx);
                t.open_file(&file, window, cx)
            });
            pause(300).await;

            if matches!(which.as_str(), "1" | "theme") {
                run(cx, &this, Action::ThemeFromPicture);
                let read = async |cx: &mut AsyncWindowContext, p: &Path| {
                    let _ = this.update(cx, |t, cx| t.read_theme_picture(p.to_path_buf(), cx));
                    for _ in 0..100 {
                        pause(50).await;
                        if let Ok(Some(d)) = this.update(cx, |t, cx| t.picture_theme_for_smoke(cx)) {
                            return d;
                        }
                    }
                    Default::default()
                };
                let d = read(cx, &text).await;
                check(d.0.is_some() && d.1.is_none(), format!("no picture: {d:?}"));
                let d = read(cx, &png).await;
                check(d == (None, Some(false), "Night sky".into()), format!("picture: {d:?}"));
                if which == "theme" {
                    return;
                }
                press(cx, &this, "enter");
                let id = settings::current().theme;
                let used = themes::active();
                let stored = platform::dirs::config_dir().join("themes").join(format!("{id}.json"));
                check(id == "user-night-sky" && used.name == "Night sky" && !used.light && stored.is_file(), format!("saved and used: {id}, {}", used.name));
                // Changed: the light kind.
                let _ = this.update_in(cx, |t, window, cx| t.open_picture_theme(Some(&id), window, cx));
                press(cx, &this, "tab tab space shift-tab shift-tab shift-tab enter");
                check(settings::current().theme == id && themes::active().light, "changed to light".into());
                let _ = this.update_in(cx, |t, window, cx| t.open_picture_theme(Some(&id), window, cx));
                press(cx, &this, "shift-tab shift-tab shift-tab enter");
                check(stored.is_file(), "Delete asks first".into());
                press(cx, &this, "enter");
                check(!stored.is_file() && settings::current().theme == "light" && themes::find(&id).is_none(), format!("deleted, now {}", settings::current().theme));
                let dark = settings::Settings { theme: settings::DEFAULT_THEME.into(), ..settings::current() };
                settings::apply(&dark);
            }

            if matches!(which.as_str(), "1" | "presentation") {
                settings::zoom(Some(2.));
                let before = (settings::font_size(), this.update(cx, |t, _| t.zen_for_smoke()).unwrap_or_default());
                run(cx, &this, Action::TogglePresentationMode);
                pause(200).await;
                let s = this.update(cx, |t, _| t.zen_for_smoke()).unwrap_or_default();
                check(s.contains("Presentation") && s.contains("left=false") && s.contains("bars_hidden=true") && settings::font_size() == settings::current().presentation_font_size, format!("presentation: {s}, font {}", settings::font_size()));
                let shown = |cx: &mut AsyncWindowContext| this.update(cx, |t, _| t.shown_shortcut_for_smoke()).unwrap_or_default();
                press(cx, &this, "ctrl-shift-f");
                let now = shown(cx);
                check(now == "Ctrl+Shift+F | Find in Files | 1", format!("shortcut shown: {now:?}"));
                press(cx, &this, "escape");
                let _ = this.update_in(cx, |t, window, cx| t.smoke_type("s3cret", window, cx));
                press(cx, &this, "s shift-s space");
                let now = shown(cx);
                check(now.starts_with("Esc |"), format!("typed text is not shown: {now:?}"));
                press(cx, &this, "ctrl-z ctrl-d ctrl-d");
                let now = shown(cx);
                check(now.ends_with("| 2"), format!("repeated: {now:?}"));
                if which == "presentation" {
                    return;
                }
                pause(2200).await;
                check(shown(cx).is_empty(), "the overlay goes away".into());
                press(cx, &this, "ctrl-z ctrl-z");
                run(cx, &this, Action::TogglePresentationMode);
                let after = (settings::font_size(), this.update(cx, |t, _| t.zen_for_smoke()).unwrap_or_default());
                check(before == after, format!("as before: {after:?}"));
                press(cx, &this, "ctrl-shift-f escape");
                check(shown(cx).is_empty(), "nothing is shown outside the mode".into());
                run(cx, &this, Action::ToggleShownShortcuts);
                press(cx, &this, "ctrl-shift-f escape");
                check(!shown(cx).is_empty(), "shown on its own".into());
                run(cx, &this, Action::ToggleShownShortcuts);
                settings::zoom(None);
            }

            if matches!(which.as_str(), "1" | "myday") {
                let count = async |cx: &mut AsyncWindowContext| {
                    run(cx, &this, Action::MyProductivity);
                    pause(400).await;
                    let s = this.update(cx, |t, _| t.my_day_for_smoke()).ok().flatten();
                    s.unwrap_or_default()
                };
                let before = count(cx).await;
                press(cx, &this, "escape ctrl-end");
                for part in ["a", " = 1", "\n", "b", " = 2"] {
                    let _ = this.update_in(cx, |t, window, cx| match t.active_editor().cloned() {
                        Some(e) if part == "\n" => e.update(cx, |e, _| e.buffer.newline()),
                        _ => t.smoke_type(part, window, cx),
                    });
                }
                crate::my_day::committed();
                crate::my_day::tests_passed([(&None, "t::a"), (&None, "t::a"), (&None, "t::b")].into_iter());
                crate::my_day::save();
                let after = count(cx).await;
                let gained = Stats { lines: after.lines - before.lines, tests: after.tests, commits: after.commits, time_ms: 0 };
                check(gained == Stats { lines: 2, tests: 2, commits: 1, time_ms: 0 }, format!("My Productivity: {gained:?}"));
                if which == "myday" {
                    return;
                }
                press(cx, &this, "escape");
                settings::apply(&settings::Settings { my_day: false, ..settings::current() });
                crate::my_day::committed();
                check(crate::my_day::read().is_ok_and(|d| d.values().map(|s| s.commits).sum::<u64>() == 1), "nothing is counted when it is off".into());
                settings::apply(&settings::Settings { my_day: true, ..settings::current() });
                check(crate::my_day::clear().is_ok() && crate::my_day::read().is_ok_and(|d| d.is_empty()), "cleared".into());
                let _ = this.update_in(cx, |t, window, cx| {
                    if let Some(e) = t.active_editor().cloned() {
                        e.update(cx, |e, cx| e.replace_all_text(PAST[2], cx));
                    }
                    t.dispatch(Action::SaveAll, window, cx);
                });
            }

            if matches!(which.as_str(), "1" | "slider") {
                let text_now = |cx: &mut AsyncWindowContext| {
                    this.update(cx, |t, cx| t.editors().find(|e| e.read(cx).path.as_deref() == Some(&*file)).map(|e| e.read(cx).buffer.text())).ok().flatten().unwrap_or_default()
                };
                let before = text_now(cx);
                run(cx, &this, Action::ShowTimeLine);
                let settled = async |cx: &mut AsyncWindowContext| {
                    for _ in 0..100 {
                        pause(50).await;
                        if let Ok(Some(s)) = this.update(cx, |t, cx| t.slider_for_smoke(cx)) {
                            if s.0 > 0 && s.2 {
                                return s;
                            }
                        }
                    }
                    Default::default()
                };
                let s = settled(cx).await;
                check(s.0 >= 4 && s.1 == s.0 - 1 && s.3 == before, format!("slider: {} moments, at {}", s.0, s.1));
                press(cx, &this, "home");
                let s = settled(cx).await;
                check(s.1 == 0 && s.3 == PAST[0], format!("the oldest: {:?}", s.3));
                press(cx, &this, "right");
                settled(cx).await;
                pause(200).await;
                let s = settled(cx).await;
                check(s.3 == PAST[1] && s.4 == 1, format!("the next: {:?}, {} changes", s.3, s.4));
                if which == "slider" {
                    return;
                }
                // Keys that would edit or type do nothing to the file.
                press(cx, &this, "ctrl-d ctrl-y delete backspace x");
                check(text_now(cx) == before, "the file is not touched".into());
                press(cx, &this, "ctrl-enter");
                let closed = this.update(cx, |t, cx| t.slider_for_smoke(cx).is_none()).unwrap_or_default();
                check(closed && text_now(cx) == PAST[1], "restored".into());
                press(cx, &this, "ctrl-z");
                check(text_now(cx) == before, "one step back".into());
                run(cx, &this, Action::ShowTimeLine);
                settled(cx).await;
                press(cx, &this, "left escape");
                let open = this.update(cx, |t, cx| t.slider_for_smoke(cx).is_some()).unwrap_or(true);
                check(!open && text_now(cx) == before, "Esc leaves the file as it was".into());
            }
            eprintln!("smoke-look: {}", if failed { "FAILED" } else { "passed" });
            let _ = this.update(cx, |_, cx| cx.quit());
            if failed {
                std::process::exit(1);
            }
        })
        .detach();
    }
}
