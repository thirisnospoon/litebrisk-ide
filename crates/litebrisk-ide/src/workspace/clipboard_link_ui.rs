//! A link to a repository in the clipboard: offered on the empty editor area, once per link,
//! and filled into Get from Version Control. The clipboard is read only when the window comes
//! to the front with no file open, and when that dialog opens; what is in it is kept nowhere,
//! and a user name or token in a link is dropped before anything shows it.

use super::Workspace;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use git::RepoLink;
use gpui::prelude::*;
use gpui::{div, px, Context, Window};
use i18n::{tr, trf};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct ClipboardLink {
    offer: Option<RepoLink>,
    /// Links offered already, without their secrets; forgotten when the window closes.
    seen: HashSet<String>,
}

/// The repository the clipboard links to.
fn read(cx: &gpui::App) -> Option<RepoLink> {
    // Smokes must not depend on what the machine's clipboard holds.
    #[cfg(feature = "smoke")]
    let asked = std::env::var_os("LITEBRISK_IDE_SMOKE_CLIPLINK").is_some();
    #[cfg(not(feature = "smoke"))]
    let asked = false;
    if !settings::current().clipboard_links || crate::smoke::active() && !asked {
        return None;
    }
    git::repo_link(&cx.read_from_clipboard()?.text()?)
}

impl Workspace {
    /// The window came to the front: with nothing open in it, look for a link.
    pub(super) fn check_clipboard_link(&mut self, cx: &mut Context<Self>) {
        let busy = !self.tabs.is_empty() || self.clone_dialog.is_some() || self.new_project.is_some();
        // The link of the project that is open (its own page, most likely) is no news.
        let name = self.project_name();
        let found = if busy { None } else { read(cx).filter(|l| !git::repo_name(&l.url).is_some_and(|n| n.eq_ignore_ascii_case(&name))) };
        let c = &mut self.clipboard_link;
        if c.offer != found {
            c.offer = found.filter(|l| c.seen.insert(l.url.clone()));
            cx.notify();
        }
    }

    /// The link for Get from Version Control's empty URL field.
    pub(super) fn clipboard_link_for_dialog(&mut self, cx: &mut Context<Self>) -> Option<RepoLink> {
        let link = self.clipboard_link.offer.take().or_else(|| read(cx))?;
        self.clipboard_link.seen.insert(link.url.clone());
        Some(link)
    }

    /// The row under the hints of the empty editor area.
    pub(super) fn render_clipboard_link(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let link = self.clipboard_link.offer.as_ref()?;
        Some(
            div()
                .id("clipboard-link")
                .w(ui_px(460.))
                .max_w(gpui::relative(0.94))
                .px(px(10.))
                .py(px(5.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(6.))
                .border_1()
                .border_color(Theme::divider())
                .child(crate::icons::ui_icon("git-branch", 14., Theme::text_muted()))
                .child(div().flex_1().min_w_0().one_line().text_color(Theme::text_muted()).child(trf("In the clipboard: {link}", &[("link", &link.url)])))
                .child(ui_kit::button("clipboard-clone", tr("Clone…"), true, false).h(ui_px(22.)).on_click(cx.listener(|this, _, window: &mut Window, cx| this.open_clone_dialog(window, cx))))
                .child(ui_kit::icon_button("clipboard-close", "x", true).on_click(cx.listener(|this, _, _, cx| {
                    this.clipboard_link.offer = None;
                    cx.notify();
                })))
                .into_any_element(),
        )
    }
}

#[cfg(feature = "smoke")]
impl Workspace {
    pub(super) fn clipboard_link_offered(&self) -> Option<String> {
        self.clipboard_link.offer.as_ref().map(|l| l.url.clone())
    }
}
