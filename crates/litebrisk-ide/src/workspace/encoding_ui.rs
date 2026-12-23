//! File Encoding: a click on the encoding in the status bar, File › File Properties, or the
//! banner over a file that looks wrongly read. The list has the likely encodings first; beside
//! it stand the lines of the file that tell, as the chosen one reads them. Reload reads the
//! file again in it, Convert writes the text in it.

use super::git_merge_ui::dialog_frame;
use super::Workspace;
use crate::editor::Editor;
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit::{self, OneLine as _};
use gpui::prelude::*;
use gpui::{div, px, uniform_list, Context, Entity, KeyDownEvent, ScrollStrategy, UniformListScrollHandle, Window};
use i18n::{tr, trf};
use text::encoding::TextEncoding;
use text::guess;

const ROW_H: f32 = 24.;
const ROWS: f32 = 10.;
const LINES: usize = 9;
const WIDTH: usize = 160;
/// Files up to this size are read whole to say which encodings cannot read them.
const WHOLE: usize = 1 << 20;

struct Choice {
    encoding: TextEncoding,
    preview: Vec<String>,
    likely: bool,
    /// Some bytes mean nothing in it.
    lossy: bool,
}

pub(super) struct EncodingDialog {
    editor: Entity<Editor>,
    name: String,
    now: TextEncoding,
    choices: Vec<Choice>,
    at: usize,
    error: Option<String>,
    scroll: UniformListScrollHandle,
}

/// Every encoding with what it makes of `bytes`: the likely ones first.
fn choices(bytes: &[u8]) -> Vec<Choice> {
    let likely: Vec<_> = guess::guesses(bytes).into_iter().take(4).map(|(e, _)| e).collect();
    let looked = &bytes[..bytes.len().min(WHOLE)];
    let mut v: Vec<Choice> = guess::choices()
        .into_iter()
        .map(|e| {
            let whole = looked.len() == bytes.len();
            let lossy = whole && guess::decode_as(looked, e).1;
            Choice { encoding: e, preview: guess::preview(bytes, e, LINES, WIDTH), likely: likely.contains(&e.encoding), lossy }
        })
        .collect();
    v.sort_by_key(|c| likely.iter().position(|e| *e == c.encoding.encoding).unwrap_or(likely.len()));
    v
}

impl EncodingDialog {
    fn picked(&self) -> &Choice {
        &self.choices[self.at]
    }

    /// Reload can read the file in the picked encoding. A byte order mark is not chosen: it
    /// is in the file or not.
    fn may_reload(&self) -> bool {
        let c = self.picked();
        !c.lossy && !c.encoding.bom && c.encoding != self.now
    }

    fn may_convert(&self) -> bool {
        self.picked().encoding != self.now
    }
}

