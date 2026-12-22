//! Choosing a color theme: the grid of previews in Settings and the first-run setup, and
//! View › Switch Theme…, a list that applies a theme as the selection moves (Enter keeps it,
//! Esc goes back). The themes are data in the `themes` crate.

use super::Workspace;
use crate::theme::{mono_font, syntax_color, ui_px, Theme};
use gpui::prelude::*;
use gpui::{div, px, rgb, Context, KeyDownEvent, ScrollHandle, Window};
use i18n::{tr, trf};
use syntax::Highlight as H;

/// Preview cards in a row of the grid.
const COLS: usize = 3;
const CARD_W: f32 = 144.;
const GAP: f32 = 8.;
/// The grid with room for its scrollbar.
pub(super) const GRID_W: f32 = COLS as f32 * CARD_W + (COLS - 1) as f32 * GAP + 14.;

/// Every theme, the user's too.
fn all() -> Vec<&'static themes::Theme> {
    settings::user_themes::list();
    themes::all()
}

/// A row of the grid or of the list: a heading, or themes by their place in `themes::all`.
#[derive(Debug, PartialEq)]
enum Row {
    Heading(&'static str),
    Themes(Vec<usize>),
}

/// The themes `keep` accepts, the user's first, then dark and light ones, `cols` in a row, each
/// group under its heading.
fn rows(cols: usize, keep: impl Fn(&themes::Theme) -> bool) -> Vec<Row> {
    let mut out = Vec::new();
    let all = all();
    for (user, light, title) in [(true, None, i18n::mark("Your themes")), (false, Some(false), i18n::mark("Dark")), (false, Some(true), i18n::mark("Light"))] {
        let in_group = |t: &themes::Theme| settings::user_themes::is_user(t.id) == user && light.is_none_or(|l| t.light == l);
        let group: Vec<usize> = (0..all.len()).filter(|&i| in_group(all[i]) && keep(all[i])).collect();
        if !group.is_empty() {
            out.push(Row::Heading(title));
            out.extend(group.chunks(cols).map(|c| Row::Themes(c.to_vec())));
        }
    }
    out
}

/// Where an arrow key goes from theme `at`; None for other keys.
fn step(rows: &[Row], at: usize, key: &str) -> Option<usize> {
    let lines: Vec<&Vec<usize>> = rows.iter().filter_map(|r| if let Row::Themes(t) = r { Some(t) } else { None }).collect();
    let all: Vec<usize> = lines.iter().flat_map(|l| l.iter().copied()).collect();
    let (&first, &last) = (all.first()?, all.last()?);
    let Some(n) = all.iter().position(|&t| t == at) else {
        return matches!(key, "up" | "down" | "left" | "right" | "home" | "end").then_some(first);
    };
    let (line, col) = lines.iter().enumerate().find_map(|(l, r)| r.iter().position(|&t| t == at).map(|c| (l, c)))?;
    let in_line = |l: usize| lines[l][col.min(lines[l].len() - 1)];
    Some(match key {
        "left" => all[n.saturating_sub(1)],
        "right" => all[(n + 1).min(all.len() - 1)],
        "up" => in_line(line.saturating_sub(1)),
        "down" => in_line((line + 1).min(lines.len() - 1)),
        "home" => first,
        "end" => last,
        _ => return None,
    })
}

/// The theme an arrow key moves to in the grid.
pub(super) fn grid_step(at: &str, key: &str) -> Option<&'static str> {
    step(&rows(COLS, |_| true), themes::index_of(at), key).and_then(|i| all().get(i).map(|t| t.id))
}

/// Scrolls the grid to the theme `id`.
pub(super) fn grid_reveal(id: &str, scroll: &ScrollHandle) {
    reveal(&rows(COLS, |_| true), themes::index_of(id), scroll);
}

/// Scrolls the grid to the entry below the themes.
pub(super) fn grid_reveal_last(scroll: &ScrollHandle) {
    scroll.scroll_to_item(rows(COLS, |_| true).len());
}

fn reveal(rows: &[Row], theme: usize, scroll: &ScrollHandle) {
    let Some(at) = rows.iter().position(|r| matches!(r, Row::Themes(t) if t.contains(&theme))) else { return };
    // A group's first row comes with its heading.
    let from = if at > 0 && matches!(rows[at - 1], Row::Heading(_)) { at - 1 } else { at };
    scroll.scroll_to_item(at);
    if from < at && theme == first_shown(rows) {
        scroll.scroll_to_item(from);
    }
}

