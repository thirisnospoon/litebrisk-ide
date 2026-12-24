//! Clean Screenshot: this window as a picture with names, paths, e-mails and secrets covered
//! (`clean_shot.rs` finds them). The dialog shows the picture before it goes anywhere: a click
//! takes a cover away or puts it back, a drag adds one; then Copy or Save. The window is drawn
//! anew into a picture; the screen, with what other windows show, is not read.

use super::git_merge_ui::dialog_frame;
use super::Workspace;
use crate::clean_shot::{self, Cover, Names, What, COVER};
use crate::code_picture;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use gpui::prelude::*;
use gpui::{canvas, div, img, point, px, size, Bounds, Context, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, RenderImage, Task, Window};
use i18n::{tr, trf};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

/// A shorter drag is a click.
const DRAG: f32 = 4.;

pub(super) struct CleanShot {
    image: Arc<image::RgbImage>,
    /// Pixels of the picture for one of the window.
    scale: f32,
    /// The window's size when it was taken.
    window: gpui::Size<Pixels>,
    /// The editor in it.
    editor: Option<Bounds<Pixels>>,
    only_editor: bool,
    covers: Vec<Cover>,
    /// Which kinds are covered.
    kinds: [(What, bool); 4],
    preview: Option<Arc<RenderImage>>,
    /// Where the preview is on the screen.
    shown_at: Rc<Cell<Bounds<Pixels>>>,
    /// A drag, in the window of the picture: from, to.
    drag: Option<(Point<Pixels>, Point<Pixels>)>,
    at: usize,
    busy: bool,
    work: Option<Task<()>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Control {
    Kind(usize),
    OnlyEditor,
    Cancel,
    Save,
    Copy,
}

impl CleanShot {
    fn controls(&self) -> Vec<Control> {
        let mut v: Vec<Control> = (0..self.kinds.len()).map(Control::Kind).collect();
        v.extend(self.editor.map(|_| Control::OnlyEditor));
        v.extend([Control::Cancel, Control::Save]);
        if platform::clipboard::TAKES_IMAGES {
            v.push(Control::Copy);
        }
        v
    }

    /// The part of the window that is in the picture.
    fn part(&self) -> Bounds<Pixels> {
        self.editor.filter(|_| self.only_editor).unwrap_or(Bounds::new(Point::default(), self.window))
    }

    fn crop(&self) -> Option<[u32; 4]> {
        self.editor.filter(|_| self.only_editor).map(|e| {
            let s = |v: Pixels| (f32::from(v) * self.scale).round().max(0.) as u32;
            [s(e.left()), s(e.top()), s(e.size.width), s(e.size.height)]
        })
    }

    /// A place of the screen in the window of the picture.
    fn place(&self, p: Point<Pixels>) -> Point<Pixels> {
        let (shown, part) = (self.shown_at.get(), self.part());
        let k = f32::from(part.size.width) / f32::from(shown.size.width).max(1.);
        let inside = |v: Pixels, from: Pixels, len: Pixels, base: Pixels| base + ((v - from) * k).clamp(px(0.), len);
        point(inside(p.x, shown.left(), part.size.width, part.left()), inside(p.y, shown.top(), part.size.height, part.top()))
    }

    fn is_on(&self, c: &Cover) -> bool {
        c.on && self.kinds.iter().all(|(w, on)| *w != c.what || *on)
    }

    /// The picture as it leaves the program.
    fn finished(&self) -> impl FnOnce() -> Result<Vec<u8>, String> + Send + use<> {
        let covers: Vec<_> = self.covers.iter().filter(|c| self.is_on(c)).map(|c| clean_shot::in_picture(&c.area, self.scale, self.image.dimensions())).collect();
        let (image, crop) = (self.image.clone(), self.crop());
        move || code_picture::png(&clean_shot::finish(&image, crop, &covers))
    }

    fn area_of(drag: (Point<Pixels>, Point<Pixels>)) -> Bounds<Pixels> {
        let (a, b) = drag;
        Bounds::from_corners(point(a.x.min(b.x), a.y.min(b.y)), point(a.x.max(b.x), a.y.max(b.y)))
    }
}

impl Workspace {
    /// The names this window may show: who works here and with whom, and on what.
    fn shown_names(&self, cx: &gpui::App) -> (Vec<String>, Vec<String>) {
        let authors: std::collections::HashSet<&str> = self.git(cx).into_iter().flat_map(|g| &g.log).map(|c| c.author.as_str()).collect();
        let people = authors.into_iter().map(str::to_string).collect();
        let mut others: Vec<String> = ["USERNAME", "USER", "COMPUTERNAME", "HOSTNAME"].iter().filter_map(|v| std::env::var(v).ok()).collect();
        others.extend(self.root.file_name().filter(|_| !self.light).map(|n| n.to_string_lossy().into_owned()));
        (people, others)
    }

