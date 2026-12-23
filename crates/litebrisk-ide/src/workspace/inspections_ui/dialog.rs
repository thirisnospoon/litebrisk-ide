//! Settings › Editor › Inspections: every inspection with a checkbox and a level, and a
//! field that filters them. Opened from its row in Settings, so that Settings itself does not
//! have to build the list. Only what differs from the defaults is saved.

use super::super::git_merge_ui::{button, dialog_frame};
use super::super::Workspace;
use super::title;
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit::{self, OneLine as _};
use gpui::prelude::*;
use gpui::{div, px, uniform_list, AnyElement, Context, Entity, FocusHandle, Focusable, KeyDownEvent, ScrollStrategy, UniformListScrollHandle, Window};
use i18n::{mark, tr, trf};
use lint::rules::{inspection, Tool, INSPECTIONS};
use lint::Severity;
use settings::InspectionLevel;
use std::collections::BTreeMap;
use std::ops::Range;

const ROW_H: f32 = 28.;
const LEVELS: [(InspectionLevel, &str); 3] =
    [(InspectionLevel::Weak, mark("Weak")), (InspectionLevel::Warning, mark("Warning")), (InspectionLevel::Error, mark("Error"))];

pub(super) struct Dialog {
    filter: Entity<Editor>,
    list: FocusHandle,
    levels: BTreeMap<String, InspectionLevel>,
    /// The codes shown, and the filter they were chosen by.
    rows: Vec<String>,
    query: String,
    selected: usize,
    scroll: UniformListScrollHandle,
}

/// The level an inspection has when nothing was changed. The one of a rule that is only in
/// the list because of a change is ruff's or ty's own.
fn default_level(code: &str) -> InspectionLevel {
    match inspection(code).map(|i| i.level) {
        Some(None) => InspectionLevel::Off,
        Some(Some(Severity::Error)) => InspectionLevel::Error,
        Some(Some(Severity::Weak)) => InspectionLevel::Weak,
        _ => InspectionLevel::Warning,
    }
}

/// `F841`: a rule of ruff that is not in the list can be added by its code.
fn is_ruff_code(q: &str) -> bool {
    let digits = q.trim_start_matches(|c: char| c.is_ascii_uppercase());
    (1..=4).contains(&(q.len() - digits.len())) && (3..=4).contains(&digits.len()) && digits.chars().all(|c| c.is_ascii_digit())
}

/// The codes that match `query`: the known ones, and those that were changed.
fn rows(levels: &BTreeMap<String, InspectionLevel>, query: &str) -> Vec<String> {
    let q = query.trim().to_lowercase();
    let more = levels.keys().filter(|c| inspection(c).is_none()).cloned();
    let all = INSPECTIONS.iter().map(|i| i.code.to_string()).chain(more);
    let mut out: Vec<String> = all.filter(|c| q.split_whitespace().all(|w| c.to_lowercase().contains(w) || title(c).to_lowercase().contains(w))).collect();
    out.sort_by_cached_key(|c| title(c).to_lowercase().trim_start_matches(|c: char| !c.is_alphanumeric()).to_string());
    let code = query.trim().to_uppercase();
    if is_ruff_code(&code) && !out.contains(&code) {
        out.push(code);
    }
    out
}

impl Dialog {
    fn level(&self, code: &str) -> InspectionLevel {
        self.levels.get(code).copied().unwrap_or_else(|| default_level(code))
    }

    /// Keeps a difference from the default only.
    fn set(&mut self, code: &str, level: InspectionLevel) {
        // The own level of a rule that is not in the list is not known here.
        if level == default_level(code) && inspection(code).is_some() {
            self.levels.remove(code);
        } else {
            self.levels.insert(code.to_string(), level);
        }
    }

    fn toggle(&mut self, code: &str) {
        match self.level(code) {
            InspectionLevel::Off if inspection(code).is_none() => {
                self.levels.remove(code);
            }
            InspectionLevel::Off if default_level(code) == InspectionLevel::Off => self.set(code, InspectionLevel::Weak),
            InspectionLevel::Off => self.set(code, default_level(code)),
            _ => self.set(code, InspectionLevel::Off),
        }
    }
}

impl Workspace {
    pub(in super::super) fn open_inspections(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let filter = cx.new(|cx| {
            let mut e = Editor::scratch("", cx);
            e.buffer.auto_pairs = false;
            e.is_field = true;
            e
        });
        cx.observe(&filter, |this, e, cx| {
            let q = e.read(cx).text_string();
            if let Some(d) = this.inspections.dialog.as_mut().filter(|d| d.query != q) {
                d.rows = rows(&d.levels, &q);
                d.query = q;
                d.selected = 0;
                d.scroll.scroll_to_item(0, ScrollStrategy::Top);
            }
            cx.notify();
        })
        .detach();
        window.focus(&filter.read(cx).focus_handle(cx));
        let levels = settings::current().inspections;
        let rows = rows(&levels, "");
        self.inspections.dialog = Some(Dialog { filter, list: cx.focus_handle(), levels, rows, query: String::new(), selected: 0, scroll: Default::default() });
        cx.notify();
    }