fn first_shown(rows: &[Row]) -> usize {
    rows.iter().find_map(|r| if let Row::Themes(t) = r { t.first().copied() } else { None }).unwrap_or(0)
}

/// A few lines of code beside a tool window, in the colors of theme `t`, `k` times the size of
/// a card's.
pub(super) fn preview(t: &themes::Theme, k: f32) -> gpui::Div {
    const CODE: [&[(&str, Option<H>)]; 5] = [
        &[("@cache", Some(H::Decorator))],
        &[("def ", Some(H::Keyword)), ("area", Some(H::Function)), ("(r):", None)],
        &[("  # circle", Some(H::Comment))],
        &[("  s = ", None), ("\"pi\"", Some(H::String))],
        &[("  return ", Some(H::Keyword)), ("3.14", Some(H::Number)), (" * r", None)],
    ];
    let bar = |w: f32, c: u32| div().h(px(3. * k)).w(px(w * k)).rounded(px(1.5 * k)).bg(rgb(c));
    let (u, h) = (&t.ui, &t.hues);
    let tree = div()
        .w(px(30. * k))
        .h_full()
        .flex_shrink_0()
        .bg(rgb(u.panel))
        .border_r_1()
        .border_color(rgb(u.divider))
        .pt(px(8. * k))
        .flex()
        .flex_col()
        .gap(px(3. * k))
        .child(div().px(px(5. * k)).py(px(2. * k)).child(bar(16., u.text_muted)))
        .child(div().px(px(5. * k)).py(px(2. * k)).bg(rgb(u.selection_row)).child(bar(19., u.text)))
        .child(div().px(px(5. * k)).py(px(2. * k)).child(bar(13., h.green)))
        .child(div().px(px(5. * k)).py(px(2. * k)).child(bar(17., h.blue)))
        .child(div().px(px(5. * k)).py(px(2. * k)).child(bar(11., u.text_muted)));
    let code = div().flex_1().min_w_0().h_full().bg(rgb(u.editor_bg)).pt(px(5. * k)).overflow_hidden().children(CODE.iter().enumerate().map(|(i, line)| {
        div()
            .flex()
            .h(px(12. * k))
            .pl(px(6. * k))
            .when(i == 3, |d| d.bg(rgb(u.current_line)))
            .whitespace_nowrap()
            .children(line.iter().map(|&(text, kind)| div().text_color(rgb(kind.map_or(u.text, |k| syntax_color(&t.syntax, k)))).child(text)))
    }));
    div().h(px(70. * k)).w_full().flex().overflow_hidden().font_family(mono_font()).text_size(px(9. * k)).line_height(px(12. * k)).child(tree).child(code)
}

/// The grid of every theme's preview in a box `height` high; `current` is marked, and a click
/// calls `pick`. `focused`: the keyboard is on it. `last` goes below the themes.
pub(super) fn theme_grid(
    current: &str,
    focused: bool,
    height: gpui::Length,
    (scroll, bar): (&ScrollHandle, &crate::scrollbar::BarState),
    pick: fn(&mut Workspace, &'static str, &mut Window, &mut Context<Workspace>),
    last: Option<gpui::AnyElement>,
    cx: &mut Context<Workspace>,
) -> gpui::Div {
    let current = themes::index_of(current);
    let all = all();
    let card = |i: usize, cx: &mut Context<Workspace>| {
        let t = all[i];
        let own = settings::user_themes::is_user(t.id);
        let on = i == current;
        div()
            .id(("theme-card", i))
            .relative()
            .w(px(CARD_W))
            .flex_shrink_0()
            .rounded(px(7.))
            .border_1()
            .border_color(if on { Theme::accent() } else { Theme::divider() })
            .cursor_pointer()
            .overflow_hidden()
            .bg(Theme::panel_alt())
            .when(!on, |d| d.hover(|s| s.border_color(Theme::text_dim())))
            .child(preview(t, 1.))
            .child(
                div()
                    .px(px(7.))
                    .h(ui_px(22.))
                    .flex()
                    .items_center()
                    .border_t_1()
                    .border_color(Theme::divider())
                    .when(on, |d| d.bg(Theme::selection_row()))
                    .text_size(ui_px(11.5))
                    .text_color(if on { Theme::text() } else { Theme::text_muted() })
                    .child(div().flex_1().min_w_0().truncate().child(t.name))
                    .when(own, |d| {
                        d.child(
                            div()
                                .id(("theme-change", i))
                                .p(px(2.))
                                .rounded(px(4.))
                                .hover(|s| s.bg(Theme::hover_row()))
                                .tooltip(|_, cx| cx.new(|_| super::Tip(tr("Change or delete this theme").into())).into())
                                .child(crate::icons::ui_icon("pencil", 12., Theme::text_muted()))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_picture_theme(Some(t.id), window, cx);
                                })),
                        )
                    }),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                pick(this, t.id, window, cx);
                cx.notify();
            }))
            // The mark is drawn over the preview, which paints up to the card's edge.
            .when(on, |d| d.child(div().absolute().inset_0().rounded(px(6.)).border(px(if focused { 2. } else { 1. })).border_color(Theme::focus_ring())))
    };
    let list = rows(COLS, |_| true).into_iter().map(|r| match r {
        Row::Heading(title) => heading(title),
        Row::Themes(line) => div().flex().flex_shrink_0().gap(px(GAP)).pb(px(GAP)).children(line.into_iter().map(|i| card(i, cx)).collect::<Vec<_>>()),
    });
    let list = list.collect::<Vec<_>>();
    div()
        .relative()
        .w(px(GRID_W))
        .max_w_full()
        .h(height)
        // The wheel over the grid scrolls the grid, not also the dialog around it.
        .occlude()
        .child(div().id("theme-grid").size_full().overflow_y_scroll().track_scroll(scroll).flex().flex_col().children(list).children(last))
        .child(crate::scrollbar::scrollbar(crate::scrollbar::Source::Handle(scroll.clone()), bar.clone()))
}

