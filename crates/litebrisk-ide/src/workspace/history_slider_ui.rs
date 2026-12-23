//! Local History › Show Time Line: opens `history_view.rs` over the active file's text, gives it the keys while
//! it is in view, and puts back the version that is chosen.

use super::menu_ui::Entry;
use super::{Tab, Workspace};
use crate::editor::Editor;
use crate::history_view::{HistoryEvent, HistoryView};
use crate::theme::Theme;
use gpui::prelude::*;
use gpui::{div, px, ClickEvent, Context, Entity, EntityId, Focusable, KeyDownEvent, Window};
use history::Label;
use i18n::{tr, trf};
use keymap::Action;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub(super) struct Slider {
    /// The editor whose text it covers.
    over: EntityId,
    view: Entity<HistoryView>,
    _events: gpui::Subscription,
}

impl Workspace {
    pub(super) fn open_history_slider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.active_editor().cloned() else {
            self.status = tr("Local History: open a file first").into();
            return;
        };
        let e = ed.read(cx);
        let Some(path) = e.path.clone().filter(|_| e.revision.is_none()) else {
            self.status = tr("Local History: this is not a file on disk").into();
            return;
        };
        let top = (e.scroll_top() / settings::line_height()) as usize;
        let repo = self.git(cx).map(|g| g.repo.clone());
        let view = cx.new(|cx| HistoryView::new(&ed, path.clone(), repo, top, cx));
        let events = cx.subscribe_in(&view, window, move |this: &mut Self, _, e: &HistoryEvent, window, cx| match e {
            HistoryEvent::Close => this.close_history_slider(window, cx),
            HistoryEvent::Nothing => {
                this.close_history_slider(window, cx);
                this.status = trf("{file} has no earlier versions: they are kept on every save and in Git", &[("file", &this.rel(&path))]);
            }
            HistoryEvent::Restore(text, when) => this.restore_version(&path, text.as_str(), when, window, cx),
        });
        window.focus(&view.read(cx).focus_handle(cx));
        self.look.slider = Some(Slider { over: ed.entity_id(), view, _events: events });
        cx.notify();
    }

    /// The time line of a file that may not be open yet.
    pub(super) fn show_time_line_of(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.open_file(path, window, cx);
        self.open_history_slider(window, cx);
    }

    /// The menu of a Show History window over the file at `path`.
    pub(super) fn show_history_more(&self, path: PathBuf, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        div()
            .id("show-history-more")
            .flex_shrink_0()
            .px(px(8.))
            .rounded(px(4.))
            .cursor_pointer()
            .text_color(Theme::text_muted())
            .hover(|s| s.bg(Theme::hover_row()))
            .child("⋮")
            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                cx.stop_propagation();
                let path = path.clone();
                let entry = Entry::Item {
                    label: tr("Show Time Line").into(),
                    shortcut: this.resolver.keymap().shortcut_label(Action::ShowTimeLine).unwrap_or_default(),
                    enabled: path.is_file(),
                    run: Rc::new(move |this: &mut Self, window, cx| {
                        if let Some(mut g) = this.git_mut(cx) {
                            g.dialog = None;
                        }
                        this.show_time_line_of(&path, window, cx);
                    }),
                };
                this.open_menu(e.position(), vec![entry], cx);
            }))
    }

    fn close_history_slider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.look.slider = None;
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// The version as one step that Ctrl+Z takes back; the text before it is kept in Local
    /// History too.
    fn restore_version(&mut self, path: &Path, text: &str, when: &str, window: &mut Window, cx: &mut Context<Self>) {
        let over = self.look.slider.as_ref().map(|s| s.over);
        let Some(ed) = self.editors().find(|e| Some(e.entity_id()) == over).cloned() else { return };
        if ed.read(cx).read_error.is_some() || ed.read(cx).buffer.read_only {
            self.show_toast(tr("The file is read-only: nothing was restored").into(), true, cx);
            return;
        }
        history::record(path, &ed.read(cx).buffer.text(), Label::BeforeRevert);
        ed.update(cx, |e, cx| e.replace_all_text(text, cx));
        self.close_history_slider(window, cx);
        self.status = trf("Restored the version of {when} (Ctrl+Z undoes)", &[("when", when)]);
    }

    /// The slider over `ed`, in place of its text.
    pub(super) fn slider_over(&self, ed: &Entity<Editor>) -> Option<Entity<HistoryView>> {
        self.look.slider.as_ref().filter(|s| s.over == ed.entity_id()).map(|s| s.view.clone())
    }

    /// The slider in the active tab.
    fn slider_in_view(&self) -> Option<Entity<HistoryView>> {
        match self.active.and_then(|i| self.tabs.get(i)) {
            Some(Tab::Editor(e)) => self.slider_over(e),
            _ => None,
        }
    }

    /// A key while the slider is in view and has the focus.
    pub(super) fn history_slider_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(view) = self.slider_in_view().filter(|v| v.read(cx).focus_handle(cx).is_focused(window)) else { return false };
        view.update(cx, |v, cx| v.key(e, cx))
    }

    /// The slider goes with its tab.
    pub(super) fn drop_closed_slider(&mut self) {
        if self.look.slider.as_ref().is_some_and(|s| !self.editors().any(|e| e.entity_id() == s.over)) {
            self.look.slider = None;
        }
    }

    #[cfg(feature = "smoke")]
    pub(super) fn slider_for_smoke(&self, cx: &gpui::App) -> Option<(usize, usize, bool, String, usize)> {
        Some(self.look.slider.as_ref()?.view.read(cx).for_smoke())
    }
}
