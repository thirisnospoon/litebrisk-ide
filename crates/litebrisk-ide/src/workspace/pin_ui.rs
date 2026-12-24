//! Pin Fragment: one piece of code stays in a strip above the editors while other places and
//! files are looked at. The strip takes a third of the window at most (a 13" screen keeps room
//! for the editor) and folds to its header. It follows the edits of its text while the file is
//! open, and is found again when the file is opened anew.

use super::lsp_ui::NavPos;
use super::problems_ui::Intent;
use super::{PopupItem, Target, Workspace};
use crate::editor::Editor;
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, uniform_list, AnyElement, Context, Entity, HighlightStyle, SharedString, StyledText, UniformListScrollHandle, WeakEntity, Window};
use i18n::{tr, trf};
use std::ops::Range;
use std::path::PathBuf;
use syntax::{Highlight, Lang, SyntaxTree};
use text::anchor::Anchor;

/// A longer piece is a file of its own: Split shows it better.
const MAX_LINES: usize = 500;
/// The strip shows this many lines, or a third of the window, whichever is less.
const SHOWN_LINES: usize = 12;
const LINE_H: f32 = 18.;

struct Row {
    text: SharedString,
    spans: Vec<(Range<usize>, Highlight)>,
}

pub(super) struct Pinned {
    path: PathBuf,
    editor: WeakEntity<Editor>,
    lang: Option<Lang>,
    /// Characters of the editor's text, and the version they are of.
    range: Range<usize>,
    version: u64,
    /// The first line, 0-based, and how the piece looked last: to find it again.
    line: usize,
    text: String,
    anchor: Anchor,
    rows: Vec<Row>,
    /// The text is no longer in the file: what is shown is how it was.
    gone: bool,
    folded: bool,
    scroll: UniformListScrollHandle,
    _sub: Option<gpui::Subscription>,
}

/// The range after edits (start, removed, inserted) that also change what is in it.
fn follow(r: Range<usize>, changes: &[(usize, usize, usize)]) -> Range<usize> {
    let (mut a, mut b) = (r.start, r.end);
    for &(start, removed, inserted) in changes {
        let end = start + removed;
        if end <= a && start < a {
            (a, b) = (a - removed + inserted, b - removed + inserted);
        } else if start < b || start == a {
            // Of an edit over an edge only what was inside goes; what came in stays outside.
            let inside = end.min(b) - start.max(a).min(end.min(b));
            if start < a {
                a = start + inserted;
                b = a + (b - end.min(b));
            } else if end > b {
                b = start;
            } else {
                b = b - inside + inserted;
            }
        }
    }
    a..b.max(a)
}

/// The rows of a piece without the indentation its lines share.
fn rows(text: &str, lang: Option<Lang>, path: &std::path::Path) -> Vec<Row> {
    let text = super::script_cells_ui::dedent(text);
    let hide = settings::hide_secrets();
    let lines: Vec<String> = text
        .lines()
        .map(|l| {
            let l = l.replace('\t', "    ");
            if hide { crate::editor::masked(&l, Some(path), text.contains("PRIVATE KEY-----")) } else { l }
        })
        .collect();
    let all = lines.join("\n");
    let spans = lang.map_or(Vec::new(), |lang| {
        let mut tree = SyntaxTree::new(lang);
        tree.parse(&all);
        tree.highlights(&all, 0..all.len())
    });
    let mut at = 0;
    lines
        .into_iter()
        .map(|l| {
            let (s, e) = (at, at + l.len());
            at = e + 1;
            let mine = spans.iter().filter(|x| x.range.start < e && x.range.end > s).map(|x| (x.range.start.max(s) - s..x.range.end.min(e) - s, x.kind)).collect();
            Row { text: l.into(), spans: mine }
        })
        .collect()
}

impl Pinned {
    /// Takes the text of the range as it is in `e`.
    fn take(&mut self, e: &Editor) {
        let b = &e.buffer;
        self.version = b.version();
        self.gone = b.slice(self.range.clone()).trim().is_empty();
        if self.gone {
            return;
        }
        // Whole lines: what is typed at the end of the last one belongs to it.
        let (first, last) = (b.pos_to_line_col(self.range.start).0, b.pos_to_line_col(self.range.end).0);
        self.range = b.line_start(first)..b.line_end(last.min(first + MAX_LINES - 1));
        let text = b.slice(self.range.clone());
        self.line = first;
        self.anchor = Anchor::of(b.len_lines(), self.line, |l| b.line(l));
        if text != self.text {
            self.rows = rows(&text, self.lang, &self.path);
            self.text = text;
        }
    }

    fn sync(&mut self, e: &Editor) {
        let v = e.buffer.version();
        if v == self.version {
            return;
        }
        match e.buffer.changes_since(self.version).filter(|_| !self.gone) {
            Some(changes) => {
                self.range = follow(self.range.clone(), &changes);
                self.take(e);
                // A formatter can put the whole text in anew.
                if self.gone {
                    self.find(e);
                }
            }
            None => self.find(e),
        }
    }

