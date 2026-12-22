//! `LITEBRISK_IDE_SMOKE_VIM=1` on an empty folder: Vim mode in the real editor. Writes `vim.py`,
//! `other.py` and a long `big.py`. Key events go through the window as the system's do: what no
//! shortcut and no command takes is typed through the input handler. Checks that nothing
//! changes while the mode is off, commands, visual modes, `.`, undo, search, `:` commands,
//! folds, tabs, Back, live templates, popups, a Cyrillic layout, the shortcuts that stay the
//! IDE's, and how long a command takes in 5,000 lines. Exits with code 1 on a failed check.
//! `=hold` leaves a selection, matches and relative line numbers on screen, `=settings` the
//! mode's section of Settings.
//!
//! Typing latency with the mode on: `LITEBRISK_IDE_SMOKE_TYPING=1` with `"vim_mode": true` in
//! settings.json.

use crate::workspace::Workspace;
use gpui::{AsyncWindowContext, Context, Keystroke, Modifiers, WeakEntity, Window};
use keymap::Action;
use std::time::{Duration, Instant};

const SRC: &str = "import os\n\n\ndef area(width, height):\n    size = width * height\n    return size\n\n\nclass Box:\n    def name(self):\n        return 'box'\n\n    def size(self):\n        return 1\n";
/// A command and its frame.
const MAX_KEY_MS: f32 = 10.0;

/// A key of the notation `dw<Esc><C-v>` as the platform reports it; `layout` types other
/// characters with the letter keys.
fn stroke(name: &str, layout: &dyn Fn(char) -> char) -> Keystroke {
    let key = |key: &str, modifiers, key_char: Option<String>| Keystroke { modifiers, key: key.into(), key_char };
    let none = Modifiers::default();
    if let Some(c) = name.strip_prefix("C-") {
        return key(c, Modifiers { control: true, ..none }, None);
    }
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(' '), None) => key("space", none, Some(" ".into())),
        (Some(c), None) => {
            let typed = Some(layout(c).to_string());
            key(&c.to_lowercase().to_string(), Modifiers { shift: c.is_uppercase(), ..none }, typed)
        }
        _ => key(&match name { "Esc" => "escape".into(), "CR" => "enter".into(), "BS" => "backspace".into(), n => n.to_lowercase() }, none, None),
    }
}

