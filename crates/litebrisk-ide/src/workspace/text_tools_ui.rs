//! Text tools: Edit › Insert Sequence… (numbers at every caret, previewed live as one undo
//! step), Edit › Convert Selection… (also in Alt+Enter on a selection) and Edit › Convert Data
//! Format…, JSON, YAML, TOML and XML into each other.

use super::problems_ui::Intent;
use super::{PopupItem, PopupKind, Target, Workspace};
use crate::editor::convert::{self, Conversion, Radix};
use crate::tree_view::loss_label;
use datatree::Format;
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use gpui::prelude::*;
use gpui::{div, px, AnyElement, ClipboardItem, Context, Entity, Focusable, KeyDownEvent, Subscription, Window};
use i18n::{tr, trf};

/// The Insert Sequence popup.
pub(super) struct SeqDialog {
    target: Entity<Editor>,
    /// Start, step, width.
    fields: [Entity<Editor>; 3],
    radix: Radix,
    /// Whether the target holds the preview now (one undo step to take back).
    applied: bool,
    error: Option<String>,
    _subs: Vec<Subscription>,
}

impl SeqDialog {
    pub(super) fn fields(&self) -> [Entity<Editor>; 3] {
        self.fields.clone()
    }
}

/// Longer selections are converted without a preview.
const PREVIEWED: usize = 64 << 10;

const LABELS: [&str; 3] = [i18n::mark("Start"), i18n::mark("Step"), i18n::mark("Width")];

fn field(text: &str, cx: &mut Context<Workspace>) -> Entity<Editor> {
    cx.new(|cx| {
        let mut e = Editor::scratch(text, cx);
        e.buffer.auto_pairs = false;
        e.is_field = true;
        e.buffer.select_all();
        e
    })
}

impl Workspace {
    fn text_tool_target(&self, window: &Window, cx: &gpui::App) -> Option<Entity<Editor>> {
        self.focused_editor(window, cx).or_else(|| self.active_editor().cloned()).filter(|e| !e.read(cx).is_field)
    }

    /// Edit › Insert Sequence…: numbers at the carets (a column selection or Alt+click).
    pub(super) fn open_sequence(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.text_tool_target(window, cx) else {
            self.status = tr("Insert Sequence works in an editor").into();
            return;
        };
        if target.read(cx).buffer.read_only {
            self.show_toast(tr("The file is read-only").into(), true, cx);
            return;
        }
        let fields = [field("1", cx), field("1", cx), field("0", cx)];
        let subs = fields.iter().map(|f| cx.observe(f, |this: &mut Workspace, _, cx| this.sequence_changed(cx))).collect();
        window.focus(&fields[0].read(cx).focus_handle(cx));
        self.seq = Some(SeqDialog { target, fields, radix: Radix::Decimal, applied: false, error: None, _subs: subs });
        self.sequence_changed(cx);
    }

    fn sequence_values(&self, cx: &gpui::App) -> Result<(i64, i64, usize), String> {
        let Some(d) = self.seq.as_ref() else { return Err(String::new()) };
        let text = |i: usize| d.fields[i].read(cx).text_string().trim().to_string();
        let num = |i: usize| {
            let t = text(i);
            convert::parse_number(&t, d.radix)
                .ok_or_else(|| format!("{}: {}", tr(LABELS[i]), if d.radix == Radix::Hex { tr("not a hex number") } else { tr("not a whole number") }))
        };
        let width = match text(2) {
            t if t.is_empty() => 0,
            t => t.parse::<usize>().ok().filter(|w| *w <= 64).ok_or_else(|| format!("{}: {}", tr("Width"), tr("0 to 64")))?,
        };
        Ok((num(0)?, num(1)?, width))
    }