fn heading(title: &'static str) -> gpui::Div {
    div().flex_shrink_0().h(ui_px(20.)).flex().items_center().text_size(ui_px(11.)).text_color(Theme::text_muted()).child(tr(title))
}

/// View › Switch Theme… while it is open.
pub(super) struct ThemeSwitch {
    query: String,
    /// The theme to go back to.
    before: String,
    scroll: ScrollHandle,
    bar: crate::scrollbar::BarState,
}

impl ThemeSwitch {
    fn rows(&self) -> Vec<Row> {
        let q = self.query.trim().to_lowercase();
        rows(1, |t| q.split_whitespace().all(|w| t.name.to_lowercase().contains(w)))
    }
}

/// Shows the theme `id`, without saving it.
fn show(id: &str, window: &mut Window) {
    settings::apply(&settings::Settings { theme: id.to_string(), ..settings::current() });
    window.refresh();
}

impl Workspace {
    pub(super) fn open_theme_switch(&mut self, cx: &mut Context<Self>) {
        self.popup = None;
        let s = ThemeSwitch { query: String::new(), before: settings::current().theme, scroll: ScrollHandle::new(), bar: Default::default() };
        reveal(&s.rows(), themes::index_of(&s.before), &s.scroll);
        self.theme_switch = Some(s);
        cx.notify();
    }

    /// Closes the list; `keep` saves the theme shown, otherwise the one before comes back.
    pub(super) fn close_theme_switch(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.theme_switch.take() else { return };
        if keep {
            self.status = match settings::save(&settings::current()) {
                Ok(()) => trf("Theme: {name}", &[("name", themes::active().name)]),
                Err(e) => trf("Cannot save settings: {err}", &[("err", &e.to_string())]),
            };
        } else {
            show(&s.before, window);
        }
        self.focus_editor(window, cx);
        cx.notify();
    }