fn split(keys: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = keys;
    while let Some(c) = rest.chars().next() {
        let named = rest.strip_prefix('<').and_then(|r| r.split_once('>')).filter(|(n, _)| n.len() > 1);
        match named {
            Some((n, after)) => {
                out.push(n.to_string());
                rest = after;
            }
            None => {
                out.push(c.to_string());
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    out
}

fn press_with(cx: &mut AsyncWindowContext, keys: &str, layout: &dyn Fn(char) -> char) {
    for k in split(keys) {
        let k = stroke(&k, layout);
        let _ = cx.update(|window, cx| window.dispatch_keystroke(k, cx));
    }
}

fn press(cx: &mut AsyncWindowContext, keys: &str) {
    press_with(cx, keys, &|c| c);
}

/// How long `act` and the frame after it take, in ms. What the window had to draw before is not
/// counted: GPUI would do it as a part of the key press.
async fn timed(cx: &mut AsyncWindowContext, act: impl FnOnce(&mut AsyncWindowContext)) -> (f32, f32) {
    cx.background_executor().timer(Duration::from_millis(16)).await;
    let _ = cx.update(|window, cx| window.draw(cx).clear());
    let t0 = Instant::now();
    act(cx);
    let acted = t0.elapsed().as_secs_f32() * 1000.;
    let _ = cx.update(|window, cx| window.draw(cx).clear());
    (acted, t0.elapsed().as_secs_f32() * 1000.)
}

/// Print the times of [`timed`]; the p95 of the whole.
fn stats(times: Vec<(f32, f32)>, what: &str, who: &str) -> f32 {
    let (mut acted, mut whole): (Vec<f32>, Vec<f32>) = times.into_iter().unzip();
    acted.sort_by(f32::total_cmp);
    whole.sort_by(f32::total_cmp);
    let (mid, p95) = (whole.len() / 2, whole.len() * 95 / 100);
    eprintln!(
        "smoke-vim: {what} in 5,000 lines, {who}: p50 {:.1} ms, p95 {:.1} ms, max {:.1} ms; without the frame p50 {:.1} ms, p95 {:.1} ms",
        whole[mid],
        whole[p95],
        whole[whole.len() - 1],
        acted[mid],
        acted[p95]
    );
    whole[p95]
}

/// What the same key types with the Russian layout.
fn russian(c: char) -> char {
    let (us, ru) = ("qwertyuiopasdfghjklzxcvbnm:", "йцукенгшщзфывапролдячсмитьЖ");
    let lower = c.to_ascii_lowercase();
    let Some(r) = us.chars().position(|x| x == lower).and_then(|i| ru.chars().nth(i)) else { return c };
    if c.is_ascii_uppercase() {
        r.to_uppercase().next().unwrap_or(r)
    } else {
        r
    }
}

type This = WeakEntity<Workspace>;

fn put(this: &This, cx: &mut AsyncWindowContext, text: &str) {
    let _ = this.update(cx, |t, cx| {
        if let Some(ed) = t.active_editor().cloned() {
            ed.update(cx, |e, cx| {
                let len = e.buffer.len_chars();
                e.buffer.replace_ranges(vec![(0..len, text.to_string())]);
                e.buffer.set_caret(0, false);
                cx.notify();
            });
        }
    });
}

fn text(this: &This, cx: &mut AsyncWindowContext) -> String {
    this.update(cx, |t, cx| t.active_editor().map(|e| e.read(cx).buffer.text())).ok().flatten().unwrap_or_default()
}

/// The file, the caret (1-based) and the status bar's mode.
fn place(this: &This, cx: &mut AsyncWindowContext) -> (String, (usize, usize), String) {
    this.update(cx, |t, cx| {
        let e = t.active_editor()?.read(cx);
        let (l, c) = e.caret_line_col();
        Some((e.title(), (l + 1, c + 1), t.vim_status(cx).unwrap_or_default()))
    })
    .ok()
    .flatten()
    .unwrap_or_default()
}

impl Workspace {
    pub(in crate::workspace) fn vim_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (file, other, big) = (self.root.join("vim.py"), self.root.join("other.py"), self.root.join("big.py"));
        let long: String = (0..1000).map(|i| format!("def f{i}(value):\n    total = value + {i}\n    return total\n\n\n")).collect();
        for (f, t) in [(&file, SRC), (&other, "x = 1\n"), (&big, &long)] {
            let _ = std::fs::write(f, t);
        }
        self.open_file(&other, window, cx);
        self.open_file(&file, window, cx);
        let variant = std::env::var("LITEBRISK_IDE_SMOKE_VIM").unwrap_or_default();
        let hold = variant == "hold";
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str, got: &dyn std::fmt::Debug| {
                if ok {
                    eprintln!("smoke-vim: ok {what}");
                } else {
                    eprintln!("smoke-vim: FAIL {what}: {got:?}");
                    failed = true;
                }
            };
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            pause(1500).await;
            if variant == "settings" {
                let _ = this.update_in(cx, |t, window, cx| {
                    t.dispatch(Action::ToggleVimMode, window, cx);
                    t.dispatch(Action::Settings, window, cx);
                });
                // Time to give the window its size for a screenshot.
                pause(3000).await;
                let _ = this.update_in(cx, |_, window, _| {
                    let (size, scale) = (window.viewport_size(), window.scale_factor());
                    for _ in 0..19 {
                        super::win_input::wheel(f32::from(size.width) / 2. * scale, f32::from(size.height) / 2. * scale, -120);
                    }
                });
                eprintln!("smoke-vim: holding");
                return;
            }

            // Off: letters are text, and there is no mode.
            press(cx, "dd");
            let t = text(&this, cx);
            check(t.starts_with("ddimport os\n"), "off: letters are typed", &t);
            check(place(&this, cx).2.is_empty(), "off: no mode in the status bar", &place(&this, cx));
            put(&this, cx, SRC);
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::ToggleVimMode, window, cx));
            pause(200).await;
            check(settings::load().vim_mode, "the action switches it on and saves that", &());
            check(place(&this, cx).2 == "NORMAL", "the status bar has the mode", &place(&this, cx));

            // Commands: text before, keys, text and caret after.
            let cases: &[(&str, &str, &str, (usize, usize))] = &[
                ("one two three\n", "wdw", "one three\n", (1, 5)),
                ("one two\n", "cwbig cat<Esc>", "big cat two\n", (1, 7)),
                ("a\nb\nc\n", "ddp", "b\na\nc\n", (2, 1)),
                ("f(a, b)\n", "faci(x<Esc>", "f(x)\n", (1, 3)),
                ("a b c d\n", "dw.", "c d\n", (1, 1)),
                ("a b c d\n", "dw.uu", "a b c d\n", (1, 1)),
                ("a b\n", "dwu<C-r>", "b\n", (1, 1)),
                ("aa\nbb\ncc\n", "<C-v>jd", "a\nb\ncc\n", (1, 1)),
                ("aa\nbb\n", "Vjd", "", (1, 1)),
                ("aa\nbb\n", "<C-v>jIx<Esc>", "xaa\nxbb\n", (1, 1)),
                ("word\n", "ysiw\"", "\"word\"\n", (1, 1)),
                ("a = 1\nb = 2\n", "gcj", "# a = 1\n# b = 2\n", (1, 1)),
                ("n 7\n", "5<C-a>", "n 12\n", (1, 4)),
                ("ab\nab\nab\n", "qaxjq@a", "b\nb\nab\n", (3, 1)),
                ("cat dog cat\n", ":s/cat/cow/g<CR>", "cow dog cow\n", (1, 1)),
                ("one\ntwo\none\n", "/one<CR>x", "one\ntwo\nne\n", (3, 1)),
                ("abc\n", "Rxy<BS><Esc>", "xbc\n", (1, 1)),
            ];
            for (before, keys, after, caret) in cases {
                put(&this, cx, before);
                press(cx, keys);
                // The first Esc may have closed a completion list only.
                if keys.ends_with("<Esc>") && place(&this, cx).2 != "NORMAL" {
                    press(cx, "<Esc>");
                }
                let (t, p) = (text(&this, cx), place(&this, cx));
                check(t == *after && p.1 == *caret && p.2 == "NORMAL", &format!("{keys} on {before:?}"), &(t, p));
            }

            // The Russian layout: commands go by the keys, inserted text by the letters.
            put(&this, cx, "one two\nend\n");
            press_with(cx, "wdwggiyes <Esc>", &russian);
            let t = text(&this, cx);
            check(t == "нуы one \nend\n", "Cyrillic keys: commands by place, text as typed", &t);
            press_with(cx, ":", &russian);
            press_with(cx, "d<CR>", &russian);
            let t = text(&this, cx);
            check(t == "end\n", "Cyrillic keys: `:в` is `:d`", &t);

            // Pending keys and the visual modes in the status bar.
            put(&this, cx, SRC);
            press(cx, "2d");
            check(place(&this, cx).2 == "NORMAL  2d", "the keys of an unfinished command are shown", &place(&this, cx));
            press(cx, "<Esc>V");
            check(place(&this, cx).2 == "V-LINE", "visual line mode is shown", &place(&this, cx));
            press(cx, "<Esc>");

            // Folds, a jump and the way back.
            press(cx, "4Gza");
            pause(100).await;
            press(cx, "j");
            check(place(&this, cx).1 .0 == 7, "za folds, j steps over the fold", &place(&this, cx));
            press(cx, "kzaj");
            check(place(&this, cx).1 .0 == 5, "za unfolds", &place(&this, cx));
            press(cx, "G");
            pause(100).await;
            press(cx, "<C-o>");
            check(place(&this, cx).1 .0 == 5, "Ctrl+O goes back", &place(&this, cx));
            press(cx, "gt");
            pause(200).await;
            check(place(&this, cx).0 == "other.py", "gt goes to the next tab", &place(&this, cx));
            press(cx, "gT");
            pause(200).await;
            press(cx, ":e big.py<CR>");
            pause(1000).await;
            check(place(&this, cx).0 == "big.py", ":e opens a file", &place(&this, cx));

            // How long a key takes in 5,000 lines, with its frame: next to it the same done by
            // the IDE's own actions.
            press(cx, "2500G");
            let mut p95 = Vec::new();
            let (moves, edits): (&[&str], &[&str]) = (&["j", "w", "V", "j", "<Esc>", "<C-d>", "n", "*", "N", "}", "%"], &["d", "d", "u"]);
            for (what, keys, actions) in [
                ("moves", moves, &[Action::MoveDown, Action::MoveUp]),
                ("edits", edits, &[Action::DeleteLine, Action::Undo]),
            ] {
                let (mut vim, mut ide) = (Vec::new(), Vec::new());
                for i in 0..88 {
                    vim.push(timed(cx, |cx| press(cx, keys[i % keys.len()])).await);
                }
                press(cx, "<Esc>");
                for i in 0..88 {
                    let action = actions[i % 2];
                    ide.push(
                        timed(cx, |cx| {
                            let _ = this.update_in(cx, |t, window, cx| t.dispatch(action, window, cx));
                        })
                        .await,
                    );
                }
                p95.push((stats(vim, what, "Vim mode"), stats(ide, what, "the IDE's actions")));
            }
            check(p95[0].0 < MAX_KEY_MS, "moving is fast", &p95);
            check(p95[1].0 < MAX_KEY_MS, "editing is fast", &p95);
            press(cx, "<Esc>:q!<CR>");
            pause(300).await;
            let open = this.update(cx, |t, cx| t.editors().any(|e| e.read(cx).title() == "big.py")).unwrap_or(true);
            check(!open, ":q! closes the tab", &open);
            let _ = this.update_in(cx, |t, window, cx| t.open_file(&file, window, cx));
            pause(200).await;

            // With the IDE: saving, a live template, popups, a shortcut that stays the IDE's.
            put(&this, cx, "a = 1\n");
            press(cx, "x:w<CR>");
            pause(300).await;
            let disk = std::fs::read_to_string(&file).unwrap_or_default();
            check(disk.replace('\r', "") == " = 1\n", ":w saves", &disk);
            put(&this, cx, "value_long = 1\n\n");
            press(cx, "jival");
            pause(1500).await;
            let list = |t: &Workspace, cx: &gpui::App| t.active_editor().is_some_and(|e| e.read(cx).completion_open());
            let open = this.update(cx, |t, cx| list(t, cx)).unwrap_or(false);
            check(open, "completion opens in insert mode", &open);
            press(cx, "<Esc>");
            let open = this.update(cx, |t, cx| list(t, cx)).unwrap_or(true);
            check(!open && place(&this, cx).2 == "INSERT", "Esc closes the list and stays in insert mode", &place(&this, cx));
            press(cx, "<Esc>");
            check(place(&this, cx).2 == "NORMAL", "Esc again leaves it", &place(&this, cx));
            press(cx, "u");
            let t = text(&this, cx);
            check(t == "value_long = 1\n\n", "one undo takes the insertion back", &t);
            put(&this, cx, "a b c\n");
            press(cx, "x<C-z>");
            let t = text(&this, cx);
            check(t == "a b c\n", "Ctrl+Z is still Undo", &t);
            press(cx, ":nosuch<CR>");
            let status = this.update(cx, |t, _| t.status.clone()).unwrap_or_default();
            check(status.contains("nosuch"), "an unknown command is named", &status);
            // Another field is not in Vim mode.
            press(cx, "<C-n>");
            pause(200).await;
            press(cx, "dd");
            let query = this.update(cx, |t, _| t.popup.as_ref().map(|p| p.query.clone())).ok().flatten();
            check(query.as_deref() == Some("dd"), "a popup's field takes letters", &query);
            press(cx, "<Esc>");

            put(&this, cx, SRC);
            let _ = this.update_in(cx, |t, window, _| {
                let mut s = settings::current();
                s.vim_relative_numbers = true;
                settings::apply(&s);
                window.refresh();
                t.status.clear();
            });
            press(cx, "/size<CR>5Gv3e");
            pause(300).await;
            if hold {
                eprintln!("smoke-vim: holding");
                return;
            }
            press(cx, "<Esc>");
            let _ = this.update_in(cx, |t, window, cx| t.dispatch(Action::ToggleVimMode, window, cx));
            pause(200).await;
            put(&this, cx, "");
            press(cx, "dd");
            let t = text(&this, cx);
            check(t == "dd" && place(&this, cx).2.is_empty(), "off again: letters are typed", &t);
            eprintln!("smoke-vim: {}", if failed { "FAIL" } else { "OK" });
            std::process::exit(i32::from(failed));
        })
        .detach();
    }
}