    /// Looks for the piece in a text nobody followed: the same text, else its first line.
    fn find(&mut self, e: &Editor) {
        self.version = e.buffer.version();
        let b = &e.buffer;
        let whole = b.text();
        let near = b.rope().char_to_byte(b.line_col_to_pos(self.line, 0));
        let exact = whole.match_indices(self.text.as_str()).map(|(i, _)| i).min_by_key(|i| i.abs_diff(near));
        let start = match exact {
            Some(i) => Some(b.rope().byte_to_char(i)),
            None => self.anchor.find(b.len_lines(), self.line, |l| b.line(l)).map(|l| b.line_col_to_pos(l, 0)),
        };
        match start {
            Some(s) if exact.is_some() => self.range = s..s + self.text.chars().count(),
            Some(s) => {
                let last = b.pos_to_line_col(s).0 + self.text.lines().count().saturating_sub(1);
                self.range = s..b.line_col_to_pos(last, usize::MAX);
            }
            None => {
                self.gone = true;
                return;
            }
        }
        self.take(e);
    }

    fn title(&self) -> String {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        format!("{name}:{}-{}", self.line + 1, self.line + self.rows.len().max(1))
    }
}

impl Workspace {
    /// Alt+Enter on a selection.
    pub(super) fn pin_item(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Option<PopupItem> {
        let e = ed.read(cx);
        (e.path.is_some() && !e.buffer.primary().is_empty())
            .then(|| PopupItem { label: tr("Pin the selected code above the editor").into(), detail: String::new(), hint: String::new(), target: Target::Intention(Box::new(Intent::PinFragment)) })
    }

    /// Pin Fragment: the lines of the selection, else the function or class around the caret.
    /// It takes the place of the one before.
    pub(super) fn pin_fragment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.focused_editor(window, cx).or_else(|| self.active_editor().cloned()) else { return };
        let picked = ed.update(cx, |e, _| {
            let path = e.path.clone()?;
            let sel = e.buffer.primary().range();
            let lines = if sel.is_empty() {
                e.scope_lines()?
            } else {
                let ((a, _), (z, col)) = (e.buffer.pos_to_line_col(sel.start), e.buffer.pos_to_line_col(sel.end));
                (a, if col == 0 && z > a { z - 1 } else { z })
            };
            let range = e.buffer.line_start(lines.0)..e.buffer.line_col_to_pos(lines.1, usize::MAX);
            Some((path, range, lines.1 - lines.0 + 1, e.lang()))
        });
        let Some((path, range, lines, lang)) = picked else {
            self.status = tr("Select the code to pin, or put the caret in a function").into();
            return cx.notify();
        };
        if lines > MAX_LINES {
            return self.show_toast(trf("Pin {n} lines at most: a split shows more", &[("n", &MAX_LINES.to_string())]), true, cx);
        }
        let mut pin = Pinned {
            path,
            editor: ed.downgrade(),
            lang,
            range,
            version: 0,
            line: 0,
            text: String::new(),
            anchor: Anchor::default(),
            rows: Vec::new(),
            gone: false,
            folded: false,
            scroll: UniformListScrollHandle::new(),
            _sub: None,
        };
        pin.take(ed.read(cx));
        if pin.gone {
            self.status = tr("Select the code to pin, or put the caret in a function").into();
            return cx.notify();
        }
        pin._sub = Some(self.watch_pinned(&ed, cx));
        self.fragment = Some(pin);
        cx.notify();
    }

    fn watch_pinned(&self, ed: &Entity<Editor>, cx: &mut Context<Self>) -> gpui::Subscription {
        cx.observe(ed, |this, ed, cx| {
            let Some(p) = this.fragment.as_mut() else { return };
            let e = ed.read(cx);
            let renamed = e.path.as_ref().filter(|q| **q != p.path).cloned();
            if renamed.is_none() && p.version == e.buffer.version() {
                return;
            }
            p.sync(e);
            p.path = renamed.unwrap_or_else(|| std::mem::take(&mut p.path));
            cx.notify();
        })
    }

    /// Before a frame: the file of the piece may have been closed and opened again.
    pub(super) fn attach_pinned(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.fragment.as_ref().filter(|p| p.editor.upgrade().is_none()) else { return };
        let Some(ed) = self.editors().find(|e| e.read(cx).path.as_ref() == Some(&p.path)).cloned() else { return };
        let sub = self.watch_pinned(&ed, cx);
        if let Some(p) = self.fragment.as_mut() {
            p.editor = ed.downgrade();
            p._sub = Some(sub);
            p.find(ed.read(cx));
        }
    }

    pub(super) fn unpin(&mut self, cx: &mut Context<Self>) {
        self.fragment = None;
        cx.notify();
    }