impl Workspace {
    pub(super) fn open_encoding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor().cloned() else {
            self.status = tr("Open a text file to see its encoding").into();
            return;
        };
        self.save_all(cx);
        let Some(path) = ed.read(cx).path.clone() else { return };
        let read = cx.background_executor().spawn(async move { std::fs::read(&path).map(|b| choices(&b)) });
        cx.spawn_in(window, async move |this, cx| {
            let read = read.await;
            let _ = this.update_in(cx, |this, _, cx| {
                match read {
                    Ok(choices) => {
                        let (now, name) = (ed.read(cx).encoding(), ed.read(cx).title());
                        let wrong = ed.read(cx).read_error.is_some() || ed.read(cx).reads_wrongly();
                        let at = if wrong && choices[0].likely { Some(0) } else { choices.iter().position(|c| c.encoding == now) };
                        this.comfort.encoding =
                            Some(EncodingDialog { editor: ed, name, now, choices, at: at.unwrap_or(0), error: None, scroll: UniformListScrollHandle::new() });
                        this.encoding_pick(at.unwrap_or(0), cx);
                    }
                    Err(e) => this.show_toast(trf("Cannot read {file}: {error}", &[("file", &ed.read(cx).title()), ("error", &e.to_string())]), true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn encoding_pick(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(d) = self.comfort.encoding.as_mut() {
            d.at = i.min(d.choices.len() - 1);
            d.error = None;
            d.scroll.scroll_to_item(d.at, ScrollStrategy::Center);
        }
        cx.notify();
    }

    pub(super) fn encoding_apply(&mut self, convert: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &self.comfort.encoding else { return };
        if !(if convert { d.may_convert() } else { d.may_reload() }) {
            return;
        }
        let (ed, e) = (d.editor.clone(), d.picked().encoding);
        let done = ed.update(cx, |ed, cx| if convert { ed.convert_to(e, cx) } else { ed.reload_as(e, cx) });
        match done {
            Ok(()) => {
                let args = [("file", ed.read(cx).title()), ("encoding", e.label())];
                let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
                self.status = if convert { trf("{file} is saved in {encoding} now", &args) } else { trf("{file} is read as {encoding}", &args) };
                self.encoding_close(window, cx);
            }
            Err(why) => {
                if let Some(d) = self.comfort.encoding.as_mut() {
                    d.error = Some(why);
                }
            }
        }
        cx.notify();
    }

    fn encoding_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.comfort.encoding = None;
        self.focus_editor(window, cx);
        cx.notify();
    }

    pub(super) fn encoding_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &self.comfort.encoding else { return };
        let (at, last) = (d.at, d.choices.len() - 1);
        match e.keystroke.key.as_str() {
            "escape" => self.encoding_close(window, cx),
            "up" => self.encoding_pick(at.checked_sub(1).unwrap_or(last), cx),
            "down" => self.encoding_pick(if at == last { 0 } else { at + 1 }, cx),
            "home" => self.encoding_pick(0, cx),
            "end" => self.encoding_pick(last, cx),
            "enter" => self.encoding_apply(false, window, cx),
            _ => {}
        }
    }

    /// The encodings listed, whether each is likely, and the first line of its preview.
    #[cfg(feature = "smoke")]
    pub(super) fn encoding_rows(&self) -> Vec<(String, bool, String)> {
        let rows = self.comfort.encoding.iter().flat_map(|d| &d.choices);
        rows.map(|c| (c.encoding.label(), c.likely, c.preview.first().cloned().unwrap_or_default())).collect()
    }

    #[cfg(feature = "smoke")]
    pub(super) fn encoding_pick_named(&mut self, label: &str, cx: &mut Context<Self>) {
        let at = self.comfort.encoding.as_ref().and_then(|d| d.choices.iter().position(|c| c.encoding.label() == label));
        self.encoding_pick(at.expect("an encoding of the list"), cx);
    }

    #[cfg(feature = "smoke")]
    pub(super) fn encoding_error(&self) -> Option<String> {
        self.comfort.encoding.as_ref()?.error.clone()
    }

    pub(super) fn render_encoding(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let d = self.comfort.encoding.as_ref()?;
        let rows = uniform_list(
            "encodings",
            d.choices.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                let Some(d) = this.comfort.encoding.as_ref() else { return Vec::new() };
                range
                    .map(|i| {
                        let c = &d.choices[i];
                        let note = match () {
                            _ if c.encoding == d.now => tr("now"),
                            _ if c.likely => tr("likely"),
                            _ => "",
                        };
                        div()
                            .id(("encoding", i))
                            .h(ui_px(ROW_H))
                            .w_full()
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .rounded(px(4.))
                            .cursor_pointer()
                            .when(i == d.at, |r| r.bg(Theme::selection_row()))
                            .when(i != d.at, |r| r.hover(|s| s.bg(Theme::hover_row())))
                            .when(c.lossy, |r| r.text_color(Theme::text_dim()))
                            .child(div().flex_1().min_w_0().one_line().child(c.encoding.label()))
                            .child(div().text_size(ui_px(11.)).text_color(Theme::text_muted()).child(note))
                            .on_click(cx.listener(move |this, _, _, cx| this.encoding_pick(i, cx)))
                    })
                    .collect()
            }),
        )
        .track_scroll(d.scroll.clone())
        .h(ui_px(ROW_H * ROWS))
        .w(ui_px(190.))
        .flex_shrink_0();
        let picked = d.picked();
        let preview = div()
            .flex_1()
            .min_w_0()
            .h(ui_px(ROW_H * ROWS))
            .p(px(8.))
            .rounded(px(5.))
            .bg(Theme::editor_bg())
            .border_1()
            .border_color(Theme::divider())
            .overflow_hidden()
            .font_family(mono_font())
            .text_size(ui_px(12.))
            .children(picked.preview.iter().map(|l| div().h(ui_px(22.)).one_line().child(l.clone())));
        let about = match (&d.error, picked.lossy) {
            (Some(e), _) => div().text_color(Theme::error()).child(e.clone()),
            (None, true) => div().child(trf("The file has bytes that mean nothing in {encoding}", &[("encoding", &picked.encoding.label())])),
            (None, false) => div().child(tr("Reload reads the file again in this encoding. Convert keeps the text and saves the file in it.")),
        };
        let button = |id: &'static str, label: &'static str, enabled: bool, primary: bool| ui_kit::button(id, label, enabled, primary);
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(60.))
                .occlude()
                .child(
                    dialog_frame("encoding-dialog", 720. * crate::theme::ui_scale(), &trf("Encoding of {file}", &[("file", &d.name)]))
                        .child(div().flex().gap(px(10.)).child(rows).child(preview))
                        .child(div().py(px(10.)).text_size(ui_px(12.)).text_color(Theme::text_muted()).child(about))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap(px(8.))
                                .child(button("encoding-cancel", tr("Cancel"), true, false).on_click(cx.listener(|this, _, window, cx| this.encoding_close(window, cx))))
                                .child(
                                    button("encoding-convert", tr("Convert"), d.may_convert(), false)
                                        .on_click(cx.listener(|this, _, window, cx| this.encoding_apply(true, window, cx))),
                                )
                                .child(
                                    button("encoding-reload", tr("Reload"), d.may_reload(), true)
                                        .on_click(cx.listener(|this, _, window, cx| this.encoding_apply(false, window, cx))),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}
