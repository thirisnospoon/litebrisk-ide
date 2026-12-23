//! `LITEBRISK_IDE_SMOKE_BIGFILE=1`: large files, the Log view and the hex view, on files it
//! makes itself. `LITEBRISK_IDE_SMOKE_BIGFILE=<file>` measures one file instead (a copy: it is
//! edited and saved) in the view it opens in, the editor too.

use crate::big_view::{BigView, Mode};
use crate::stall;
use crate::workspace::{Tab, Workspace};
use bigfile::log::Level;
use gpui::{AsyncWindowContext, Context, Entity, WeakEntity, Window};
use keymap::Action;
use std::cell::Cell;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use text::lines::LineOp;

type This = WeakEntity<Workspace>;

fn line(what: &str, v: String) {
    let (ws, private) = platform::process::memory().unwrap_or_default();
    eprintln!("bench: {what}: {v} | mem ws {} private {} MB", ws >> 20, private >> 20);
}

fn spread(mut f: Vec<f32>) -> String {
    f.sort_by(|a, b| a.total_cmp(b));
    let at = |q: f32| f.get(((f.len() as f32 * q) as usize).min(f.len().saturating_sub(1))).copied().unwrap_or(0.0);
    format!("{} p50 {:.1} p95 {:.1} max {:.1} ms", f.len(), at(0.5), at(0.95), at(1.0))
}

async fn pause(cx: &AsyncWindowContext, ms: u64) {
    cx.background_executor().timer(Duration::from_millis(ms)).await;
}

/// Runs `f` with the active large file.
fn big<R>(this: &This, cx: &mut AsyncWindowContext, f: impl FnOnce(&mut BigView, &mut Window, &mut Context<BigView>) -> R) -> Option<R> {
    this.update_in(cx, |this, window, cx| this.active_big().map(|v| v.update(cx, |v, cx| f(v, window, cx)))).ok().flatten()
}

fn act(this: &This, cx: &mut AsyncWindowContext, a: Action) {
    let _ = this.update_in(cx, |this, window, cx| {
        this.focus_editor(window, cx);
        this.dispatch(a, window, cx);
    });
}

/// Waits up to a minute; whether it came true.
async fn until(this: &This, cx: &mut AsyncWindowContext, f: impl Fn(&BigView) -> bool) -> bool {
    for _ in 0..6000 {
        if big(this, cx, |v, _, _| f(v)).unwrap_or(false) {
            return true;
        }
        pause(cx, 10).await;
    }
    false
}

fn content(this: &This, cx: &mut AsyncWindowContext) -> String {
    let s = big(this, cx, |v, _, _| v.smoke_source()).flatten();
    s.map(|s| s.text(s.start()..s.len())).unwrap_or_default()
}

impl Workspace {
    pub(in crate::workspace) fn bigfile_smoke(&mut self, file: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            pause(cx, 2000).await;
            if file != Path::new("1") {
                measure(&this, cx, file).await;
                std::process::exit(0);
            }
            let failed = check(&this, cx).await;
            if failed.is_empty() {
                eprintln!("smoke-bigfile: ok");
            }
            for f in &failed {
                eprintln!("smoke-bigfile: FAIL {f}");
            }
            std::process::exit(!failed.is_empty() as i32);
        })
        .detach();
    }
}