    pub(super) fn open_clean_shot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        self.close_clean_shot(window, cx);
        let (mut people, others) = self.shown_names(cx);
        let repo = self.git(cx).map(|g| g.repo.clone());
        let mine = cx.background_executor().spawn(async move { repo.and_then(|r| r.user_name()).or_else(git::global_user_name) });
        self.comfort.shot_work = Some(cx.spawn_in(window, async move |this, cx| {
            people.extend(mine.await);
            // The popup or the menu that asked for this is gone by the next frame, and the
            // window cannot be drawn while one of its views is being updated.
            let taken = cx.update(|window, cx| window.picture(cx).map(|p| (p, window.scale_factor(), window.viewport_size())));
            let _ = this.update_in(cx, |this, window, cx| {
                let ((image, texts), scale, size) = match taken {
                    Ok(Ok(t)) => t,
                    Ok(Err(e)) | Err(e) => return this.show_toast(trf("Cannot make the screenshot: {error}", &[("error", &e.to_string())]), true, cx),
                };
                let env = this.editors().any(|e| e.read(cx).path.as_deref().is_some_and(|p| crate::editor::secrets::env_like(Some(p))));
                let editor = this.active_editor().and_then(|e| e.read(cx).shown_bounds());
                let covers = clean_shot::find(&texts, &Names::new(people, others), env);
                let mut shot = CleanShot {
                    image: Arc::new(image),
                    scale,
                    window: size,
                    editor,
                    only_editor: false,
                    covers,
                    kinds: [What::Name, What::Path, What::Email, What::Secret].map(|w| (w, true)),
                    preview: None,
                    shown_at: Rc::default(),
                    drag: None,
                    at: 0,
                    busy: false,
                    work: None,
                };
                // The last control is the default one.
                shot.at = shot.controls().len() - 1;
                this.comfort.shot = Some(shot);
                this.draw_clean_shot(window, cx);
            });
        }));
    }

    /// The picture for the dialog, without the covers: they are drawn over it.
    fn draw_clean_shot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &mut self.comfort.shot else { return };
        let (image, crop) = (d.image.clone(), d.crop());
        let width = (f32::from(preview_size(d.part().size, window).width) * window.scale_factor()).ceil() as u32;
        d.work = Some(cx.spawn_in(window, async move |this, cx| {
            let made = cx.background_executor().spawn(async move { code_picture::preview(&clean_shot::finish(&image, crop, &[]), width) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(d) = &mut this.comfort.shot else { return };
                if let Some(old) = d.preview.replace(Arc::new(made)) {
                    cx.drop_image(old, Some(window));
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn close_clean_shot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.comfort.shot.take() else { return };
        if let Some(p) = d.preview {
            cx.drop_image(p, Some(window));
        }
        self.focus_editor(window, cx);
        cx.notify();
    }

    fn clean_shot_press(&mut self, c: Control, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &mut self.comfort.shot else { return };
        match c {
            Control::Kind(i) => d.kinds[i].1 = !d.kinds[i].1,
            Control::OnlyEditor => {
                d.only_editor = !d.only_editor;
                d.drag = None;
                self.draw_clean_shot(window, cx);
            }
            Control::Cancel => self.close_clean_shot(window, cx),
            Control::Save => self.save_clean_shot(window, cx),
            Control::Copy => self.copy_clean_shot(window, cx),
        }
        cx.notify();
    }

    fn copy_clean_shot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.comfort.shot.as_mut().filter(|d| !d.busy) else { return };
        d.busy = true;
        let png = cx.background_executor().spawn({
            let make = d.finished();
            async move { make() }
        });
        d.work = Some(cx.spawn_in(window, async move |this, cx| {
            let png = png.await;
            let _ = this.update_in(cx, |this, window, cx| match png {
                Ok(png) => {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(gpui::ImageFormat::Png, png)));
                    this.status = tr("Screenshot copied to the clipboard").into();
                    this.close_clean_shot(window, cx);
                }
                Err(e) => this.clean_shot_failed(e, cx),
            });
        }));
    }

    fn save_clean_shot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.comfort.shot.as_mut().filter(|d| !d.busy) else { return };
        d.busy = true;
        let make = d.finished();
        let rx = cx.prompt_for_new_path(&self.root, Some("screenshot.png"));
        d.work = Some(cx.spawn_in(window, async move |this, cx| {
            let to = match rx.await {
                Ok(Ok(Some(to))) => to,
                _ => {
                    let _ = this.update(cx, |this, _| this.comfort.shot.as_mut().map(|d| d.busy = false));
                    return;
                }
            };
            let file = to.clone();
            let saved = cx.background_executor().spawn(async move { platform::fs::write_atomic(&file, &make()?).map_err(|e| e.to_string()) }).await;
            let _ = this.update_in(cx, |this, window, cx| match saved {
                Ok(()) => {
                    this.status = trf("Screenshot saved to {file}", &[("file", &to.display().to_string())]);
                    this.close_clean_shot(window, cx);
                }
                Err(e) => this.clean_shot_failed(e, cx),
            });
        }));
    }

    fn clean_shot_failed(&mut self, e: String, cx: &mut Context<Self>) {
        if let Some(d) = &mut self.comfort.shot {
            d.busy = false;
        }
        self.show_toast(trf("Cannot save the screenshot: {error}", &[("error", &e)]), true, cx);
    }

    pub(super) fn clean_shot_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        let Some(d) = &mut self.comfort.shot else { return };
        let all = d.controls();
        match e.keystroke.key.as_str() {
            "escape" => self.close_clean_shot(window, cx),
            "tab" => {
                d.at = (d.at + if m.shift { all.len() - 1 } else { 1 }) % all.len();
                cx.notify();
            }
            "c" if m.secondary() && platform::clipboard::TAKES_IMAGES => self.copy_clean_shot(window, cx),
            "s" if m.secondary() => self.save_clean_shot(window, cx),
            "enter" | "space" => {
                let c = all[d.at.min(all.len() - 1)];
                self.clean_shot_press(c, window, cx);
            }
            _ => {}
        }
    }

