//! Theme from Picture: a picture that is chosen or dropped gives a theme, shown before it is
//! saved among the user's themes. A saved one opens here again to be changed or deleted.
//! `picture_colors.rs` reads the picture, `themes::picture` mixes the theme.

use super::theme_ui::preview;
use super::Workspace;
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use gpui::prelude::*;
use gpui::{div, px, rgb, Context, Entity, ExternalPaths, Focusable, KeyDownEvent, PathPromptOptions, Task, Window};
use i18n::{tr, trf};
use settings::user_themes;
use std::path::{Path, PathBuf};
use themes::picture::Recipe;

pub(super) struct PictureTheme {
    /// The saved theme that is changed; None for a new one.
    id: Option<String>,
    name: Entity<Editor>,
    recipe: Option<Recipe>,
    /// Mixed from `recipe`.
    shown: Option<themes::Theme>,
    error: Option<String>,
    /// Reading a picture; replaced (and so stopped waiting for) by the next one.
    work: Option<Task<()>>,
    at: Control,
    /// Delete was pressed once: the next press deletes.
    delete_armed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Control {
    Choose,
    Light(bool),
    Accent(usize),
    Name,
    Delete,
    Cancel,
    Save,
}

impl PictureTheme {
    /// In the order of Tab.
    fn controls(&self) -> Vec<Control> {
        let mut v = vec![Control::Choose];
        if let Some(r) = &self.recipe {
            v.extend([Control::Light(false), Control::Light(true)]);
            v.extend((0..r.colors.len()).map(Control::Accent));
            v.push(Control::Name);
        }
        if self.id.is_some() {
            v.push(Control::Delete);
        }
        v.push(Control::Cancel);
        if self.recipe.is_some() {
            v.push(Control::Save);
        }
        v
    }

    pub(super) fn name_field(&self) -> Entity<Editor> {
        self.name.clone()
    }

    fn set(&mut self, recipe: Recipe) {
        self.shown = Some(recipe.theme("", ""));
        self.recipe = Some(recipe);
        self.error = None;
    }
}

/// "sunset_beach-2.png" → "Sunset beach 2".
fn name_of(path: &Path) -> String {
    let stem = path.file_stem().map(|s| s.to_string_lossy().replace(['_', '-', '.'], " ")).unwrap_or_default();
    let stem = stem.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = stem.chars();
    let name = chars.next().map(|c| c.to_uppercase().chain(chars).collect::<String>()).unwrap_or_default();
    user_themes::clean_name(&name).unwrap_or_else(|| tr("My theme").into())
}

impl Workspace {
    /// Theme from Picture, or the user's theme `id` to change.
    pub(super) fn open_picture_theme(&mut self, id: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let saved = id.and_then(|id| Some((id.to_string(), user_themes::recipe(id)?)));
        self.popup = None;
        let name = cx.new(|cx| {
            let mut e = Editor::scratch(saved.as_ref().map_or("", |(_, (name, _))| name), cx);
            e.buffer.auto_pairs = false;
            e.is_field = true;
            e
        });
        let mut d = PictureTheme { id: None, name, recipe: None, shown: None, error: None, work: None, at: Control::Choose, delete_armed: false };
        if let Some((id, (_, recipe))) = saved {
            d.id = Some(id);
            d.set(recipe);
        }
        self.look.picture_theme = Some(d);
        window.focus(&self.focus);
        cx.notify();
    }

    fn close_picture_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.look.picture_theme = None;
        self.focus_editor(window, cx);
        cx.notify();
    }

