//! The card of a tour's step: its text and the way back and forth, or its fields while it is
//! written. It draws; what is done is in `tours_ui.rs`.

use super::{Draft, TourCmd};
use crate::editor::Editor;
use crate::markdown_view::{OnLink, Prepared};
use crate::theme::{mono_font, ui_font, ui_px, Theme};
use crate::ui_kit::{self, OneLine};
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, MouseButton, Render, ScrollHandle, Window};
use i18n::{tr, trf};
use std::path::Path;
use std::rc::Rc;
use tours::Step;

/// What the card shows of a step.
pub(super) struct Shown {
    pub tour: String,
    pub step: usize,
    pub steps: usize,
    title: String,
    text: Prepared,
    commands: Vec<String>,
    /// Something to know about its place: it is gone, or not in the project.
    pub note: Option<String>,
    /// It has a line in the shown file that can be set anew.
    pub lost: bool,
    /// The tour that comes after the last step.
    pub next_tour: Option<String>,
}

impl Shown {
    pub fn new(step: &Step, tour: &tours::Tour, at: usize, root: &Path) -> Self {
        Shown {
            tour: tour.title.clone(),
            step: at,
            steps: tour.steps.len(),
            title: step.title.clone(),
            text: Prepared::new(&tours::markdown(&step.text), root),
            commands: step.commands.clone(),
            note: None,
            lost: false,
            next_tour: tour.next.clone(),
        }
    }
}

pub(super) struct TourCard {
    pub focus: FocusHandle,
    pub shown: Option<Shown>,
    pub draft: Option<Draft>,
    scroll: ScrollHandle,
}

impl EventEmitter<TourCmd> for TourCard {}

impl TourCard {
    pub fn new(cx: &mut Context<Self>) -> Self {
        TourCard { focus: cx.focus_handle(), shown: None, draft: None, scroll: ScrollHandle::new() }
    }

    pub fn show(&mut self, shown: Shown, cx: &mut Context<Self>) {
        self.shown = Some(shown);
        self.draft = None;
        self.scroll.set_offset(Default::default());
        cx.notify();
    }

    fn tool(&self, id: &'static str, icon: &'static str, tip: &'static str, cmd: TourCmd, cx: &mut Context<Self>) -> AnyElement {
        ui_kit::view_button(id, icon, tip, false).on_click(cx.listener(move |_, _, _, cx| cx.emit(cmd.clone()))).into_any_element()
    }