    /// A field changed (or the radix): put the new numbers at the carets.
    fn sequence_changed(&mut self, cx: &mut Context<Self>) {
        let values = self.sequence_values(cx);
        let Some(d) = self.seq.as_mut() else { return };
        let count = d.target.read(cx).buffer.selections.len();
        let numbers = match values.as_ref() {
            Ok(&(start, step, width)) => Some(convert::sequence(start, step, width, d.radix, count)),
            Err(_) => None,
        };
        d.error = values.err();
        let mut applied = d.applied;
        d.target.update(cx, |e, cx| e.preview_sequence(numbers.as_deref(), &mut applied, cx));
        d.applied = applied;
        cx.notify();
    }

    fn set_sequence_radix(&mut self, radix: Radix, cx: &mut Context<Self>) {
        if let Some(d) = self.seq.as_mut() {
            d.radix = radix;
        }
        self.sequence_changed(cx);
    }

    /// Enter keeps the numbers (one undo step); Esc takes them back.
    fn close_sequence(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        if keep {
            // The last keystroke's preview may not have run yet.
            self.sequence_changed(cx);
        }
        let Some(mut d) = self.seq.take() else { return };
        if !keep && d.applied {
            d.target.update(cx, |e, cx| e.preview_sequence(None, &mut d.applied, cx));
        }
        if keep && d.error.is_some() {
            self.status = tr("Insert Sequence: nothing inserted").into();
        }
        window.focus(&d.target.read(cx).focus_handle(cx));
        cx.notify();
    }