async fn measure(this: &This, cx: &mut AsyncWindowContext, file: PathBuf) {
    // How long the UI thread leaves a timer waiting is how long it was busy.
    let worst = Rc::new(Cell::new(0f32));
    let w = worst.clone();
    cx.spawn(async move |cx| loop {
        let t = Instant::now();
        cx.background_executor().timer(Duration::from_millis(5)).await;
        w.set(w.get().max(t.elapsed().as_secs_f32() * 1000.0));
    })
    .detach();
    let blocked = || format!("worst UI block {:.0} ms", worst.replace(0.0));
    pause(cx, 500).await;
    line("idle", String::new());
    worst.set(0.0);
    let t = Instant::now();
    let _ = this.update_in(cx, |this, window, cx| this.open_file(&file, window, cx));
    let call = t.elapsed();
    let mut shown = None;
    for _ in 0..12000 {
        let (text, all) = this
            .update(cx, |this, cx| match (this.active_big(), this.active_editor()) {
                (Some(v), _) => (v.read(cx).smoke_rows() > 0, v.read(cx).smoke_idle()),
                (_, Some(e)) => (stall::take_slow().is_empty() && e.read(cx).buffer.len_chars() > 0, true),
                _ => (this.active.is_some(), true),
            })
            .unwrap_or((true, true));
        if text && shown.is_none() {
            shown = Some(t.elapsed());
        }
        if all && shown.is_some() {
            break;
        }
        pause(cx, 5).await;
    }
    let ready = t.elapsed();
    pause(cx, 2000).await;
    line("open", format!("call {call:.0?}, first text {:.0?}, all of it {ready:.0?}, {}", shown.unwrap_or_default(), blocked()));

    let point = this.update_in(cx, |_, window, _| {
        let (v, s) = (window.viewport_size(), window.scale_factor());
        (f32::from(v.width) * 0.6 * s, f32::from(v.height) / 2. * s)
    });
    let Ok((x, y)) = point else { return };
    super::win_input::post(super::win_input::Mouse::Move, x, y, false);
    pause(cx, 100).await;
    stall::take_frames();
    for i in 0..120 {
        super::win_input::wheel(x, y, if i < 80 { -120 } else { 120 });
        pause(cx, 16).await;
    }
    pause(cx, 300).await;
    line("scroll", format!("frames {}, {}", spread(stall::take_frames()), blocked()));

    let is_big = big(this, cx, |_, _, _| ()).is_some();
    let _ = this.update(cx, |this, cx| {
        if let Some(v) = this.active_big() {
            let middle = v.read(cx).smoke_source().map_or(0, |s| s.lines().0 / 2);
            v.update(cx, |v, cx| v.go_to_line(Some(middle), 0, cx));
        } else if let Some(e) = this.active_editor().cloned() {
            e.update(cx, |e, cx| e.go_to_line(e.buffer.len_lines() / 2, cx));
        }
    });
    pause(cx, 1500).await;
    line("go to the middle", format!("frames {}, {}", spread(stall::take_frames()), blocked()));

    let mut handled = Vec::new();
    stall::take_keys();
    for ch in "abc def 12345 xyz.".chars() {
        let t = Instant::now();
        let _ = this.update_in(cx, |this, window, cx| {
            if let Some(v) = this.active_big() {
                v.update(cx, |v, cx| {
                    stall::key_sent(t, v.smoke_version());
                    v.smoke_type(&ch.to_string(), window, cx);
                });
            } else if let Some(ed) = this.active_editor().cloned() {
                stall::key_sent(t, ed.read(cx).buffer.version());
                ed.update(cx, |e, cx| e.type_for_smoke(&ch.to_string(), cx));
            }
            window.refresh();
        });
        handled.push(t.elapsed().as_secs_f32() * 1000.0);
        pause(cx, 80).await;
    }
    pause(cx, 1000).await;
    line("type", format!("handled {}; key to frame {}; {}", spread(handled), spread(stall::take_keys()), blocked()));

    let t = Instant::now();
    let _ = this.update_in(cx, |this, window, cx| {
        if let Some(v) = this.active_big() {
            v.update(cx, |v, cx| v.smoke_find("zz-not-there", None, window, cx));
        } else if let Some(e) = this.active_editor().cloned() {
            e.update(cx, |e, cx| e.smoke_set_find("zz-not-there", None, false, false, window, cx));
        }
    });
    if is_big {
        until(this, cx, BigView::smoke_idle).await;
    }
    let took = t.elapsed();
    pause(cx, 300).await;
    line("search all of it", format!("{took:.0?}, {}", blocked()));

    let t = Instant::now();
    if is_big {
        big(this, cx, |v, _, cx| v.save(cx));
        until(this, cx, |v| !v.saving()).await;
    } else {
        let _ = this.update(cx, |this, cx| this.save_all(cx));
    }
    let took = t.elapsed();
    pause(cx, 1000).await;
    line("save", format!("{took:.0?}, {}", blocked()));

    // Typed in the middle, the file may not parse anymore: take the text back first.
    for _ in 0..30 {
        act(this, cx, Action::Undo);
    }
    if is_big {
        for a in [Action::SortLinesAscending, Action::SortLinesIgnoreCase, Action::RemoveDuplicateLines] {
            pause(cx, 1500).await;
            worst.set(0.0);
            let t = Instant::now();
            act(this, cx, a);
            let mut peak = 0;
            while !big(this, cx, |v, _, _| v.smoke_idle()).unwrap_or(true) {
                peak = peak.max(platform::process::memory().unwrap_or_default().1);
                pause(cx, 10).await;
            }
            let took = t.elapsed();
            let status = this.update(cx, |this, _| this.status.clone()).unwrap_or_default();
            line(a.info().title, format!("{took:.0?}, peak private {} MB, {}, {status:?}", peak >> 20, blocked()));
            act(this, cx, Action::Undo);
        }
    }
    let version = |this: &mut Workspace, cx: &mut Context<Workspace>| match (this.active_big(), this.active_editor()) {
        (Some(v), _) => v.read(cx).smoke_version(),
        (_, Some(e)) => e.read(cx).buffer.version(),
        _ => 0,
    };
    pause(cx, 500).await;
    worst.set(0.0);
    let before = this.update(cx, |this, cx| {
        this.status.clear();
        version(this, cx)
    });
    let t = Instant::now();
    act(this, cx, Action::ReformatCode);
    for _ in 0..6000 {
        pause(cx, 10).await;
        let said = this.update(cx, |this, _| !this.status.is_empty() && !this.status.ends_with('…')).unwrap_or(true);
        if said || this.update(cx, version).ok() != before.as_ref().ok().copied() {
            break;
        }
    }
    let took = t.elapsed();
    pause(cx, 1000).await;
    let status = this.update(cx, |this, _| this.status.clone()).unwrap_or_default();
    line("reformat", format!("{took:.0?}, {status:?}, {}", blocked()));
}