    pub(in super::super) fn inspections_field(&self) -> Option<Entity<Editor>> {
        self.inspections.dialog.as_ref().map(|d| d.filter.clone())
    }

    pub(in super::super) fn close_inspections(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.inspections.dialog.take() else { return };
        if save {
            self.set_inspections(d.levels, window, cx);
        }
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// The Settings row: how many differ from the defaults.
    pub(in super::super) fn inspections_summary(&self) -> String {
        match settings::current().inspections.len() {
            0 => tr("Default levels").into(),
            1 => tr("1 changed").into(),
            n => trf("{n} changed", &[("n", &n.to_string())]),
        }
    }

    pub(in super::super) fn inspections_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.inspections.dialog.as_mut() else { return false };
        let field = d.filter.read(cx).focus_handle(cx);
        let in_list = d.list.is_focused(window);
        let code = d.rows.get(d.selected).cloned();
        let step = |d: &mut Dialog, by: isize| {
            d.selected = d.selected.saturating_add_signed(by).min(d.rows.len().saturating_sub(1));
            d.scroll.scroll_to_item(d.selected, ScrollStrategy::Center);
        };
        match e.keystroke.key.as_str() {
            "escape" => self.close_inspections(false, window, cx),
            "enter" => self.close_inspections(true, window, cx),
            "tab" if !e.keystroke.modifiers.control && !e.keystroke.modifiers.alt => window.focus(if in_list { &field } else { &d.list }),
            "up" => step(d, -1),
            "down" => step(d, 1),
            "pageup" => step(d, -10),
            "pagedown" => step(d, 10),
            "space" if in_list => {
                if let Some(c) = code {
                    d.toggle(&c);
                }
            }
            k @ ("left" | "right") if in_list => {
                if let Some(c) = code {
                    let at = LEVELS.iter().position(|(l, _)| *l == d.level(&c));
                    let to = match at {
                        Some(i) if k == "left" => i.saturating_sub(1),
                        Some(i) => (i + 1).min(LEVELS.len() - 1),
                        None => 0,
                    };
                    d.set(&c, LEVELS[to].0);
                }
            }
            _ if field.is_focused(window) => return false,
            _ => {}
        }
        cx.notify();
        true
    }

    /// A click in the row `i`.
    fn edit_inspections(&mut self, i: usize, edit: impl FnOnce(&mut Dialog), cx: &mut Context<Self>) {
        if let Some(d) = self.inspections.dialog.as_mut() {
            d.selected = i;
            edit(d);
        }
        cx.notify();
    }