    /// Keys while the Insert Sequence popup is open; the rest go to its focused field.
    pub(super) fn sequence_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.seq.as_ref() else { return false };
        let k = &e.keystroke;
        let focused = d.fields.iter().position(|f| f.read(cx).focus_handle(cx).is_focused(window));
        let m = k.modifiers;
        match k.key.as_str() {
            "enter" if !m.modified() => self.close_sequence(true, window, cx),
            "escape" => self.close_sequence(false, window, cx),
            "tab" if !m.control && !m.alt => {
                let i = focused.unwrap_or(0);
                let next = if m.shift { (i + 2) % 3 } else { (i + 1) % 3 };
                let f = d.fields[next].clone();
                f.update(cx, |e, _| e.buffer.select_all());
                window.focus(&f.read(cx).focus_handle(cx));
                cx.notify();
            }
            "h" if m.alt && !m.control => self.set_sequence_radix(if d.radix == Radix::Hex { Radix::Decimal } else { Radix::Hex }, cx),
            "up" | "down" if focused.is_some() && !m.modified() => {
                // Up/Down step the number in the field, as in a spinner.
                let i = focused.unwrap_or(0);
                let f = d.fields[i].clone();
                let radix = if i == 2 { Radix::Decimal } else { d.radix };
                let t = f.read(cx).text_string();
                let n = convert::parse_number(&t, radix).unwrap_or(0) + if k.key == "up" { 1 } else { -1 };
                let n = if i == 2 { n.clamp(0, 64) } else { n };
                let s = match radix {
                    Radix::Hex if n < 0 => format!("-{:X}", n.unsigned_abs()),
                    Radix::Hex => format!("{n:X}"),
                    Radix::Decimal => n.to_string(),
                };
                f.update(cx, |e, cx| {
                    e.replace_all_text(&s, cx);
                    e.buffer.select_all();
                });
            }
            _ => return focused.is_none(),
        }
        true
    }

    pub(super) fn render_sequence(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.seq.as_ref()?;
        let carets = d.target.read(cx).buffer.selections.len();
        let h = ui_kit::COMPACT_H;
        let row = |i: usize, cx: &mut Context<Self>| {
            let f = &d.fields[i];
            let focused = f.read(cx).focus_handle(cx).is_focused(window);
            let bad = d.error.as_deref().is_some_and(|e| e.starts_with(tr(LABELS[i])));
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().w(px(44.)).text_color(Theme::text_muted()).child(tr(LABELS[i])))
                .child(ui_kit::editor_field(f, "", focused, bad, h, cx).w(px(110.)))
        };
        let rows: Vec<_> = (0..3).map(|i| row(i, cx)).collect();
        let pill = |id: &'static str, label: &'static str, r: Radix| {
            let on = d.radix == r;
            div()
                .id(id)
                .px(px(8.))
                .h(ui_px(22.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .cursor_pointer()
                .when(on, |d| d.bg(Theme::selection_row()).text_color(Theme::text()))
                .when(!on, |d| d.text_color(Theme::text_muted()).hover(|s| s.bg(Theme::hover_row())))
                .on_click(cx.listener(move |this, _, _, cx| this.set_sequence_radix(r, cx)))
                .child(label)
        };
        let note = match (&d.error, carets) {
            (Some(e), _) => (e.clone(), Theme::error()),
            (None, 1) => (tr("One caret: add more with Alt+Shift+drag or Alt+click").to_string(), Theme::text_dim()),
            (None, n) => (trf("{n} carets · Enter inserts, Esc takes back", &[("n", &n.to_string())]), Theme::text_dim()),
        };
        Some(
            div()
                .absolute()
                .top(px(48.))
                .right(px(24.))
                .occlude()
                .child(
                    div()
                        .id("seq-dialog")
                        .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_sequence(false, window, cx)))
                        .w(px(260.))
                        .p(px(10.))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .bg(Theme::panel())
                        .border_1()
                        .border_color(Theme::divider())
                        .rounded(px(10.))
                        .map(ui_kit::floating)
                        .text_size(ui_px(12.5))
                        .text_color(Theme::text())
                        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Insert Sequence")))
                        .children(rows)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(div().w(px(48.)).text_color(Theme::text_muted()).child(tr("Format")))
                                .child(pill("seq-dec", tr("Decimal"), Radix::Decimal))
                                .child(pill("seq-hex", tr("Hex"), Radix::Hex))
                                .child(div().text_color(Theme::text_dim()).text_size(ui_px(11.)).child("Alt+H")),
                        )
                        .child(div().text_size(ui_px(11.5)).text_color(note.1).child(note.0)),
                )
                .into_any_element(),
        )
    }

    /// The conversions as popup items (Alt+Enter on a selection, Edit › Convert Selection…).
    pub(super) fn convert_items(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Vec<PopupItem> {
        if !ed.read(cx).has_selected_text() {
            return Vec::new();
        }
        let e = ed.read(cx);
        let first = e.buffer.selections.iter().map(|s| s.range()).filter(|r| !r.is_empty()).min_by_key(|r| r.start).unwrap_or_default();
        // A long text is not converted in every way for a line of preview.
        let text = (first.len() <= PREVIEWED).then(|| e.buffer.slice(first));
        let mut rows: Vec<(u8, PopupItem)> = Conversion::ALL
            .iter()
            .map(|&c| {
                let preview = text.as_ref().map(|t| c.preview(t));
                // What the text looks like comes first, what it is not comes last.
                let order = match &preview {
                    Some(Ok(_)) if c.recognizes() => 0,
                    Some(Err(_)) => 2,
                    _ => 1,
                };
                let detail = match preview {
                    Some(Ok(p)) => p,
                    Some(Err(e)) => e,
                    None if c.copies() => tr("to the clipboard").into(),
                    None => tr("Convert Selection").into(),
                };
                (order, PopupItem { label: c.label().into(), detail, hint: String::new(), target: Target::Intention(Box::new(Intent::Convert(c))) })
            })
            .collect();
        rows.sort_by_key(|r| r.0);
        rows.into_iter().map(|r| r.1).collect()
    }

    /// Edit › Convert Data Format…: the selection, or the whole file into a new one beside it.
    /// What would be lost is said on each row, before anything is written.
    pub(super) fn open_convert_format(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.text_tool_target(window, cx) else {
            self.status = tr("Convert Data Format works in an editor").into();
            return;
        };
        let e = ed.read(cx);
        let own = e.path.as_deref().and_then(Format::of);
        let selected = e.has_selected_text();
        let text = if selected { e.buffer.selected_text() } else { e.text_string() };
        if !selected && own.is_none() {
            self.show_toast(tr("Open a JSON, XML, YAML or TOML file, or select such a text").into(), false, cx);
            return;
        }
        if text.len() > datatree::convert::MAX_BYTES {
            self.show_toast(trf("Texts up to {n} MB are converted", &[("n", &(datatree::convert::MAX_BYTES >> 20).to_string())]), true, cx);
            return;
        }
        let work = cx.background_executor().spawn(async move {
            let from = if selected { convert::data_format(&text, own) } else { own }?;
            let into = [Format::Json, Format::JsonLines, Format::Yaml, Format::Toml].into_iter().filter(|t| *t != from);
            let results: Vec<_> = into.map(|to| (to, datatree::convert::convert(&text, from, to).map(|c| c.losses))).collect();
            Some((from, results))
        });
        cx.spawn_in(window, async move |this, cx| {
            let made = work.await;
            let _ = this.update_in(cx, |t, window, cx| {
                let Some((from, results)) = made else {
                    t.show_toast(tr("The selection is not JSON, XML, YAML or TOML").into(), true, cx);
                    return;
                };
                t.problems.intents = results.into_iter().map(|(to, r)| format_item(from, to, r)).collect();
                t.problems.intents_title = Some(tr("Convert Data Format"));
                ed.update(cx, |e, cx| window.focus(&e.focus_handle(cx)));
                t.open_popup(PopupKind::Intentions);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn convert_format(&mut self, from: Format, to: Format, ed: Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        let e = ed.read(cx);
        let selected = e.has_selected_text();
        let text = if selected { e.buffer.selected_text() } else { e.text_string() };
        let (path, version) = (e.path.clone(), e.buffer.version());
        let work = cx.background_executor().spawn(async move {
            let made = datatree::convert::convert(&text, from, to)?;
            if selected {
                return Ok((made, None));
            }
            let base = path.ok_or_else(|| tr("The file has no name yet: save it first").to_string())?;
            let new = write_beside(&base, extension(to), &made.text)?;
            Ok::<_, String>((made, Some(new)))
        });
        cx.spawn_in(window, async move |this, cx| {
            let made = work.await;
            let _ = this.update_in(cx, |t, window, cx| {
                match made {
                    Ok((_, Some(path))) => {
                        t.open_file(&path, window, cx);
                        t.status = trf("Created {file}", &[("file", &path.file_name().unwrap_or_default().to_string_lossy())]);
                    }
                    Ok((made, None)) => {
                        let done = ed.update(cx, |e, cx| {
                            // Typing meanwhile: the selection may be another one.
                            if e.buffer.version() != version || e.buffer.read_only {
                                return false;
                            }
                            e.buffer.replace_selections(&vec![made.text.trim_end().to_string(); e.buffer.selections.len()], true);
                            cx.notify();
                            true
                        });
                        t.status = if done { trf("{action}: done", &[("action", &trf("Convert to {format}", &[("format", to.name())]))]) } else { tr("The text has changed: try again").into() };
                    }
                    Err(e) => t.show_toast(e, true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Edit › Convert Selection…: the list of conversions.
    pub(super) fn open_convert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.text_tool_target(window, cx) else {
            self.status = tr("Convert Selection works in an editor").into();
            return;
        };
        let items = self.convert_items(&ed, cx);
        if items.is_empty() {
            self.show_toast(tr("Select the text to convert first").into(), false, cx);
            return;
        }
        self.problems.intents = items;
        self.problems.intents_title = Some(tr("Convert Selection"));
        self.open_popup(PopupKind::Intentions);
        cx.notify();
    }

    /// Run one conversion on every selection of the active editor.
    pub(super) fn run_conversion(&mut self, c: Conversion, ed: Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        if c.shows() {
            let text = ed.read(cx).buffer.selected_text();
            match c.apply(&text) {
                Ok(json) => {
                    let title = if c == Conversion::Jwt { tr("JWT (signature not checked)") } else { "UUID" };
                    self.open_value_tree(title.into(), &json, window, cx);
                }
                Err(e) => self.show_toast(e, true, cx),
            }
            return cx.notify();
        }
        match ed.update(cx, |e, cx| e.convert_selections(c, cx)) {
            Ok(Some(hash)) => {
                cx.write_to_clipboard(ClipboardItem::new_string(hash.clone()));
                let short: String = hash.lines().next().unwrap_or_default().chars().take(16).collect();
                let what = match c {
                    Conversion::Md5 => "MD5",
                    Conversion::Sha1 => "SHA-1",
                    Conversion::Sha256 => "SHA-256",
                    Conversion::Sha512 => "SHA-512",
                    _ => c.label(),
                };
                self.show_toast(trf("{what} copied: {value}…", &[("what", what), ("value", &short)]), false, cx);
            }
            Ok(None) => self.status = trf("{action}: done", &[("action", c.label())]),
            Err(e) => self.show_toast(format!("{}: {e}", c.label()), true, cx),
        }
        cx.notify();
    }

    /// `LITEBRISK_IDE_SMOKE_SEQCONV=1|hold`: a file with three lines, three carets, Insert Sequence
    /// (live preview, hex, Esc, Enter, one undo), then each conversion and two bad inputs.
    #[cfg(feature = "smoke")]
    pub(super) fn texttools_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use text::Selection;
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_SEQCONV").as_deref() == Ok("hold");
        let path = self.root.join("tools.txt");
        let _ = std::fs::write(&path, "item a\nitem b\nitem c\n");
        self.open_file(&path, window, cx);
        let Some(ed) = self.active_editor().cloned() else {
            eprintln!("smoke-text: FAIL no editor");
            return;
        };
        let text = |cx: &gpui::App| ed.read(cx).text_string();
        let check = |what: &str, ok: bool, got: String| eprintln!("smoke-text: {what} {} -> {got:?}", if ok { "ok" } else { "FAIL" });
        // Three carets after "item ".
        ed.update(cx, |e, _| e.buffer.selections = (0..3).map(|l| Selection::caret(l * 7 + 5)).collect());
        self.dispatch(keymap::Action::InsertSequence, window, cx);
        let t = text(cx);
        check("sequence default", t == "item 1a\nitem 2b\nitem 3c\n", t);
        let set = |this: &mut Self, i: usize, s: &str, cx: &mut Context<Self>| {
            if let Some(f) = this.seq.as_ref().map(|d| d.fields[i].clone()) {
                f.update(cx, |e, cx| e.replace_all_text(s, cx));
            }
            // Observers run after this update; recompute now to read the result.
            this.sequence_changed(cx);
        };
        set(self, 0, "8", cx);
        set(self, 2, "2", cx);
        let t = text(cx);
        check("sequence live 8, width 2", t == "item 08a\nitem 09b\nitem 10c\n", t);
        set(self, 0, "FE", cx);
        self.set_sequence_radix(Radix::Hex, cx);
        set(self, 1, "10", cx);
        let t = text(cx);
        check("sequence hex FE step 10", t == "item FEa\nitem 10Eb\nitem 11Ec\n", t);
        set(self, 1, "x", cx);
        let t = text(cx);
        let err = self.seq.as_ref().and_then(|d| d.error.clone()).unwrap_or_default();
        check("sequence bad step takes the preview back", t == "item a\nitem b\nitem c\n" && err.starts_with("Step"), format!("{t} / {err}"));
        if hold {
            set(self, 1, "1", cx);
            set(self, 0, "0", cx);
            set(self, 2, "3", cx);
            self.set_sequence_radix(Radix::Decimal, cx);
            eprintln!("smoke-text: holding the Insert Sequence popup");
            return;
        }
        set(self, 1, "1", cx);
        self.smoke_press("escape", window, cx);
        let t = text(cx);
        check("sequence Esc", t == "item a\nitem b\nitem c\n" && self.seq.is_none(), t);
        self.dispatch(keymap::Action::InsertSequence, window, cx);
        set(self, 0, "5", cx);
        self.smoke_press("enter", window, cx);
        let t = text(cx);
        check("sequence Enter", t == "item 5a\nitem 6b\nitem 7c\n" && self.seq.is_none(), t);
        ed.update(cx, |e, _| {
            e.buffer.undo();
        });
        let t = text(cx);
        check("sequence is one undo step", t == "item a\nitem b\nitem c\n", t);

        // Conversions on two selections ("a" and "b"), each one undo step.
        let select_ab = |cx: &mut Context<Self>| {
            ed.update(cx, |e, _| {
                e.buffer.selections = vec![Selection { anchor: 5, head: 6, goal_col: None }, Selection { anchor: 12, head: 13, goal_col: None }]
            })
        };
        for (c, want) in [
            (Conversion::Base64Encode, "item YQ==\nitem Yg==\nitem c\n"),
            (Conversion::UrlEncode, "item a\nitem b\nitem c\n"),
            (Conversion::PythonEscape, "item a\nitem b\nitem c\n"),
            (Conversion::JsonMinify, ""),
        ] {
            select_ab(cx);
            self.run_conversion(c, ed.clone(), window, cx);
            let t = text(cx);
            let ok = if want.is_empty() {
                t == "item a\nitem b\nitem c\n" && self.toast.as_ref().is_some_and(|(m, err)| *err && m.contains("Not valid JSON"))
            } else {
                t == want
            };
            check(c.label(), ok, format!("{t} / {:?}", self.toast));
            if t != "item a\nitem b\nitem c\n" {
                ed.update(cx, |e, _| {
                    e.buffer.undo();
                });
            }
        }
        select_ab(cx);
        self.run_conversion(Conversion::Md5, ed.clone(), window, cx);
        let clip = cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
        check(
            "Copy MD5 (two lines, text unchanged)",
            clip == "0cc175b9c0f1b6a831c399e269772661\n92eb5ffee6ae2fec3ad71c777531578f" && text(cx) == "item a\nitem b\nitem c\n",
            clip,
        );
        // Alt+Enter on a selection offers them.
        select_ab(cx);
        let n = self.convert_items(&ed, cx).len();
        check("Alt+Enter items on a selection", n == Conversion::ALL.len(), n.to_string());
        // Bad Base64 changes nothing.
        ed.update(cx, |e, _| e.buffer.selections = vec![Selection { anchor: 0, head: 6, goal_col: None }]);
        self.run_conversion(Conversion::Base64Decode, ed.clone(), window, cx);
        check("bad Base64", text(cx) == "item a\nitem b\nitem c\n", format!("{:?}", self.toast));
        eprintln!("smoke-text: done");
        cx.quit();
    }
}

/// A row of Convert Data Format: the format, and what it cannot hold.
fn format_item(from: Format, to: Format, losses: Result<Vec<(datatree::convert::Loss, usize)>, String>) -> PopupItem {
    let label = trf("Convert to {format}", &[("format", to.name())]);
    match losses {
        Ok(l) => {
            let detail = match l.as_slice() {
                [] => tr("nothing is lost").into(),
                l => l.iter().map(|(l, n)| loss_label(*l, *n)).collect::<Vec<_>>().join("; "),
            };
            PopupItem { label, detail, hint: String::new(), target: Target::Intention(Box::new(Intent::ConvertFormat(from, to))) }
        }
        Err(e) => PopupItem { label, detail: e, hint: String::new(), target: Target::Note },
    }
}

fn extension(f: Format) -> &'static str {
    match f {
        Format::Json => "json",
        Format::JsonLines => "jsonl",
        Format::Xml => "xml",
        Format::Yaml => "yaml",
        Format::Toml => "toml",
    }
}

/// Writes a new file next to `base` with another extension; an existing one is never touched.
fn write_beside(base: &std::path::Path, ext: &str, text: &str) -> Result<std::path::PathBuf, String> {
    use std::io::Write as _;
    let stem = base.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    for n in 1..1000 {
        let name = if n == 1 { format!("{stem}.{ext}") } else { format!("{stem} {n}.{ext}") };
        let path = base.with_file_name(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => return f.write_all(text.as_bytes()).map(|()| path).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Err(tr("There are too many files with this name").into())
}