async fn check(this: &This, cx: &mut AsyncWindowContext) -> Vec<String> {
    let mut failed = Vec::new();
    let mut test = |name: &str, ok: bool, more: String| {
        eprintln!("smoke-bigfile: {name}: {} {more}", if ok { "ok" } else { "FAIL" });
        if !ok {
            failed.push(name.to_string());
        }
    };
    let root = this.update(cx, |this, _| this.root.join("дані 1")).unwrap_or_default();
    let _ = std::fs::create_dir_all(&root);
    let write = |name: &str, b: &[u8]| {
        let p = root.join(name);
        let _ = std::fs::write(&p, b);
        p
    };
    let open = |this: &This, cx: &mut AsyncWindowContext, p: &Path| {
        let _ = this.update_in(cx, |this, window, cx| this.open_file(p, window, cx));
    };

    // --- One enormous line of JSON: offered, formatted, one undo step, minified, broken. ---
    let item = r#"{"id":1,"n":1.0e+10,"name":"ї \u00e9","tags":[],"id":2},"#;
    let mut json = format!("[{}", item.repeat(200_000));
    json.pop();
    json.push(']');
    let p = write("one line.json", json.as_bytes());
    open(this, cx, &p);
    test("json loads", until(this, cx, BigView::smoke_idle).await && content(this, cx) == json, String::new());
    let notice = big(this, cx, |v, _, _| v.smoke_notice()).unwrap_or_default();
    test("one-line json is offered", notice.contains("OneLineJson"), notice);
    big(this, cx, |v, _, cx| v.go_to_line(Some(0), 5_000_003, cx));
    let at = big(this, cx, |v, _, _| v.smoke_selection().start).unwrap_or(0);
    let near = json.get(at..at + 5).unwrap_or_default().to_string();
    act(this, cx, Action::ReformatCode);
    until(this, cx, BigView::smoke_idle).await;
    let pretty = content(this, cx);
    let at = big(this, cx, |v, _, _| v.smoke_selection().start).unwrap_or(0);
    test("reformat", pretty.lines().count() > 1_000_000 && pretty.contains("\"n\": 1.0e+10,") && pretty.contains("\\u00e9"), format!("{} lines", pretty.lines().count()));
    let after = pretty.get(at..).unwrap_or_default().chars().take(2).collect::<String>();
    test("the caret stays on its token", near.starts_with(after.trim_end()) && !after.trim().is_empty(), format!("{near:?} {after:?}"));
    act(this, cx, Action::Undo);
    test("one undo step", content(this, cx) == json, String::new());
    act(this, cx, Action::Redo);
    act(this, cx, Action::MinifyJson);
    until(this, cx, BigView::smoke_idle).await;
    test("minify", content(this, cx).trim_end() == json, String::new());
    act(this, cx, Action::MoveDocEnd);
    big(this, cx, |v, window, cx| v.smoke_type("}", window, cx));
    let broken = content(this, cx);
    act(this, cx, Action::ReformatCode);
    until(this, cx, BigView::smoke_idle).await;
    let status = this.update(cx, |this, _| this.status.clone()).unwrap_or_default();
    test("broken json is kept", content(this, cx) == broken && status.contains("column"), status);

    // --- Saving, a change on disk, closing with unsaved text. ---
    act(this, cx, Action::SaveAll);
    until(this, cx, |v| !v.dirty() && !v.saving()).await;
    test("save", std::fs::read_to_string(&p).is_ok_and(|t| t == broken), String::new());
    big(this, cx, |v, window, cx| v.smoke_type("x", window, cx));
    let _ = std::fs::write(&p, "[1]");
    act(this, cx, Action::SaveAll);
    until(this, cx, |v| !v.saving()).await;
    let notice = big(this, cx, |v, _, _| v.smoke_notice()).unwrap_or_default();
    test("a conflict is asked about", notice.contains("Changed") && std::fs::read_to_string(&p).is_ok_and(|t| t == "[1]"), notice);
    big(this, cx, |v, _, cx| v.smoke_start(cx));
    until(this, cx, BigView::smoke_idle).await;
    test("reload", content(this, cx) == "[1]", String::new());
    big(this, cx, |v, window, cx| v.smoke_type("7", window, cx));
    act(this, cx, Action::CloseTab);
    let mut closed = false;
    for _ in 0..500 {
        closed = this.update(cx, |this, _| this.active_big().is_none()).unwrap_or(true);
        if closed {
            break;
        }
        pause(cx, 10).await;
    }
    test("closing saves first", closed && std::fs::read_to_string(&p).is_ok_and(|t| t.contains('7')), String::new());

    // --- CRLF in a legacy encoding: search, replace, bytes kept. ---
    let row = "рядок № 12\tпошук\r\n";
    let (bytes, ..) = text::encoding::encoding_rs::WINDOWS_1251.encode(row);
    let p = write("cp1251.txt", &bytes.repeat(600_000));
    open(this, cx, &p);
    let loaded = until(this, cx, BigView::smoke_idle).await;
    let label = big(this, cx, |v, _, _| (v.encoding_label(), v.line_break_label())).unwrap_or_default();
    // The guess is by this machine's own legacy code page, so elsewhere the letters differ.
    let same = content(this, cx).starts_with(row);
    test("legacy encoding", loaded && label.1 == Some("CRLF"), format!("{label:?} {same}"));
    big(this, cx, |v, window, cx| v.smoke_find("12\t", Some("345\t"), window, cx));
    until(this, cx, BigView::smoke_idle).await;
    let found = big(this, cx, |v, _, _| v.smoke_found()).unwrap_or_default();
    test("find", found == (600_000, true), format!("{found:?}"));
    big(this, cx, |v, _, cx| v.replace_all(cx));
    until(this, cx, BigView::smoke_idle).await;
    act(this, cx, Action::SaveAll);
    until(this, cx, |v| !v.dirty() && !v.saving()).await;
    let (want, ..) = text::encoding::encoding_rs::WINDOWS_1251.encode("рядок № 345\tпошук\r\n");
    test("replace all and save", std::fs::read(&p).is_ok_and(|b| b == want.repeat(600_000)), String::new());

    // --- Edit › Lines: as the pure functions do it, one undo step, a part, Cancel, the limit. ---
    let mut rows = String::new();
    for i in 0..500_000u32 {
        let n = i.wrapping_mul(2_654_435_761) >> 12;
        rows.push_str(&if i % 40 == 0 { "\r\n".into() } else { format!("{} Рядок {}{}\r\n", n % 5000, n % 700, if i % 3 == 0 { "  " } else { "" }) });
    }
    let p = write("list.txt", rows.as_bytes());
    open(this, cx, &p);
    until(this, cx, BigView::smoke_idle).await;
    big(this, cx, |v, window, cx| v.smoke_find("Рядок 69", None, window, cx));
    until(this, cx, BigView::smoke_idle).await;
    let wanted = |l: &str| l.contains("Рядок 69");
    for (a, op) in [
        (Action::SortLinesAscending, LineOp::SortAscending),
        (Action::SortLinesDescending, LineOp::SortDescending),
        (Action::SortLinesIgnoreCase, LineOp::SortCaseInsensitive),
        (Action::SortLinesNumeric, LineOp::SortNumeric),
        (Action::SortLinesByLength, LineOp::SortByLength),
        (Action::RemoveDuplicateLines, LineOp::RemoveDuplicates),
        (Action::RemoveDuplicateLinesSorted, LineOp::RemoveDuplicatesSorted),
        (Action::RemoveEmptyLines, LineOp::RemoveEmpty),
        (Action::TrimTrailingWhitespace, LineOp::TrimTrailing),
        (Action::ReverseLines, LineOp::Reverse),
        (Action::KeepMatchingLines, LineOp::KeepMatching),
        (Action::DeleteMatchingLines, LineOp::DeleteMatching),
    ] {
        // Without giving the text the keyboard first: the search field has it.
        let _ = this.update_in(cx, |this, window, cx| this.dispatch(a, window, cx));
        until(this, cx, BigView::smoke_idle).await;
        let done = content(this, cx) == text::lines::apply(&rows, op, Some(&wanted));
        act(this, cx, Action::Undo);
        let back = content(this, cx) == rows && big(this, cx, |v, _, _| v.dirty()) == Some(false);
        let status = this.update(cx, |this, _| this.status.clone()).unwrap_or_default();
        test(a.info().title, done && back, format!("{status:?}"));
    }
    act(this, cx, Action::ShuffleLines);
    until(this, cx, BigView::smoke_idle).await;
    let shuffled = content(this, cx);
    let sorted = |t: &str| text::lines::apply(t, LineOp::SortAscending, None);
    test("shuffle", shuffled != rows && sorted(&shuffled) == sorted(&rows), String::new());
    act(this, cx, Action::Undo);
    let starts: Vec<usize> = std::iter::once(0).chain(rows.match_indices('\n').map(|m| m.0 + 1)).take(6).collect();
    big(this, cx, |v, _, cx| v.smoke_select(starts[1] + 2, starts[4], cx));
    act(this, cx, Action::SortLinesNumeric);
    until(this, cx, BigView::smoke_idle).await;
    let part = text::lines::apply(&rows[starts[1]..starts[4]], LineOp::SortNumeric, None);
    let want = format!("{}{part}{}", &rows[..starts[1]], &rows[starts[4]..]);
    let at = big(this, cx, |v, _, _| v.smoke_selection()).unwrap_or_default();
    test("only the selected lines", content(this, cx) == want && at == (starts[1]..starts[4]), format!("{at:?}"));
    act(this, cx, Action::Undo);
    big(this, cx, |v, _, cx| v.smoke_select(0, 0, cx));
    act(this, cx, Action::SortLinesAscending);
    big(this, cx, |v, _, _| v.smoke_cancel());
    until(this, cx, BigView::smoke_idle).await;
    let status = this.update(cx, |this, _| this.status.clone()).unwrap_or_default();
    test("cancelled", content(this, cx) == rows && status.contains("cancelled"), status);
    let p = write("empty lines.txt", &b"\n".repeat(26 << 20));
    open(this, cx, &p);
    until(this, cx, BigView::smoke_idle).await;
    act(this, cx, Action::SortLinesIgnoreCase);
    until(this, cx, BigView::smoke_idle).await;
    let status = this.update(cx, |this, _| this.status.clone()).unwrap_or_default();
    test("too many lines are refused", status.contains("over the limit"), status);
    act(this, cx, Action::RemoveEmptyLines);
    until(this, cx, BigView::smoke_idle).await;
    test("but may be removed", content(this, cx).is_empty(), String::new());
    act(this, cx, Action::Undo);

    // --- A log: levels, text, following, rotation, the switch. ---
    let record = "2026-12-23 10:00:00 INFO start\n2026-12-23 10:00:01 ERROR failed\nTraceback (most recent call last):\n  File \"a.py\", line 1\n2026-12-23 10:00:02 DEBUG x\n";
    let p = write("app.log", record.repeat(80_000).as_bytes());
    open(this, cx, &p);
    until(this, cx, BigView::smoke_idle).await;
    let mode = big(this, cx, |v, _, _| v.mode());
    test("a large log opens in the Log view", mode == Some(Mode::Log), format!("{mode:?}"));
    big(this, cx, |v, _, cx| v.smoke_filter(&[Level::Error], "", cx));
    until(this, cx, |v| v.smoke_shown().is_some()).await;
    let n = big(this, cx, |v, _, _| v.smoke_shown()).flatten();
    test("errors with their traces", n == Some(240_000), format!("{n:?}"));
    big(this, cx, |v, _, cx| {
        v.toggle_follow(cx);
        v.smoke_filter(&[], "follow me", cx);
    });
    until(this, cx, |v| v.smoke_shown() == Some(0)).await;
    if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(&p) {
        let _ = f.write_all("2026-12-23 11:00:00 WARN follow me\n2026-12-23 11:00:00 INFO other\n".repeat(3).as_bytes());
    }
    let followed = until(this, cx, |v| v.smoke_shown() == Some(3)).await;
    test("follows new lines", followed, String::new());
    let _ = std::fs::rename(&p, root.join("app.log.1"));
    let _ = std::fs::write(&p, "2026-12-23 12:00:00 INFO follow me again\n");
    let rotated = until(this, cx, |v| v.smoke_shown() == Some(1)).await;
    test("rotation", rotated, String::new());
    act(this, cx, Action::ToggleLogView);
    let editor = this.update(cx, |this, cx| this.active_editor().is_some_and(|e| e.read(cx).text_string().contains("again"))).unwrap_or(false);
    test("a small log goes to the editor", editor, String::new());
    act(this, cx, Action::ToggleLogView);
    test("and back", until(this, cx, BigView::smoke_idle).await, String::new());

    // --- A binary file. ---
    let mut b = vec![0u8; 3 << 20];
    b[2_000_000..2_000_004].copy_from_slice(&[0xde, 0xad, 0xbe, 0xef]);
    let p = write("data.bin", &b);
    open(this, cx, &p);
    let hex = this.update(cx, |this, _| match this.active.and_then(|i| this.tabs.get(i)) {
        Some(Tab::Hex(v)) => Some(v.clone()),
        _ => None,
    });
    let hex: Option<Entity<crate::hex_view::HexView>> = hex.ok().flatten();
    test("binary files open as hex", hex.is_some(), String::new());
    if let Some(v) = hex {
        let _ = v.update(cx, |v, cx| v.smoke_find("dead beef", cx));
        pause(cx, 500).await;
        let at = v.read_with(cx, |v, _| v.selection()).unwrap_or(0..0);
        test("hex search", at == (2_000_000..2_000_004), format!("{at:?}"));
        let _ = v.update(cx, |v, cx| v.smoke_find("@0x10", cx));
        let at = v.read_with(cx, |v, _| v.selection()).unwrap_or(0..0);
        test("hex address", at.start == 16, format!("{at:?}"));
    }
    failed
}