    fn clean_shot_mouse(&mut self, at: Point<Pixels>, phase: Phase, cx: &mut Context<Self>) {
        let Some(d) = &mut self.comfort.shot else { return };
        let here = d.place(at);
        match (phase, d.drag) {
            (Phase::Down, _) => d.drag = Some((here, here)),
            (Phase::Move, Some((from, _))) => d.drag = Some((from, here)),
            (Phase::Up, Some((from, _))) => {
                d.drag = None;
                let area = CleanShot::area_of((from, here));
                if f32::from(area.size.width).max(f32::from(area.size.height)) >= DRAG {
                    d.covers.push(Cover { area, what: What::Own, on: true });
                } else if let Some(i) = d.covers.iter().rposition(|c| c.area.contains(&here)) {
                    // One of a kind that is off comes back alone only with its kind.
                    match d.covers[i].what {
                        What::Own => {
                            d.covers.remove(i);
                        }
                        what if d.kinds.contains(&(what, false)) => return,
                        _ => d.covers[i].on = !d.covers[i].on,
                    }
                }
            }
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn render_clean_shot(&self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let d = self.comfort.shot.as_ref()?;
        let all = d.controls();
        let focus = all[d.at.min(all.len() - 1)];
        let part = d.part();
        let fit = preview_size(part.size, window);
        let k = f32::from(fit.width) / f32::from(part.size.width).max(1.);
        let place = |a: &Bounds<Pixels>| {
            let a = a.intersect(&part);
            div().absolute().left((a.left() - part.left()) * k).top((a.top() - part.top()) * k).w(a.size.width * k).h(a.size.height * k)
        };
        let cover = gpui::rgb(u32::from_be_bytes([0, COVER[0], COVER[1], COVER[2]]));
        let covers = d.covers.iter().filter(|c| part.intersects(&c.area)).filter_map(|c| {
            if d.is_on(c) {
                return Some(place(&c.area).bg(cover));
            }
            // One taken away: an outline, to put it back.
            (!c.on && d.kinds.contains(&(c.what, true))).then(|| place(&c.area).border_1().border_dashed().border_color(cover))
        });
        let drawn = d.drag.map(|r| place(&CleanShot::area_of(r)).bg(cover).opacity(0.7));
        let shown_at = d.shown_at.clone();
        let picture = div()
            .id("clean-shot-picture")
            .relative()
            .w(fit.width)
            .h(fit.height)
            .flex_shrink_0()
            .overflow_hidden()
            .border_1()
            .border_color(Theme::divider())
            .cursor(gpui::CursorStyle::Crosshair)
            .child(canvas(move |b, _, _| shown_at.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
            .children(d.preview.clone().map(|p| img(p).absolute().top_0().left_0().size_full()))
            .children(covers)
            .children(drawn)
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| this.clean_shot_mouse(e.position, Phase::Down, cx)));
        let labels = [tr("Names"), tr("Paths"), tr("E-mails"), tr("Secrets")];
        let kinds = labels.into_iter().enumerate().map(|(i, label)| {
            let c = Control::Kind(i);
            ui_kit::checkbox(("clean-shot-kind", i), d.kinds[i].1, focus == c, label, "").on_click(cx.listener(move |this, _, window, cx| this.clean_shot_press(c, window, cx)))
        });
        let kinds: Vec<_> = kinds.collect();
        let only = d.editor.map(|_| {
            ui_kit::checkbox("clean-shot-editor", d.only_editor, focus == Control::OnlyEditor, tr("Only the editor"), "")
                .on_click(cx.listener(|this, _, window, cx| this.clean_shot_press(Control::OnlyEditor, window, cx)))
        });
        let ready = d.preview.is_some() && !d.busy;
        let copies = platform::clipboard::TAKES_IMAGES;
        let button = |id: &'static str, label: &'static str, enabled: bool, c: Control, primary: bool| {
            ui_kit::button(id, label, enabled, primary)
                .when(focus == c, |d| d.child(ui_kit::focus_ring(ui_kit::RADIUS, if primary { 3. } else { 0. })))
                .on_click(cx.listener(move |this, _, window, cx| this.clean_shot_press(c, window, cx)))
        };
        let buttons = div()
            .flex()
            .flex_shrink_0()
            .gap(px(8.))
            .child(button("clean-shot-cancel", tr("Cancel"), true, Control::Cancel, false))
            .child(button("clean-shot-save", tr("Save as PNG…"), ready, Control::Save, !copies))
            .when(copies, |b| b.child(button("clean-shot-copy", tr("Copy"), ready, Control::Copy, true)));
        let note = tr("Look it over before you share it: not every name can be known. Click a cover to take it away, drag to add one.");
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(16.))
                .occlude()
                .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                    if this.comfort.shot.as_ref().is_some_and(|d| d.drag.is_some()) {
                        this.clean_shot_mouse(e.position, Phase::Move, cx);
                    }
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, cx| this.clean_shot_mouse(e.position, Phase::Up, cx)))
                .child(
                    dialog_frame("clean-shot-dialog", f32::from(fit.width) + 40., tr("Clean Screenshot"))
                        .min_w(px(560.))
                        .child(div().flex().justify_center().child(picture))
                        .child(div().flex().flex_wrap().gap(px(16.)).pt(px(10.)).children(kinds).children(only))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .pt(px(10.))
                                .child(div().flex_1().min_w_0().text_size(ui_px(12.)).text_color(Theme::text_muted()).child(note))
                                .child(buttons),
                        ),
                )
                .into_any_element(),
        )
    }

    /// A press and a release at two places of the window in the picture.
    #[cfg(feature = "smoke")]
    pub(super) fn clean_shot_drag_for_smoke(&mut self, from: Point<Pixels>, to: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(d) = &self.comfort.shot else { return };
        let (shown, part) = (d.shown_at.get(), d.part());
        let k = f32::from(shown.size.width) / f32::from(part.size.width);
        let on_screen = |p: Point<Pixels>| point(shown.left() + (p.x - part.left()) * k, shown.top() + (p.y - part.top()) * k);
        self.clean_shot_mouse(on_screen(from), Phase::Down, cx);
        self.clean_shot_mouse(on_screen(to), Phase::Move, cx);
        self.clean_shot_mouse(on_screen(to), Phase::Up, cx);
    }

    /// The PNG as Copy and Save make it, and the covers of the smoke's picture.
    #[cfg(feature = "smoke")]
    pub(super) fn clean_shot_for_smoke(&self) -> Option<(Vec<u8>, Vec<Cover>, f32)> {
        let d = self.comfort.shot.as_ref().filter(|d| d.preview.is_some())?;
        Some((d.finished()().ok()?, d.covers.clone(), d.scale))
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Down,
    Move,
    Up,
}

/// The size of the picture in the dialog: all of it fits the window.
fn preview_size(part: gpui::Size<Pixels>, window: &Window) -> gpui::Size<Pixels> {
    let v = window.viewport_size();
    let (w, h) = (f32::from(part.width).max(1.), f32::from(part.height).max(1.));
    let room = 205. * crate::theme::ui_scale();
    let k = ((f32::from(v.width) * 0.9 - 40.) / w).min((f32::from(v.height) - room) / h).clamp(0.05, 1.);
    size(px(w * k), px(h * k))
}