    pub(super) fn render_pinned(&self, view_h: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.fragment.as_ref()?;
        let line_h = f32::from(ui_px(LINE_H));
        let lines = p.rows.len().min(SHOWN_LINES).min((view_h / 3. / line_h) as usize).max(2.min(p.rows.len()));
        let (path, line) = (p.path.clone(), p.line);
        let open = cx.listener(move |this, _, window, cx| this.navigate_to(NavPos { path: path.clone(), line, col: 0 }, window, cx));
        let fold = cx.listener(|this, _, _, cx| {
            if let Some(p) = this.fragment.as_mut() {
                p.folded = !p.folded;
            }
            cx.notify();
        });
        let icon = |name| crate::icons::ui_icon(name, 13., Theme::text_muted());
        let first = p.rows.iter().map(|r| r.text.trim()).find(|t| !t.is_empty()).unwrap_or_default().to_string();
        let header = div()
            .h(ui_px(26.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .text_size(ui_px(12.))
            .child(icon("pin"))
            .child(div().id("pinned-open").flex_none().cursor_pointer().text_color(Theme::accent()).hover(|s| s.underline()).child(p.title()).on_click(open))
            .when(p.gone, |d| d.child(div().flex_none().text_color(Theme::warning()).child(tr("no longer in the file"))))
            .child(div().flex_1().min_w_0().one_line().text_color(Theme::text_dim()).when(p.folded, |d| d.font_family(mono_font()).child(first)))
            .child(ui_kit::header_action("pinned-fold").child(icon(if p.folded { "chevron-down" } else { "chevron-up" })).on_click(fold))
            .child(ui_kit::header_action("pinned-close").child(icon("x")).on_click(cx.listener(|this, _, _, cx| this.unpin(cx))));
        let list = uniform_list(
            "pinned-lines",
            p.rows.len(),
            cx.processor(|this, range: Range<usize>, _, _| {
                let Some(p) = this.fragment.as_ref() else { return Vec::new() };
                range
                    .filter_map(|i| {
                        let r = p.rows.get(i)?;
                        let styles = r.spans.iter().map(|(at, kind)| (at.clone(), HighlightStyle { color: Some(Theme::syntax(*kind)), ..Default::default() }));
                        let number = div().w(ui_px(44.)).flex_none().pr(px(10.)).flex().justify_end().text_color(Theme::gutter_fg()).child((p.line + i + 1).to_string());
                        Some(div().h(ui_px(LINE_H)).flex().items_center().whitespace_nowrap().child(number).child(StyledText::new(r.text.clone()).with_highlights(styles)))
                    })
                    .collect()
            }),
        )
        .track_scroll(p.scroll.clone())
        .h(px(lines as f32 * line_h));
        let body = div()
            .flex_none()
            .flex()
            .flex_col()
            .bg(Theme::panel())
            .border_b_1()
            .border_color(Theme::divider())
            .child(header)
            .when(!p.folded, |d| d.child(div().pb(px(4.)).font_family(mono_font()).text_size(ui_px(12.5)).text_color(Theme::text()).overflow_hidden().child(list)));
        let floating = crate::theme::floating();
        Some(if floating { div().flex_none().pb(px(ui_kit::ISLAND_GAP)).child(ui_kit::island(body)).into_any_element() } else { body.into_any_element() })
    }

    /// For smokes: the title, the lines and whether the piece is gone.
    #[cfg(feature = "smoke")]
    pub(super) fn pinned_shown(&self) -> Option<(String, Vec<String>, bool)> {
        self.fragment.as_ref().map(|p| (p.title(), p.rows.iter().map(|r| r.text.to_string()).collect(), p.gone))
    }

    #[cfg(feature = "smoke")]
    pub(super) fn fold_pinned(&mut self, folded: bool, cx: &mut Context<Self>) {
        if let Some(p) = self.fragment.as_mut() {
            p.folded = folded;
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_follows_edits() {
        let f = |changes: &[(usize, usize, usize)]| follow(10..20, changes);
        assert_eq!(f(&[(0, 0, 3)]), 13..23, "before");
        assert_eq!(f(&[(5, 5, 0)]), 5..15, "up to its start");
        assert_eq!(f(&[(12, 2, 5)]), 10..23, "inside");
        assert_eq!(f(&[(10, 10, 4)]), 10..14, "all of it replaced");
        assert_eq!(f(&[(10, 0, 4)]), 10..24, "typed at its start");
        assert_eq!(f(&[(20, 0, 4)]), 10..20, "typed after its end");
        assert_eq!(f(&[(8, 4, 1)]), 9..17, "over its start");
        assert_eq!(f(&[(18, 5, 1)]), 10..18, "over its end");
        assert_eq!(f(&[(5, 30, 2)]), 7..7, "gone with what is around");
        assert_eq!(f(&[(0, 0, 1), (11, 0, 1), (21, 1, 0)]), 11..21);
    }

    #[test]
    fn lines_without_their_indentation() {
        let r = rows("    def f():\n\n\t    return 'ї'\n", Some(Lang::Python), std::path::Path::new("a.py"));
        assert!(!r.is_empty() && r[0].text.trim_start().starts_with("def"));
        assert!(r.iter().all(|r| r.spans.iter().all(|(s, _)| r.text.get(s.clone()).is_some())));
    }
}
