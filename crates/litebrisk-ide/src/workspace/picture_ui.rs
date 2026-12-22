//! Copy Code as Picture: the dialog with the picture as it will be (`code_picture.rs` draws
//! it), what to show around the code (remembered in the settings), Copy and Save as PNG.

use super::Workspace;
use crate::code_picture::{self, Card, Options};
use crate::editor::{Editor, PictureCode};
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use gpui::prelude::*;
use gpui::{div, img, px, App, Context, Entity, KeyDownEvent, RenderImage, Task, Window};
use i18n::{tr, trf};
use std::sync::Arc;

/// The preview's width in the dialog.
const PREVIEW_W: f32 = 640.;

pub struct PictureDialog {
    code: PictureCode,
    title: String,
    made: Option<Made>,
    error: Option<String>,
    /// Drawing in the background; replaced (and so stopped) by the next one.
    work: Option<Task<()>>,
    /// The control the keyboard is on.
    at: usize,
    /// Enter was pressed before the picture was ready.
    copy_when_ready: bool,
}

struct Made {
    png: Arc<Vec<u8>>,
    preview: Arc<RenderImage>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Control {
    Title,
    Numbers,
    Signature,
    Cancel,
    Save,
    Copy,
}

/// In the order of Tab. Copy only where the system's clipboard takes pictures.
fn controls() -> Vec<Control> {
    let mut v = vec![Control::Title, Control::Numbers, Control::Signature, Control::Cancel, Control::Save];
    if platform::clipboard::TAKES_IMAGES {
        v.push(Control::Copy);
    }
    v
}

fn options() -> Options {
    let s = settings::current();
    Options { title: s.picture_title, numbers: s.picture_numbers, signature: s.picture_signature }
}

impl Workspace {
    /// The editor whose code a picture is made of.
    pub(super) fn picture_editor(&self, cx: &App) -> Option<Entity<Editor>> {
        self.active_editor().filter(|_| self.active_table(cx).is_none()).cloned()
    }

    pub(super) fn open_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.focused_editor(window, cx).filter(|e| !e.read(cx).is_field);
        let Some(ed) = focused.or_else(|| self.picture_editor(cx)) else {
            self.status = tr("Open a file to make a picture of its code").into();
            return;
        };
        let (code, title) = ed.update(cx, |e, _| (e.picture_code(), e.title()));
        if code.lines.iter().all(|l| l.text.is_empty()) {
            self.status = tr("There is no code to make a picture of").into();
            return;
        }
        self.popup = None;
        // The last control is the default one.
        let at = controls().len() - 1;
        self.picture = Some(PictureDialog { code, title, made: None, error: None, work: None, at, copy_when_ready: false });
        self.draw_picture(window, cx);
    }