    fn inspection_rows(&self, range: Range<usize>, focused: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(d) = &self.inspections.dialog else { return Vec::new() };
        let mut out = Vec::new();
        for i in range {
            let Some(code) = d.rows.get(i) else { continue };
            let level = d.level(code);
            let on = level != InspectionLevel::Off;
            // Another level than the default's, or off.
            let changed = d.levels.contains_key(code);
            let tool = match inspection(code).map(|i| i.tool) {
                Some(Tool::Own) => "Litebrisk",
                Some(Tool::Ty) => "ty",
                Some(Tool::Ruff) => "ruff",
                None if lint::is_ty_code(code) => "ty",
                None => "ruff",
            };
            let name = title(code);
            let mut levels = Vec::new();
            for (at, (l, label)) in LEVELS.iter().enumerate() {
                let chosen = code.clone();
                let chip = div()
                    .id(("insp-level", i * LEVELS.len() + at))
                    .px(px(7.))
                    .h(ui_px(20.))
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .text_size(ui_px(12.))
                    .text_color(if level == *l { Theme::text() } else { Theme::text_dim() })
                    .when(level == *l, |x| x.bg(Theme::divider()))
                    .when(level != *l, |x| x.hover(|s| s.bg(Theme::hover_row())))
                    .child(tr(label))
                    .on_click(cx.listener(move |this, _, _, cx| this.edit_inspections(i, |d| d.set(&chosen, *l), cx)));
                levels.push(chip);
            }
            let clicked = code.clone();
            let toggle = cx.listener(move |this, _, _, cx| this.edit_inspections(i, |d| d.toggle(&clicked), cx));
            out.push(
                div()
                    .id(("insp-row", i))
                    .w_full()
                    .h(ui_px(ROW_H))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(i == d.selected && focused, |x| x.bg(Theme::selection_row()))
                    .child(ui_kit::checkbox(("insp-on", i), on, false, "", "").flex_shrink_0().on_click(toggle))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .one_line()
                            .text_color(if on { Theme::text() } else { Theme::text_dim() })
                            .when(changed, |x| x.font_weight(gpui::FontWeight::SEMIBOLD))
                            .child(name.clone()),
                    )
                    .child(div().flex_shrink_0().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(if name == *code { tool.to_string() } else { format!("{tool} · {code}") }))
                    .child(div().flex_shrink_0().flex().children(levels))
                    .into_any_element(),
            );
        }
        out
    }

    /// The page itself: the filter, the list and what the levels mean.
    fn inspections_page(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.inspections.dialog.as_ref()?;
        let focused = d.filter.read(cx).focus_handle(cx).is_focused(window);
        let in_list = d.list.is_focused(window);
        let field = ui_kit::editor_field(&d.filter, tr("Search by name or code"), focused, false, ui_kit::CONTROL_H, cx);
        let list = match d.rows.is_empty() {
            true => ui_kit::empty_state("search", tr("Nothing found")).into_any_element(),
            false => uniform_list("insp-list", d.rows.len(), cx.processor(move |this, range: Range<usize>, _, cx| this.inspection_rows(range, in_list, cx)))
                .size_full()
                .track_scroll(d.scroll.clone())
                .into_any_element(),
        };
        let hint = |t: &'static str| div().pt(px(6.)).text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(t);
        let page = div()
            .flex()
            .flex_col()
            .min_h_0()
            .child(field)
            .child(div().mt(px(8.)).h(ui_px(380.)).min_h(px(80.)).flex_shrink().track_focus(&d.list).border_1().border_color(Theme::divider()).rounded(px(6.)).overflow_hidden().child(list))
            .child(hint(tr("The rules of ruff and ty in this list run in projects that have no configuration for that tool; in others the project says which ones run.")))
            .child(hint(tr("Weak warnings do not count as warnings and never stop a commit.")));
        Some(page.into_any_element())
    }

    pub(in super::super) fn render_inspections(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let page = self.inspections_page(window, cx)?;
        let changed = self.inspections.dialog.as_ref().is_some_and(|d| !d.levels.is_empty());
        let body = dialog_frame("inspections", 760., tr("Editor › Inspections"))
            .child(page)
            .child(
                div()
                    .pt(px(14.))
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .when(changed, |x| {
                        x.child(button("insp-reset", tr("Restore Defaults"), false).on_click(cx.listener(|this, _, _, cx| {
                            if let Some(d) = this.inspections.dialog.as_mut() {
                                d.levels.clear();
                                d.rows = rows(&d.levels, &d.query);
                            }
                            cx.notify();
                        })))
                    })
                    .child(div().flex_1())
                    .child(button("insp-cancel", tr("Cancel"), false).on_click(cx.listener(|this, _, window, cx| this.close_inspections(false, window, cx))))
                    .child(button("insp-save", tr("Save"), true).on_click(cx.listener(|this, _, window, cx| this.close_inspections(true, window, cx)))),
            );
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(24.)).occlude().child(body).into_any_element())
    }

    /// For the smoke: the rows shown and a click on one's checkbox.
    #[cfg(feature = "smoke")]
    pub(in super::super) fn inspections_shown(&self) -> Vec<String> {
        self.inspections.dialog.as_ref().map(|d| d.rows.clone()).unwrap_or_default()
    }

    #[cfg(feature = "smoke")]
    pub(in super::super) fn toggle_shown_inspection(&mut self, code: &str) {
        if let Some(d) = self.inspections.dialog.as_mut() {
            d.toggle(code);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter() {
        let none = BTreeMap::new();
        assert_eq!(rows(&none, "").len(), INSPECTIONS.len());
        assert_eq!(rows(&none, " e711 "), ["E711"]);
        assert_eq!(rows(&none, "none-result"), ["none-result"]);
        assert_eq!(rows(&none, "f841"), ["F841"]);
        assert!(rows(&none, "zzz").is_empty() && rows(&none, "f8").is_empty());
        let changed = [("F401".to_string(), InspectionLevel::Off)].into();
        assert_eq!(rows(&changed, "f401"), ["F401"]);
    }

    #[test]
    fn codes_of_ruff() {
        assert!(["F841", "E711", "PLR0913", "S101", "ASYNC100"].map(is_ruff_code) == [true, true, true, true, false]);
        assert!(!["", "F", "841", "F8", "f841", "F84100", "none-result"].into_iter().any(is_ruff_code));
    }
}