    fn choose_theme_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(tr("Choose").into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| this.read_theme_picture(path, cx));
        })
        .detach();
    }

    /// Reads the picture in the background; its theme is shown when it is ready.
    pub(super) fn read_theme_picture(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(d) = self.look.picture_theme.as_mut() else { return };
        d.error = None;
        let read = cx.background_executor().spawn({
            let path = path.clone();
            async move { crate::picture_colors::read(&path) }
        });
        d.work = Some(cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                let Some(d) = this.look.picture_theme.as_mut() else { return };
                d.work = None;
                match read {
                    Ok(recipe) => {
                        d.set(recipe);
                        d.at = Control::Save;
                        // A name that was typed stays.
                        if d.name.read(cx).text_string().trim().is_empty() {
                            d.name.update(cx, |e, cx| e.replace_all_text(&name_of(&path), cx));
                        }
                    }
                    Err(e) => d.error = Some(e),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn save_picture_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.look.picture_theme.as_mut() else { return };
        let Some(recipe) = d.recipe.as_ref() else { return };
        let name = d.name.read(cx).text_string();
        if user_themes::clean_name(&name).is_none() {
            d.error = Some(tr("Give the theme a name").into());
            d.at = Control::Name;
            window.focus(&d.name.read(cx).focus_handle(cx));
            return cx.notify();
        }
        match user_themes::save(d.id.as_deref(), &name, recipe) {
            Ok(id) => {
                self.use_theme(&id, window, cx);
                self.close_picture_theme(window, cx);
            }
            Err(e) => {
                d.error = Some(trf("Cannot save the theme: {error}", &[("error", &e.to_string())]));
                cx.notify();
            }
        }
    }

    /// Makes the theme `id` the setting: in the first-run setup or the Settings dialog while one
    /// is open (it saves the choice), else at once.
    fn use_theme(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.first_run.is_some() {
            return self.first_run_edit(|s| s.theme = id.into(), window);
        }
        if self.settings_dialog.is_some() {
            return self.settings_set_theme(id, window);
        }
        let s = settings::Settings { theme: id.into(), ..settings::current() };
        settings::apply(&s);
        self.status = match settings::save(&s) {
            Ok(()) => trf("Theme: {name}", &[("name", themes::active().name)]),
            Err(e) => trf("Cannot save settings: {err}", &[("err", &e.to_string())]),
        };
        window.refresh();
        cx.notify();
    }

    fn delete_picture_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.look.picture_theme.as_mut() else { return };
        let Some(id) = d.id.clone() else { return };
        if !std::mem::replace(&mut d.delete_armed, true) {
            return cx.notify();
        }
        // Whoever uses it gets the default theme of the same lightness.
        let instead = if themes::find(&id).is_some_and(|t| t.light) { "light" } else { settings::DEFAULT_THEME };
        if let Err(e) = user_themes::remove(&id) {
            d.error = Some(trf("Cannot delete the theme: {error}", &[("error", &e.to_string())]));
            return cx.notify();
        }
        self.settings_forget_theme(&id, instead, window);
        if settings::current().theme == id {
            self.use_theme(instead, window, cx);
        }
        self.close_picture_theme(window, cx);
    }

    fn picture_theme_press(&mut self, c: Control, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.look.picture_theme.as_mut() else { return };
        d.at = c;
        if c != Control::Delete {
            d.delete_armed = false;
        }
        if c == Control::Name {
            window.focus(&d.name.read(cx).focus_handle(cx));
        } else {
            window.focus(&self.focus);
        }
        match (c, d.recipe.clone()) {
            (Control::Choose, _) => self.choose_theme_picture(window, cx),
            (Control::Light(light), Some(r)) => d.set(Recipe { light, ..r }),
            (Control::Accent(accent), Some(r)) => d.set(Recipe { accent, ..r }),
            (Control::Delete, _) => return self.delete_picture_theme(window, cx),
            (Control::Cancel, _) => return self.close_picture_theme(window, cx),
            (Control::Save, _) => return self.save_picture_theme(window, cx),
            _ => {}
        }
        cx.notify();
    }

    /// False: the key goes on to the name field.
    pub(super) fn picture_theme_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.look.picture_theme.as_mut() else { return true };
        let k = &e.keystroke;
        let typing = d.name.read(cx).focus_handle(cx).is_focused(window);
        match k.key.as_str() {
            "escape" => self.close_picture_theme(window, cx),
            "tab" => {
                let all = d.controls();
                let n = all.len();
                let i = all.iter().position(|c| *c == d.at).unwrap_or(0);
                d.at = all[(i + if k.modifiers.shift { n - 1 } else { 1 }) % n];
                d.delete_armed = false;
                window.focus(&if d.at == Control::Name { d.name.read(cx).focus_handle(cx) } else { self.focus.clone() });
                cx.notify();
            }
            "enter" if typing => self.save_picture_theme(window, cx),
            "enter" | "space" if !typing => {
                let c = d.at;
                self.picture_theme_press(c, window, cx);
            }
            _ if typing => return false,
            _ => {}
        }
        true
    }

    fn picture_theme_click(c: Control, cx: &mut Context<Self>) -> super::settings_ui::ClickHandler {
        Box::new(cx.listener(move |this, _, window, cx| this.picture_theme_press(c, window, cx)))
    }

    pub(super) fn render_picture_theme(&self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let d = self.look.picture_theme.as_ref()?;
        let ring = |c: Control, out: f32| (d.at == c).then(|| ui_kit::focus_ring(ui_kit::RADIUS, out));
        let label = |text: &'static str| div().w(ui_px(90.)).flex_shrink_0().text_color(Theme::text_muted()).child(text);
        let hint = if d.work.is_some() { tr("Reading the picture…") } else { tr("Drop a picture here: a wallpaper, a logo, a photo") };
        let zone = div()
            .id("picture-theme-drop")
            .flex_shrink_0()
            .h(ui_px(56.))
            .px(px(14.))
            .flex()
            .items_center()
            .gap(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_dashed()
            .border_color(Theme::text_dim())
            .drag_over::<ExternalPaths>(|s, _, _, _| s.bg(Theme::selection_row()).border_color(Theme::accent()))
            .on_drop(cx.listener(|this, p: &ExternalPaths, _, cx| {
                if let Some(path) = p.paths().first() {
                    this.read_theme_picture(path.clone(), cx);
                }
            }))
            .child(div().flex_1().min_w_0().text_color(Theme::text_muted()).child(hint))
            .child(ui_kit::button("picture-theme-choose", tr("Choose Picture…"), true, d.recipe.is_none()).children(ring(Control::Choose, if d.recipe.is_none() { 3. } else { 0. })).on_click(Self::picture_theme_click(Control::Choose, cx)));
        let body = d.recipe.as_ref().zip(d.shown.as_ref()).map(|(r, theme)| {
            let kinds = [(false, tr("Dark")), (true, tr("Light"))]
                .map(|(light, name)| ui_kit::chip(("picture-theme-light", light as usize), name.into(), r.light == light, d.at == Control::Light(light)).on_click(Self::picture_theme_click(Control::Light(light), cx)));
            let accents = r.colors.iter().enumerate().map(|(i, &c)| {
                div()
                    .id(("picture-theme-accent", i))
                    .relative()
                    .size(ui_px(24.))
                    .rounded(px(ui_kit::RADIUS))
                    .border_1()
                    .border_color(Theme::divider())
                    .bg(rgb(c))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(i == r.accent, |d| {
                        let mark = if themes::contrast(c, 0xffffff) > themes::contrast(c, 0x000000) { gpui::white() } else { gpui::black() };
                        d.child(crate::icons::ui_icon("check-bold", 13., mark))
                    })
                    .children(ring(Control::Accent(i), 3.))
                    .on_click(Self::picture_theme_click(Control::Accent(i), cx))
            });
            let accents: Vec<_> = accents.collect();
            let typing = d.name.read(cx).focus_handle(cx).is_focused(window);
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(div().rounded(px(8.)).overflow_hidden().border_1().border_color(Theme::divider()).child(preview(theme, 1.7)))
                .child(div().flex().items_center().gap(px(6.)).child(label(tr("Kind"))).children(kinds))
                .when(!accents.is_empty(), |b| b.child(div().flex().items_center().gap(px(6.)).child(label(tr("Accent"))).children(accents)))
                .child(
                    div().flex().items_center().gap(px(6.)).child(label(tr("Name"))).child(
                        ui_kit::editor_field(&d.name, "", typing, false, ui_kit::CONTROL_H, cx)
                            .flex_1()
                            .id("picture-theme-name")
                            .on_click(Self::picture_theme_click(Control::Name, cx)),
                    ),
                )
        });
        let delete = if d.delete_armed { tr("Delete This Theme?") } else { tr("Delete") };
        let ready = d.recipe.is_some() && d.work.is_none();
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(50.))
                .occlude()
                .child(
                    div()
                        .id("picture-theme-dialog")
                        .w(ui_px(520.))
                        .max_w(gpui::relative(0.95))
                        .max_h(gpui::relative(0.9))
                        .overflow_y_scroll()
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
                        .child(div().text_size(ui_px(15.)).font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Theme from Picture")))
                        .child(zone)
                        .children(body)
                        .children(d.error.as_ref().map(|e| div().text_color(Theme::error()).child(e.clone())))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .when(d.id.is_some(), |b| {
                                    b.child(ui_kit::button("picture-theme-delete", delete, true, false).children(ring(Control::Delete, 0.)).on_click(Self::picture_theme_click(Control::Delete, cx)))
                                })
                                .child(div().flex_1())
                                .child(ui_kit::button("picture-theme-cancel", tr("Cancel"), true, false).children(ring(Control::Cancel, 0.)).on_click(Self::picture_theme_click(Control::Cancel, cx)))
                                .child(ui_kit::button("picture-theme-save", tr("Save and Use"), ready, true).children(ring(Control::Save, 3.)).when(ready, |b| b.on_click(Self::picture_theme_click(Control::Save, cx)))),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Smokes: (the error, whether a theme is shown and is a light one, the name).
    #[cfg(feature = "smoke")]
    pub(super) fn picture_theme_for_smoke(&self, cx: &gpui::App) -> Option<(Option<String>, Option<bool>, String)> {
        let d = self.look.picture_theme.as_ref().filter(|d| d.work.is_none())?;
        Some((d.error.clone(), d.shown.as_ref().map(|t| t.light), d.name.read(cx).text_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_files() {
        assert_eq!(name_of(Path::new("C:/x/sunset_beach-2.png")), "Sunset beach 2");
        assert_eq!(name_of(Path::new("гори.webp")), "Гори");
        assert_eq!(name_of(Path::new("...")), "My theme");
        assert!(name_of(Path::new(&"a".repeat(300))).len() <= user_themes::MAX_NAME);
    }
}
