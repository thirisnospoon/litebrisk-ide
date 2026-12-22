//! The colored project badge: in the title bar and in the Projects popup, with the menu that
//! picks another color ([`crate::project_color`]).

use super::menu_ui::Entry;
use super::project_ui::forget_project;
use super::{PopupKind, Workspace};
use crate::project_color::{self, letters, Picked, COLORS};
use crate::theme::{ui_px, Theme};
use gpui::prelude::*;
use gpui::{div, px, Context, Div, Hsla, MouseDownEvent, Pixels, Point, Task, Window};
use i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub(super) struct ProjectColors {
    picked: Picked,
    /// This window's project, for the title bar.
    own: usize,
    /// Reads and writes of the file, one after another.
    io: Task<()>,
    /// Counts the picks: what was read before the last one is out of date.
    picks: usize,
}

impl ProjectColors {
    pub fn new(root: &Path) -> Self {
        let picked = Picked::load(&project_color::file()).unwrap_or_else(|e| {
            eprintln!("cannot read the project colors: {e}");
            Picked::default()
        });
        ProjectColors { own: picked.color(root), picked, io: Task::ready(()), picks: 0 }
    }
}

/// A square with the project's first letters.
pub(super) fn badge(name: &str, color: Hsla, size: f32, font: f32) -> Div {
    div()
        .w(ui_px(size))
        .h(ui_px(size))
        .flex_none()
        .rounded(px(size * 0.2))
        .bg(color)
        .text_color(Theme::on_project())
        .flex()
        .items_center()
        .justify_center()
        .text_size(ui_px(font))
        .font_weight(gpui::FontWeight::BOLD)
        .child(letters(name))
}

impl Workspace {
    /// The title bar's badge.
    pub(super) fn title_badge(&self) -> Div {
        let color = if settings::project_colors() { Theme::project(self.project_colors.own) } else { Theme::accent() };
        badge(&self.project_name(), color, 24., 11.)
    }

    /// Right click on the badge or the project's name in the title bar.
    pub(super) fn title_badge_menu(&mut self, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if settings::project_colors() {
            cx.stop_propagation();
            self.open_menu(e.position, self.project_color_entries(&self.root, false), cx);
        }
    }

    /// Right click on a row of the Projects popup.
    pub(super) fn recent_project_menu(&mut self, root: &Path, pos: Point<Pixels>, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let mut v = Vec::new();
        if settings::project_colors() {
            v.push(Entry::Submenu { label: tr("Project Color").into(), entries: self.project_color_entries(root, true) });
        }
        let root = root.to_path_buf();
        v.push(Entry::Item {
            label: tr("Remove from Recent Projects").into(),
            shortcut: String::new(),
            enabled: true,
            run: Rc::new(move |this: &mut Workspace, _, cx| {
                forget_project(&root);
                this.update_taskbar_recent(cx);
                this.open_popup(PopupKind::Projects);
            }),
        });
        self.open_menu(pos, v, cx);
    }

    /// The color of a row of the Projects popup, unless the setting is off.
    pub(super) fn project_row_color(&self, root: &Path) -> Option<Hsla> {
        settings::project_colors().then(|| Theme::project(self.project_colors.picked.color(root)))
    }

    /// The colors to pick from and Reset Color. `reopen`: back to the Projects popup after it.
    pub(super) fn project_color_entries(&self, root: &Path, reopen: bool) -> Vec<Entry> {
        let run = |color: Option<usize>| {
            let root = root.to_path_buf();
            Rc::new(move |this: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| {
                this.set_project_color(root.clone(), color, cx);
                if reopen {
                    this.open_popup(PopupKind::Projects);
                }
            })
        };
        let now = self.project_colors.picked.color(root);
        let mut v: Vec<Entry> = COLORS
            .iter()
            .enumerate()
            .map(|(i, (_, label))| Entry::Color { label: tr(label).into(), color: Theme::project(i), chosen: i == now, run: run(Some(i)) })
            .collect();
        v.push(Entry::Separator);
        v.push(Entry::Item {
            label: tr("Reset Color").into(),
            shortcut: String::new(),
            enabled: self.project_colors.picked.get(root).is_some(),
            run: run(None),
        });
        v
    }

    fn set_project_color(&mut self, root: PathBuf, color: Option<usize>, cx: &mut Context<Self>) {
        let c = &mut self.project_colors;
        c.picked.set(&root, color);
        c.own = c.picked.color(&self.root);
        c.picks += 1;
        let before = std::mem::replace(&mut c.io, Task::ready(()));
        c.io = cx.spawn(async move |this, cx| {
            before.await;
            let saved = cx.background_executor().spawn(async move { project_color::save(&project_color::file(), &root, color) }).await;
            if let Err(e) = saved {
                let _ = this.update(cx, |this, cx| this.show_toast(trf("Cannot save the project color: {error}", &[("error", &e.to_string())]), true, cx));
            }
        });
        cx.notify();
    }

    /// The window is active again: a color may have been picked in another one.
    pub(super) fn reload_project_colors(&mut self, cx: &mut Context<Self>) {
        let c = &mut self.project_colors;
        let picks = c.picks;
        let before = std::mem::replace(&mut c.io, Task::ready(()));
        c.io = cx.spawn(async move |this, cx| {
            before.await;
            let read = cx.background_executor().spawn(async { Picked::load(&project_color::file()) }).await;
            let _ = this.update(cx, |this, cx| {
                let c = &mut this.project_colors;
                match read {
                    Ok(p) if c.picks == picks && p != c.picked => {
                        c.own = p.color(&this.root);
                        c.picked = p;
                        cx.notify();
                    }
                    Ok(_) => {}
                    Err(e) => eprintln!("cannot read the project colors: {e}"),
                }
            });
        });
    }

    #[cfg(feature = "smoke")]
    pub(super) fn own_project_color(&self) -> usize {
        self.project_colors.own
    }
}
