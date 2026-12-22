//! "What was I doing here?": after a break of some hours, a card on the empty editor area
//! with the files edited last, uncommitted changes, a Git operation left half-way, failed
//! tests and the user's own TODOs, each a click away. Gathered in the background from what the
//! IDE keeps already (`crate::last_session`); a file opened covers it, and it stays closed once
//! closed.

use super::{BottomTool, LeftTool, Workspace};
use crate::last_session::{summary, Session, Summary};
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, Context, Window};
use i18n::{tr, trf};
use std::time::Duration;

/// The start of the window comes first.
const DELAY: Duration = Duration::from_millis(1500);
/// Files kept for a project without Local History of them.
const KEEP: usize = 5;

#[derive(Default)]
pub(super) struct WelcomeBack {
    card: Option<Summary>,
    /// The last session was read: from now on it can be written over.
    read: bool,
}

fn wanted() -> bool {
    #[cfg(feature = "smoke")]
    let asked = std::env::var_os("LITEBRISK_IDE_SMOKE_WELCOMEBACK").is_some();
    #[cfg(not(feature = "smoke"))]
    let asked = false;
    settings::current().welcome_back && (asked || !crate::smoke::active())
}

impl Workspace {
    pub(super) fn welcome_back_on_start(&mut self, cx: &mut Context<Self>) {
        if !wanted() {
            return;
        }
        let root = self.root.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let last = bg.spawn({
                let root = root.clone();
                async move { Session::load(&root) }
            });
            let last = last.await;
            let _ = this.update(cx, |this, _| this.welcome_back.read = true);
            let Some(last) = last.filter(|l| l.after_break(update::now())) else { return };
            bg.timer(DELAY).await;
            let s = bg.spawn(async move { summary(&root, &last) }).await;
            let _ = this.update(cx, |this, cx| {
                if !s.is_empty() {
                    this.welcome_back.card = Some(s);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The window lost the focus or closes: this is when the work here stopped, for now.
    pub(super) fn remember_session(&self) {
        if !self.welcome_back.read || !wanted() {
            return;
        }
        let mut files: Vec<_> = self.recent.iter().take(KEEP).cloned().collect();
        if files.is_empty() {
            // Nothing opened this time: what was open before still tells more.
            files = Session::load(&self.root).map(|s| s.files).unwrap_or_default();
        }
        // At once: the window may be closing. A tiny file, and only a hint if it is lost.
        if let Err(e) = (Session { at: update::now(), files }).save(&self.root) {
            eprintln!("last session not saved: {e}");
        }
    }

    pub(super) fn close_welcome_back(&mut self, for_good: bool, cx: &mut Context<Self>) {
        self.welcome_back.card = None;
        if for_good {
            let mut s = settings::current();
            s.welcome_back = false;
            settings::apply(&s);
            self.status = match settings::save(&s) {
                Ok(()) => tr("Not shown again: Settings › Tools › Projects brings it back").into(),
                Err(e) => trf("Cannot save the settings: {error}", &[("error", &e.to_string())]),
            };
        }
        cx.notify();
    }

    pub(super) fn render_welcome_back(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let s = self.welcome_back.card.as_ref()?;
        let heading = |t: &'static str| div().pt(px(6.)).text_size(ui_px(12.)).text_color(Theme::text_dim()).child(t);
        let row = |id: (&'static str, usize), icon: &'static str, text: String, detail: String| {
            div()
                .id(id)
                .h(ui_px(24.))
                .px(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|s| s.bg(Theme::hover_row()))
                .child(crate::icons::ui_icon(icon, 14., Theme::text_muted()))
                .child(div().flex_1().min_w_0().one_line().text_color(Theme::text()).child(text))
                .child(div().w(gpui::relative(0.38)).flex_shrink_0().one_line().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(detail))
        };
        let rel = |p: &std::path::Path| p.strip_prefix(&self.root).unwrap_or(p).to_string_lossy().replace('\\', "/");
        let split = |p: &std::path::Path| {
            let rel = rel(p);
            let (dir, name) = rel.rsplit_once('/').unwrap_or(("", &rel));
            (name.to_string(), dir.to_string())
        };

        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        if let Some(op) = s.operation {
            let text = trf("A {operation} is not finished", &[("operation", op)]);
            rows.push(row(("back-op", 0), "git-branch", text, tr("open the Commit window").into()).on_click(cx.listener(|this, _, w, cx| this.show_commit(w, cx))).into_any_element());
        }
        if s.changes > 0 {
            let text = if s.changes == 1 { tr("1 uncommitted change").to_string() } else { trf("{n} uncommitted changes", &[("n", &s.changes.to_string())]) };
            let on = s.branch.as_ref().map(|b| trf("on {branch}", &[("branch", b)])).unwrap_or_default();
            rows.push(row(("back-changes", 0), "diff", text, on).on_click(cx.listener(|this, _, w, cx| this.show_commit(w, cx))).into_any_element());
        }
        if let Some(f) = &s.failed {
            let text = if f.count == 1 { tr("1 test failed in the last run").to_string() } else { trf("{n} tests failed in the last run", &[("n", &f.count.to_string())]) };
            rows.push(row(("back-tests", 0), "circle-x", text, f.first.clone()).on_click(cx.listener(|this, _, w, cx| this.show_last_failed(w, cx))).into_any_element());
        }
        if !s.files.is_empty() {
            rows.push(heading(tr("Edited last")).into_any_element());
        }
        for (i, p) in s.files.iter().enumerate() {
            let (name, dir) = split(p);
            let p = p.clone();
            rows.push(row(("back-file", i), "file-text", name, dir).on_click(cx.listener(move |this, _, w, cx| this.open_file(&p, w, cx))).into_any_element());
        }
        if !s.todos.is_empty() {
            rows.push(heading(tr("TODO in lines not committed yet")).into_any_element());
        }
        for (i, t) in s.todos.iter().enumerate() {
            let at = format!("{}:{}", rel(&t.path), t.line + 1);
            let to = super::lsp_ui::NavPos { path: t.path.clone(), line: t.line, col: t.col };
            rows.push(row(("back-todo", i), "list-todo", t.text.clone(), at).on_click(cx.listener(move |this, _, w, cx| this.navigate_to(to.clone(), w, cx))).into_any_element());
        }
        Some(
            div()
                .id("welcome-back")
                .w(ui_px(480.))
                .max_w(gpui::relative(0.94))
                .max_h(gpui::relative(0.86))
                .p(px(12.))
                .flex()
                .flex_col()
                .rounded(px(8.))
                .border_1()
                .border_color(Theme::divider())
                .bg(Theme::panel())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .pb(px(4.))
                        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(tr("Where you left off")))
                        .child(div().flex_1().min_w_0().one_line().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(crate::ago::ago(s.at as i64)))
                        .child(ui_kit::icon_button("back-close", "x", true).on_click(cx.listener(|this, _, _, cx| this.close_welcome_back(false, cx)))),
                )
                .child(div().id("welcome-back-rows").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().children(rows))
                .child(
                    div()
                        .id("back-never")
                        .pt(px(8.))
                        .px(px(6.))
                        .cursor_pointer()
                        .text_size(ui_px(12.))
                        .text_color(Theme::text_dim())
                        .hover(|s| s.text_color(Theme::text()))
                        .child(tr("Don't show this again"))
                        .on_click(cx.listener(|this, _, _, cx| this.close_welcome_back(true, cx))),
                )
                .into_any_element(),
        )
    }

    /// The last test run, as Test History shows it.
    pub(super) fn show_last_failed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.welcome_back.card.as_ref().and_then(|s| s.failed.clone()) else { return };
        let panel = self.ensure_run_panel(window, cx);
        let opened = panel.update(cx, |p, cx| {
            cx.notify();
            p.open_history(&f.entry)
        });
        match opened {
            Ok(()) => self.bottom = Some(BottomTool::Run),
            Err(e) => self.show_toast(e, true, cx),
        }
        cx.notify();
    }

    fn show_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.left = Some(LeftTool::Commit);
        window.focus(&self.commit_focus(cx));
        self.refresh_git(cx);
        cx.notify();
    }
}

#[cfg(feature = "smoke")]
impl Workspace {
    pub(super) fn welcome_back_card(&self) -> Option<Summary> {
        self.welcome_back.card.clone()
    }
}
