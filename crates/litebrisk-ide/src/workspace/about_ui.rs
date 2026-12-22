//! Help › About Litebrisk IDE: the version, the copyright, the license and the credit line that
//! the license's additional term (see `NOTICE`) asks every copy and modified version to keep.

use super::update_ui::{button, link};
use super::Workspace;
use crate::theme::{ui_px, Theme};
use gpui::prelude::*;
use gpui::{div, px, Context, KeyDownEvent};
use i18n::{tr, trf};

/// The credit line of `NOTICE`. Kept in English, word for word, in every language.
pub(crate) const CREDIT: &str = "This software is based on Litebrisk IDE developed by Andrii Yelshyn\nOriginal project: https://github.com/thirisnospoon/litebrisk-ide";

const PROJECT_PAGE: &str = "https://github.com/thirisnospoon/litebrisk-ide";
const LICENSE_PAGE: &str = "https://github.com/thirisnospoon/litebrisk-ide/blob/main/LICENSE";
const NOTICES_PAGE: &str = "https://github.com/thirisnospoon/litebrisk-ide/blob/main/THIRD-PARTY-NOTICES.txt";

impl Workspace {
    pub(super) fn open_about(&mut self, cx: &mut Context<Self>) {
        self.about = true;
        cx.notify();
    }

    pub(super) fn about_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        if matches!(e.keystroke.key.as_str(), "escape" | "enter") {
            self.about = false;
            cx.notify();
        }
    }

    pub(super) fn render_about(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.about {
            return None;
        }
        let version = trf("Version {version}", &[("version", env!("CARGO_PKG_VERSION"))]);
        let credit = CREDIT.lines().map(|l| div().child(l)).collect::<Vec<_>>();
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(70.))
                .occlude()
                .child(
                    div()
                        .id("about-dialog")
                        .w(ui_px(560.))
                        .max_w(gpui::relative(0.95))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .p(px(18.))
                        .bg(Theme::panel())
                        .border_1()
                        .border_color(Theme::divider())
                        .rounded(px(10.))
                        .map(crate::ui_kit::floating)
                        .text_size(ui_px(13.))
                        .text_color(Theme::text())
                        .child(
                            div()
                                .flex()
                                .gap(px(12.))
                                .items_center()
                                .child(div().size(ui_px(40.)).flex_shrink_0().flex().items_center().justify_center().rounded(px(9.)).bg(Theme::accent()).child(
                                    crate::icons::ui_icon("zap", 20., Theme::on_accent()),
                                ))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(div().text_size(ui_px(17.)).font_weight(gpui::FontWeight::SEMIBOLD).child("Litebrisk IDE"))
                                        .child(div().text_size(ui_px(12.5)).text_color(Theme::text_dim()).child(version)),
                                ),
                        )
                        .child(div().text_color(Theme::text_muted()).child("Copyright © 2026 Andrii Yelshyn"))
                        .child(div().text_color(Theme::text_muted()).child(tr(
                            "Litebrisk IDE is free software under the GNU General Public License v3.0, with an additional term that keeps the credit below. It comes with no warranty.",
                        )))
                        .child(
                            div()
                                .px(px(10.))
                                .py(px(8.))
                                .rounded(px(6.))
                                .bg(Theme::editor_bg())
                                .text_size(ui_px(12.))
                                .text_color(Theme::text_muted())
                                .children(credit),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(14.))
                                .child(link("about-project", tr("Project Page")).on_click(|_, _, cx| {
                                    let _ = crate::links::open_url(cx, PROJECT_PAGE);
                                }))
                                .child(link("about-license", tr("License")).on_click(|_, _, cx| {
                                    let _ = crate::links::open_url(cx, LICENSE_PAGE);
                                }))
                                .child(link("about-notices", tr("Third-Party Notices")).on_click(|_, _, cx| {
                                    let _ = crate::links::open_url(cx, NOTICES_PAGE);
                                }))
                                .child(link("about-star", tr("Star on GitHub")).on_click(|_, _, cx| {
                                    let _ = crate::links::open_url(cx, super::support_ui::STAR_PAGE);
                                }))
                                .child(div().flex_1())
                                .child(button("about-close", tr("Close"), true).on_click(cx.listener(|this, _, _, cx| {
                                    this.about = false;
                                    cx.notify();
                                }))),
                        ),
                )
                .into_any_element(),
        )
    }
}