    /// Draws the picture with the options of now, in the background.
    fn draw_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &mut self.picture else { return };
        let card = Card::new(&d.code.lines, d.code.first, Some(&d.title), options(), window, cx);
        let width = (PREVIEW_W * crate::theme::ui_scale() * window.scale_factor()) as u32;
        d.work = Some(cx.spawn_in(window, async move |this, cx| {
            let made = cx
                .background_executor()
                .spawn(async move {
                    let image = card.draw()?;
                    Ok::<_, String>((code_picture::png(&image)?, code_picture::preview(&image, width)))
                })
                .await;
            let _ = this.update_in(cx, |t, window, cx| {
                let Some(d) = &mut t.picture else { return };
                d.work = None;
                match made {
                    Ok((png, preview)) => {
                        d.error = None;
                        let old = d.made.replace(Made { png: Arc::new(png), preview: Arc::new(preview) });
                        if let Some(old) = old {
                            cx.drop_image(old.preview, Some(window));
                        }
                    }
                    Err(e) => d.error = Some(e),
                }
                if std::mem::take(&mut d.copy_when_ready) {
                    t.copy_picture(window, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn close_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(made) = self.picture.take().and_then(|d| d.made) {
            cx.drop_image(made.preview, Some(window));
        }
        self.focus_editor(window, cx);
        cx.notify();
    }

    fn copy_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &mut self.picture else { return };
        if d.work.is_some() {
            d.copy_when_ready = true;
            return;
        }
        let Some(made) = &d.made else { return };
        cx.write_to_clipboard(gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(gpui::ImageFormat::Png, made.png.to_vec())));
        self.status = tr("Picture of the code copied to the clipboard").into();
        self.close_picture(window, cx);
    }

    fn save_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.picture.as_ref().filter(|d| d.work.is_none()) else { return };
        let Some(png) = d.made.as_ref().map(|m| m.png.clone()) else { return };
        let stem = std::path::Path::new(&d.title).file_stem().map_or_else(|| "code".into(), |s| s.to_string_lossy().into_owned());
        let rx = cx.prompt_for_new_path(&self.root, Some(&format!("{stem}.png")));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(to))) = rx.await else { return };
            let file = to.clone();
            let saved = cx.background_executor().spawn(async move { platform::fs::write_atomic(&file, &png) }).await;
            let _ = this.update_in(cx, |t, window, cx| {
                match saved {
                    Ok(()) => {
                        t.status = trf("Picture saved to {file}", &[("file", &to.display().to_string())]);
                        t.close_picture(window, cx);
                    }
                    Err(e) => t.status = trf("Cannot save the picture: {error}", &[("error", &e.to_string())]),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn picture_press(&mut self, c: Control, window: &mut Window, cx: &mut Context<Self>) {
        let mut s = settings::current();
        match c {
            Control::Title => s.picture_title = !s.picture_title,
            Control::Numbers => s.picture_numbers = !s.picture_numbers,
            Control::Signature => s.picture_signature = !s.picture_signature,
            Control::Cancel => return self.close_picture(window, cx),
            Control::Save => return self.save_picture(window, cx),
            Control::Copy => return self.copy_picture(window, cx),
        }
        settings::apply(&s);
        if let Err(e) = settings::save(&s) {
            self.status = trf("Cannot save the settings: {error}", &[("error", &e.to_string())]);
        }
        self.draw_picture(window, cx);
    }

    pub(super) fn picture_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let all = controls();
        let m = e.keystroke.modifiers;
        let Some(d) = &mut self.picture else { return };
        match e.keystroke.key.as_str() {
            "escape" => self.close_picture(window, cx),
            "tab" => {
                d.at = (d.at + if m.shift { all.len() - 1 } else { 1 }) % all.len();
                cx.notify();
            }
            "c" if m.secondary() && platform::clipboard::TAKES_IMAGES => self.copy_picture(window, cx),
            "s" if m.secondary() => self.save_picture(window, cx),
            "enter" | "space" => {
                let c = all[d.at];
                self.picture_press(c, window, cx);
            }
            _ => {}
        }
    }

    /// The dialog's picture, for the smoke test.
    #[cfg(feature = "smoke")]
    pub(super) fn picture_png(&self) -> Option<Arc<Vec<u8>>> {
        let d = self.picture.as_ref().filter(|d| d.work.is_none())?;
        d.made.as_ref().map(|m| m.png.clone())
    }

    pub(super) fn render_picture(&self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let d = self.picture.as_ref()?;
        let on = controls()[d.at];
        let options = options();
        let toggle = |id: &'static str, label: &'static str, checked: bool, c: Control| {
            div()
                .id(id)
                .relative()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(6.))
                .h(ui_px(24.))
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|s| s.bg(Theme::hover_row()))
                .child(super::checkbox(Some(checked)))
                .child(label)
                .when(on == c, |d| d.child(ui_kit::focus_ring(4., 0.)))
                .on_click(cx.listener(move |this, _, window, cx| this.picture_press(c, window, cx)))
        };
        let ready = d.work.is_none() && d.made.is_some();
        let button = |id: &'static str, label: &'static str, enabled: bool, c: Control, primary: bool| {
            ui_kit::button(id, label, enabled, primary)
                .when(on == c, |d| d.child(ui_kit::focus_ring(ui_kit::RADIUS, if primary { 3. } else { 0. })))
                .on_click(cx.listener(move |this, _, window, cx| this.picture_press(c, window, cx)))
        };
        let copies = platform::clipboard::TAKES_IMAGES;
        // The dialog fits a small screen: the picture scrolls in what the rest leaves.
        let room = (f32::from(window.viewport_size().height) - 230. * crate::theme::ui_scale()).max(120.);
        let picture = match (&d.made, &d.error) {
            (_, Some(e)) => div().p(px(16.)).text_color(Theme::error()).child(trf("Cannot draw the picture: {error}", &[("error", e)])).into_any_element(),
            (Some(m), None) => {
                let size = m.preview.size(0).map(|v| v.0 as f32 / window.scale_factor());
                img(m.preview.clone()).w(px(size.width)).h(px(size.height)).flex_shrink_0().into_any_element()
            }
            (None, None) => div().h(px(120.)).flex().items_center().text_color(Theme::text_dim()).child(tr("Drawing…")).into_any_element(),
        };
        let note = if d.code.cut { tr("Long code is cut: 200 lines of 160 characters at most") } else { "" };
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(40.))
                .occlude()
                .child(
                    div()
                        .id("picture-dialog")
                        .w(ui_px(PREVIEW_W + 38.))
                        .max_w(gpui::relative(0.97))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .p(px(18.))
                        .bg(Theme::panel())
                        .border_1()
                        .border_color(Theme::divider())
                        .rounded(px(10.))
                        .map(ui_kit::floating)
                        .text_size(ui_px(13.))
                        .text_color(Theme::text())
                        .child(div().text_size(ui_px(15.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Copy Code as Picture")))
                        .child(
                            div()
                                .id("picture-preview")
                                .max_h(px(room))
                                .rounded(px(8.))
                                .bg(Theme::editor_bg())
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .items_center()
                                .child(picture),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(toggle("picture-title", tr("File name"), options.title, Control::Title))
                                .child(toggle("picture-numbers", tr("Line numbers"), options.numbers, Control::Numbers))
                                .child(toggle("picture-signature", tr("Signature"), options.signature, Control::Signature)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(div().flex_1().min_w_0().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(note))
                                .child(button("picture-cancel", tr("Cancel"), true, Control::Cancel, false))
                                .child(button("picture-save", tr("Save as PNG…"), ready, Control::Save, !copies))
                                .when(copies, |d| d.child(button("picture-copy", tr("Copy"), ready, Control::Copy, true))),
                        ),
                )
                .into_any_element(),
        )
    }
}