    pub(super) fn theme_switch_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = self.theme_switch.as_mut() else { return };
        let k = &e.keystroke;
        match k.key.as_str() {
            "escape" => return self.close_theme_switch(false, window, cx),
            "enter" => return self.close_theme_switch(true, window, cx),
            "backspace" => {
                s.query.pop();
            }
            key => {
                let rows = s.rows();
                let now = themes::index_of(themes::active().id);
                let all = all();
                if let Some(to) = step(&rows, now, key).filter(|_| !matches!(key, "left" | "right")) {
                    show(all[to].id, window);
                    reveal(&rows, to, &s.scroll);
                } else if let Some(t) = crate::keys::typed_text(k).filter(|_| !k.modifiers.control && !k.modifiers.alt) {
                    s.query.push_str(t);
                    // The theme in use stays while it matches, else the first match shows.
                    let rows = s.rows();
                    let shown = rows.iter().any(|r| matches!(r, Row::Themes(t) if t.contains(&now)));
                    if !shown && !rows.is_empty() {
                        show(all[first_shown(&rows)].id, window);
                    }
                    reveal(&rows, themes::index_of(themes::active().id), &s.scroll);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn render_theme_switch(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let s = self.theme_switch.as_ref()?;
        let now = themes::index_of(themes::active().id);
        let all = all();
        let rows = s.rows();
        let row = |i: usize, cx: &mut Context<Self>| {
            let t = all[i];
            let dots = [t.syntax.keyword, t.syntax.function, t.syntax.string, t.syntax.number];
            div().flex_shrink_0().px(px(6.)).child(
                div()
                    .id(("theme-row", i))
                    .h(ui_px(28.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .when(i == now, |d| d.bg(Theme::selection_row()))
                    .when(i != now, |d| d.hover(|s| s.bg(Theme::hover_row())))
                    .child(
                        div()
                            .h(px(16.))
                            .px(px(5.))
                            .flex()
                            .items_center()
                            .gap(px(3.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(Theme::divider())
                            .bg(rgb(t.ui.editor_bg))
                            .children(dots.map(|c| div().size(px(6.)).rounded_full().bg(rgb(c)))),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(t.name))
                    .when(t.id == s.before, |d| d.child(crate::icons::ui_icon("check", 13., Theme::text_muted())))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        show(t.id, window);
                        this.close_theme_switch(true, window, cx);
                    })),
            )
        };
        let empty = rows.is_empty();
        let list: Vec<gpui::Div> = rows
            .into_iter()
            .flat_map(|r| match r {
                Row::Heading(title) => vec![heading(title).px(px(14.))],
                Row::Themes(line) => line.into_iter().map(|i| row(i, cx)).collect(),
            })
            .collect();
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(60.))
                .occlude()
                .child(
                    div()
                        .id("theme-switch")
                        .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_theme_switch(false, window, cx)))
                        .w(ui_px(320.))
                        .max_h(gpui::relative(0.8))
                        .flex()
                        .flex_col()
                        .bg(Theme::panel())
                        .border_1()
                        .border_color(Theme::divider())
                        .rounded(px(10.))
                        .map(crate::ui_kit::floating)
                        .overflow_hidden()
                        .text_size(ui_px(13.))
                        .text_color(Theme::text())
                        .child(div().px(px(14.)).pt(px(10.)).pb(px(6.)).flex().items_center().map(|d| {
                            if s.query.is_empty() {
                                d.child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Switch Theme")))
                                    .child(div().flex_1())
                                    .child(div().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(tr("Type to search")))
                            } else {
                                d.child(s.query.clone()).child(div().w(px(1.5)).h(ui_px(15.)).bg(Theme::caret()))
                            }
                        }))
                        .when(empty, |d| d.child(div().px(px(14.)).pb(px(10.)).text_color(Theme::text_muted()).child(tr("Nothing found"))))
                        .child(
                            div()
                                .relative()
                                .flex()
                                .flex_col()
                                .min_h_0()
                                .child(div().id("theme-list").min_h_0().overflow_y_scroll().track_scroll(&s.scroll).pb(px(6.)).flex().flex_col().children(list))
                                .child(crate::scrollbar::scrollbar(crate::scrollbar::Source::Handle(s.scroll.clone()), s.bar.clone())),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use themes::THEMES;

    #[test]
    fn every_theme_once_dark_before_light() {
        let mut seen: Vec<usize> = Vec::new();
        for r in rows(COLS, |_| true) {
            if let Row::Themes(t) = r {
                assert!(t.len() <= COLS && !t.is_empty());
                seen.extend(t);
            }
        }
        assert_eq!(seen.len(), THEMES.len());
        assert!(seen.windows(2).all(|w| THEMES[w[0]].light <= THEMES[w[1]].light));
        assert!(rows(COLS, |_| false).is_empty());
    }

    #[test]
    fn arrows_move_through_rows_of_uneven_length() {
        let r = [Row::Heading("a"), Row::Themes(vec![0, 1, 2]), Row::Themes(vec![3]), Row::Heading("b"), Row::Themes(vec![4, 5])];
        assert_eq!(step(&r, 2, "right"), Some(3));
        assert_eq!(step(&r, 0, "left"), Some(0));
        assert_eq!(step(&r, 2, "down"), Some(3), "a shorter row: its last theme");
        assert_eq!(step(&r, 3, "down"), Some(4));
        assert_eq!(step(&r, 5, "down"), Some(5));
        assert_eq!(step(&r, 1, "up"), Some(1));
        assert_eq!(step(&r, 5, "home"), Some(0));
        assert_eq!(step(&r, 0, "end"), Some(5));
        assert_eq!(step(&r, 0, "a"), None);
        // The theme in use is filtered out: an arrow goes to the first one shown.
        assert_eq!(step(&r, 9, "down"), Some(0));
        assert_eq!(step(&[], 0, "down"), None);
    }
}