    fn render_step(&self, s: &Shown, cx: &mut Context<Self>) -> AnyElement {
        let me = cx.entity().downgrade();
        let on_link: OnLink = Rc::new(move |url, cx| {
            let url = url.to_string();
            let _ = me.update(cx, |_, cx| cx.emit(TourCmd::Link(url)));
        });
        let last = s.step + 1 >= s.steps;
        let next = match (last, &s.next_tour) {
            (false, _) => tr("Next"),
            (true, Some(_)) => tr("Next Tour"),
            (true, None) => tr("Finish"),
        };
        let small = |id: &'static str, label: &'static str, on: bool, primary: bool| ui_kit::button(id, label, on, primary).h(ui_px(24.)).text_size(ui_px(12.));
        let has_text = !s.text.blocks().is_empty();
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(ui_px(32.))
                    .flex_none()
                    .pl(px(12.))
                    .pr(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .one_line()
                            .text_size(ui_px(13.))
                            .when(!s.title.is_empty(), |d| d.font_weight(FontWeight::SEMIBOLD).text_color(Theme::text()).child(s.title.clone()))
                            .when(s.title.is_empty(), |d| d.text_color(Theme::text_muted()).child(s.tour.clone())),
                    )
                    .child(self.tool("tour-edit", "pencil", tr("Edit the Step"), TourCmd::Edit, cx))
                    .child(self.tool("tour-add", "plus", tr("Add a Step at the Caret"), TourCmd::Add, cx))
                    .child(self.tool("tour-close", "x", tr("End the Tour (Esc)"), TourCmd::End, cx)),
            )
            .children(s.note.clone().map(|n| {
                div()
                    .flex_none()
                    .px(px(12.))
                    .pb(px(6.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .text_size(ui_px(12.))
                    .text_color(Theme::warning())
                    .child(n)
                    .when(s.lost, |d| d.child(small("tour-here", tr("Put It at the Caret"), true, false).on_click(cx.listener(|_, _, _, cx| cx.emit(TourCmd::PutHere)))))
            }))
            .when(has_text || !s.commands.is_empty(), |d| {
                d.child(
                    div()
                        .id("tour-text")
                        .max_h(ui_px(230.))
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .px(px(12.))
                        .pb(px(8.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .when(has_text, |d| d.child(s.text.render(on_link)))
                        .when(!s.commands.is_empty(), |d| {
                            d.child(
                                div()
                                    .text_size(ui_px(12.))
                                    .text_color(Theme::text_dim())
                                    .child(tr("The step has commands. They are not run:"))
                                    .children(s.commands.iter().map(|c| div().font_family(mono_font()).text_color(Theme::text_muted()).child(c.clone()))),
                            )
                        }),
                )
            })
            .child(
                div()
                    .h(ui_px(38.))
                    .flex_none()
                    .px(px(12.))
                    .border_t_1()
                    .border_color(Theme::divider())
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().one_line().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(trf(
                        "{i} of {n}  ·  {tour}",
                        &[("i", &(s.step + 1).to_string()), ("n", &s.steps.to_string()), ("tour", &s.tour)],
                    )))
                    .child(small("tour-back", tr("Back"), s.step > 0, false).when(s.step > 0, |d| d.on_click(cx.listener(|_, _, _, cx| cx.emit(TourCmd::Back)))))
                    .child(small("tour-next", next, true, true).on_click(cx.listener(|_, _, _, cx| cx.emit(TourCmd::Next)))),
            )
            .into_any_element()
    }

    fn render_draft(&self, d: &Draft, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let on = |e: &Entity<Editor>| e.read(cx).focus_handle(cx).is_focused(window);
        let small = |id: &'static str, label: &'static str, primary: bool| ui_kit::button(id, label, true, primary).h(ui_px(24.)).text_size(ui_px(12.));
        let field = |e: &Entity<Editor>, hint: &'static str| ui_kit::editor_field(e, hint, on(e), false, 28., cx).w_full();
        let fields = div()
            .p(px(10.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .children(d.tour.as_ref().map(|t| field(t, tr("Name of the tour"))))
            .child(field(&d.title, tr("Title of the step (optional)")))
            .child(ui_kit::text_area(&d.text, tr("What is there to see (Markdown)"), on(&d.text), cx).w_full().h(ui_px(120.)));
        fields
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().one_line().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(d.place.clone()))
                    .when(d.old, |x| {
                        x.child(small("tour-delete", tr("Delete Step"), false).on_click(cx.listener(|_, _, _, cx| cx.emit(TourCmd::Delete))))
                            .child(small("tour-move", tr("Put It at the Caret"), false).on_click(cx.listener(|_, _, _, cx| cx.emit(TourCmd::PutHere))))
                    })
                    .child(small("tour-cancel", tr("Cancel"), false).on_click(cx.listener(|_, _, _, cx| cx.emit(TourCmd::Cancel))))
                    .child(
                        small("tour-save", tr("Save"), true)
                            .tooltip(|_, cx| cx.new(|_| crate::workspace::Tip("Ctrl+Enter".into())).into())
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(TourCmd::Save))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for TourCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match (&self.draft, &self.shown) {
            (Some(d), _) => self.render_draft(d, window, cx),
            (None, Some(s)) => self.render_step(s, cx),
            (None, None) => div().into_any_element(),
        };
        div()
            .id("tour-card")
            .track_focus(&self.focus)
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, _| if this.draft.is_none() { w.focus(&this.focus) }))
            .w_full()
            // The editor around it writes in the code's font.
            .font_family(ui_font())
            .rounded(px(8.))
            .border_1()
            .border_color(Theme::divider())
            .bg(Theme::panel())
            .shadow_md()
            .overflow_hidden()
            .child(body)
    }
}
