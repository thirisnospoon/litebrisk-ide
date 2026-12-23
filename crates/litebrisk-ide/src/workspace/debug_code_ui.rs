//! Forgotten debugging code (`print()`, `breakpoint()`, `console.log()`, …) in the lines a commit
//! adds: a notice in the Commit window, and a list to remove them from. It never stops a commit;
//! it can be closed for the ones found, or switched off for the project or everywhere.

use super::git_merge_ui::dialog_frame;
use super::git_ui::checkbox;
use super::refactor_ui::pos_of;
use super::Workspace;
use crate::theme::{ui_px, Theme};
use crate::ui_kit::{self, OneLine as _};
use git::{hunk_key, hunks, line_key, FileStatus};
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, KeyDownEvent, Window};
use i18n::{tr, trf};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use syntax::{debug_code, Lang};

/// Bigger files and longer commits are not looked through.
const MAX_FILE: u64 = 1024 * 1024;
const MAX_FILES: usize = 500;
/// Characters of a statement shown.
const SHOWN: usize = 160;

/// A file of the commit: its path in the repository, the one it had before, whether it is in
/// HEAD at all, and what is left out of the commit.
pub(super) struct Committed {
    pub rel: String,
    pub old: String,
    pub new_file: bool,
    pub excluded: HashSet<String>,
}

#[derive(Clone)]
struct Statement {
    range: Range<usize>,
    line: usize,
    /// Its first line, with secrets hidden.
    code: String,
    remove: bool,
}

#[derive(Clone)]
struct InFile {
    rel: String,
    path: PathBuf,
    /// The text they were found in.
    text: String,
    statements: Vec<Statement>,
}

/// What the Commit window knows about the debugging code of the chosen changes.
#[derive(Default)]
pub struct Notice {
    /// The choice `found` is for (see `Git::commit_stamp`).
    stamp: Option<[u64; 4]>,
    running: bool,
    found: Vec<InFile>,
    /// Closed with its ×: file and code.
    dismissed: HashSet<(String, String)>,
}

impl Notice {
    fn shown(&self) -> Vec<InFile> {
        let mut out = self.found.clone();
        for f in &mut out {
            f.statements.retain(|s| !self.dismissed.contains(&(f.rel.clone(), s.code.clone())));
        }
        out.retain(|f| !f.statements.is_empty());
        out
    }

    #[cfg(feature = "smoke")]
    pub(super) fn count_for_smoke(&self) -> usize {
        self.count()
    }

    fn count(&self) -> usize {
        let open = |f: &InFile| f.statements.iter().filter(|s| !self.dismissed.contains(&(f.rel.clone(), s.code.clone()))).count();
        self.found.iter().map(open).sum()
    }
}

/// The lines of `text` a commit adds to `base`. A block committed line by line has been looked
/// through already, and changing it would undo that choice: it does not count.
fn added_lines(base: &str, text: &str, excluded: &HashSet<String>) -> HashSet<usize> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut out = HashSet::new();
    for (old, new) in hunks(base, text) {
        let key = hunk_key(&old, lines.get(new.clone()).unwrap_or(&[]).iter().copied());
        let by_line = (0..old.len()).any(|i| excluded.contains(&line_key(&key, true, i))) || (0..new.len()).any(|i| excluded.contains(&line_key(&key, false, i)));
        if !by_line && !excluded.contains(&key) {
            out.extend(new);
        }
    }
    out
}

/// Whether it is worth parsing.
fn suspicious(text: &str) -> bool {
    ["print", "breakpoint", "set_trace", "console.", "debugger"].iter().any(|w| text.contains(w))
}

fn scan(repo: &git::Repo, files: Vec<Committed>, unsaved: &HashMap<String, String>) -> Vec<InFile> {
    let mut out = Vec::new();
    for f in files {
        let path = repo.abs(&f.rel);
        let Some(lang) = Lang::from_path(&path).filter(|l| *l == Lang::Python || l.is_js()) else { continue };
        let text = match unsaved.get(&f.rel) {
            Some(t) => t.clone(),
            None if std::fs::metadata(&path).is_ok_and(|m| m.len() <= MAX_FILE) => {
                let Ok(t) = std::fs::read_to_string(&path) else { continue };
                t.replace("\r\n", "\n")
            }
            None => continue,
        };
        if !suspicious(&text) {
            continue;
        }
        let Some(tree) = syntax::parse_full(lang, &text, None) else { continue };
        let mut found = debug_code::find(lang, &tree, &text);
        if found.is_empty() {
            continue;
        }
        let base = if f.new_file { String::new() } else { repo.file_at("HEAD", &f.old).ok().flatten().unwrap_or_default().replace("\r\n", "\n") };
        let added = added_lines(&base, &text, &f.excluded);
        found.retain(|l| added.contains(&l.line));
        let statements: Vec<Statement> = found
            .into_iter()
            .map(|l| {
                let first = text[l.range.clone()].lines().next().unwrap_or_default();
                let mut code: String = crate::editor::secrets::masked(first, Some(&path), false).chars().take(SHOWN).collect();
                if code.len() < l.range.len() {
                    code.push('…');
                }
                Statement { range: l.range, line: l.line, code, remove: true }
            })
            .collect();
        if !statements.is_empty() {
            out.push(InFile { rel: f.rel, path, text, statements });
        }
    }
    out
}

impl Workspace {
    /// Looks through the chosen changes again when they, or the files, changed. Called while
    /// the Commit window is drawn, so nothing runs without it.
    pub(super) fn update_debug_notice(&mut self, cx: &mut Context<Self>) {
        let wanted = settings::debug_code_notice() && !self.commit_options(cx).ignore_debug_code;
        let Some(mut g) = self.git_mut(cx) else { return };
        if !wanted {
            g.debug_code.stamp = None;
            g.debug_code.found.clear();
            return;
        }
        let Some(stamp) = g.commit_stamp() else { return };
        if g.debug_code.running || g.debug_code.stamp == Some(stamp) {
            return;
        }
        g.debug_code.stamp = Some(stamp);
        g.debug_code.running = true;
        let files = g.committed_files(MAX_FILES);
        let repo = g.repo.clone();
        drop(g);
        let unsaved: HashMap<String, String> = self
            .editors()
            .filter_map(|e| {
                let e = e.read(cx);
                let rel = e.path.as_deref().filter(|_| e.buffer.is_dirty()).and_then(|p| repo.rel(p))?;
                files.iter().any(|f| f.rel == rel).then(|| (rel, e.text_string()))
            })
            .collect();
        let task = cx.background_executor().spawn(async move { scan(&repo, files, &unsaved) });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(mut g) = this.git_mut(cx) {
                    g.debug_code.running = false;
                    g.debug_code.found = found;
                }
                // Drawing asks again when the choice changed meanwhile.
                cx.notify();
            });
        })
        .detach();
    }

    /// The row over the message box.
    pub(super) fn render_debug_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let n = self.git(cx)?.debug_code.count();
        if n == 0 {
            return None;
        }
        Some(
            div()
                .id("debug-code-notice")
                .tooltip(|_, cx| cx.new(|_| super::Tip(tr("print(), breakpoint() and the like in the lines this commit adds").into())).into())
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(ui_px(12.))
                .child(crate::icons::ui_icon("bug", 13., Theme::warning()))
                .child(div().flex_1().min_w_0().one_line().text_color(Theme::text_muted()).child(trf("Debugging code: {n}", &[("n", &n.to_string())])))
                .child(
                    div()
                        .id("debug-code-review")
                        .flex_none()
                        .cursor_pointer()
                        .text_color(Theme::accent())
                        .hover(|s| s.underline())
                        .child(tr("Review…"))
                        .on_click(cx.listener(|this, _, window, cx| this.open_debug_code(window, cx))),
                )
                .child(
                    ui_kit::header_action("debug-code-close")
                        .tooltip(|_, cx| cx.new(|_| super::Tip(tr("Leave them in").into())).into())
                        .child(crate::icons::ui_icon("x", 12., Theme::text_muted()))
                        .on_click(cx.listener(|this, _, _, cx| this.dismiss_debug_code(cx))),
                )
                .into_any_element(),
        )
    }

    fn dismiss_debug_code(&mut self, cx: &mut Context<Self>) {
        if let Some(mut g) = self.git_mut(cx) {
            let n = &mut g.debug_code;
            n.dismissed.extend(n.found.iter().flat_map(|f| f.statements.iter().map(|s| (f.rel.clone(), s.code.clone()))));
        }
        cx.notify();
    }

    pub(super) fn open_debug_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let found = self.git(cx).map(|g| g.debug_code.shown()).unwrap_or_default();
        if !found.is_empty() {
            self.debug_code = Some(DebugCode { files: found });
            window.focus(&self.focus);
        }
        cx.notify();
    }

    fn close_debug_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.debug_code = None;
        window.focus(&self.commit_focus(cx));
        cx.notify();
    }

    fn ignore_debug_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_commit_option(|o| o.ignore_debug_code = true, cx);
        self.show_toast(tr("Debugging code is no longer pointed out in this project. The Commit Options bring it back.").into(), false, cx);
        self.close_debug_code(window, cx);
    }

    /// Takes the chosen statements out of their files.
    fn remove_debug_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.debug_code.as_ref() else { return };
        let n = d.chosen();
        if n == 0 {
            return;
        }
        let mut edits = Vec::new();
        let mut changed = Vec::new();
        for f in &d.files {
            let ranges: Vec<Range<usize>> = f.statements.iter().filter(|s| s.remove).map(|s| s.range.clone()).collect();
            if ranges.is_empty() {
                continue;
            }
            // Only where they were found: the file may have been edited since.
            let tree = Lang::from_path(&f.path).and_then(|l| syntax::parse_full(l, &f.text, None));
            let (Some(tree), true) = (tree, self.file_text(&f.path, cx).as_deref() == Some(&f.text)) else {
                changed.push(f.rel.clone());
                continue;
            };
            let file_edits = debug_code::removal(&tree, &f.text, &ranges);
            edits.push((
                f.path.clone(),
                file_edits.into_iter().map(|(r, content)| lint::Edit { start: pos_of(&f.text, r.start), end: pos_of(&f.text, r.end), content }).collect(),
            ));
        }
        self.close_debug_code(window, cx);
        let (_, mut failed) = self.apply_file_edits(edits, cx);
        failed.extend(changed.iter().map(|rel| trf("{file} has changed meanwhile", &[("file", rel)])));
        if failed.is_empty() {
            self.show_toast(trf("Debugging statements removed: {n}", &[("n", &n.to_string())]), false, cx);
        } else {
            self.show_toast(trf("Not removed everywhere: {files}", &[("files", &failed.join("; "))]), true, cx);
        }
        self.refresh_git(cx);
    }

    pub(super) fn debug_code_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.debug_code.is_none() {
            return false;
        }
        match e.keystroke.key.as_str() {
            "enter" => self.remove_debug_code(window, cx),
            "escape" => self.close_debug_code(window, cx),
            _ => {}
        }
        true
    }

    pub(super) fn render_debug_code(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.debug_code.as_ref()?;
        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, f) in d.files.iter().enumerate() {
            rows.push(div().pt(px(if i == 0 { 0. } else { 8. })).pb(px(2.)).one_line().text_color(Theme::text_muted()).child(f.rel.clone()).into_any_element());
            for (j, s) in f.statements.iter().enumerate() {
                let (path, line, on) = (f.path.clone(), s.line, s.remove);
                rows.push(
                    div()
                        .id(gpui::SharedString::from(format!("debug-{i}-{j}")))
                        .h(ui_px(24.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(6.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|s| s.bg(Theme::hover_row()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(s) = this.debug_code.as_mut().and_then(|d| d.files.get_mut(i)?.statements.get_mut(j)) {
                                s.remove = !on;
                            }
                            cx.notify();
                        }))
                        .child(checkbox(Some(on)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .one_line()
                                .font_family(settings::editor_font())
                                .when(on, |d| d.line_through())
                                .when(!on, |d| d.text_color(Theme::text_muted()))
                                .child(s.code.clone()),
                        )
                        .child(
                            div()
                                .id(gpui::SharedString::from(format!("debug-go-{i}-{j}")))
                                .flex_none()
                                .text_color(Theme::text_dim())
                                .hover(|s| s.text_color(Theme::accent()))
                                .child(trf("line {n}", &[("n", &(line + 1).to_string())]))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.debug_code = None;
                                    this.navigate_to(super::lsp_ui::NavPos { path: path.clone(), line, col: 0 }, window, cx);
                                    cx.notify();
                                })),
                        )
                        .into_any_element(),
                );
            }
        }
        let n = d.chosen();
        let body = dialog_frame("debug-code", 620., tr("Debugging Code in This Commit"))
            .child(div().id("debug-code-list").min_h(ui_px(60.)).max_h(ui_px(320.)).flex_shrink().overflow_y_scroll().text_size(ui_px(12.5)).children(rows))
            .child(
                div().pt(px(8.)).flex_shrink_0().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(tr("A block left without statements gets a 'pass' (or stays as empty braces).")),
            )
            .child(
                div()
                    .pt(px(12.))
                    .flex()
                    .flex_wrap()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        ui_kit::button("debug-code-ignore", tr("Don't Check in This Project"), true, false)
                            .on_click(cx.listener(|this, _, w, cx| this.ignore_debug_code(w, cx))),
                    )
                    .child(div().flex_1())
                    .child(ui_kit::button("debug-code-cancel", tr("Cancel"), true, false).on_click(cx.listener(|this, _, w, cx| this.close_debug_code(w, cx))))
                    .child(ui_kit::button("debug-code-remove", tr("Remove Selected"), n > 0, true).when(n > 0, |b| {
                        b.on_click(cx.listener(|this, _, w, cx| this.remove_debug_code(w, cx)))
                    })),
            );
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(40.)).occlude().child(body).into_any_element())
    }
}

/// The open list.
pub(super) struct DebugCode {
    files: Vec<InFile>,
}

impl DebugCode {
    fn chosen(&self) -> usize {
        self.files.iter().flat_map(|f| &f.statements).filter(|s| s.remove).count()
    }
}

impl Committed {
    pub(super) fn new(c: &git::FileChange, excluded: HashSet<String>) -> Self {
        Self {
            rel: c.path.clone(),
            old: c.old_path.clone().unwrap_or_else(|| c.path.clone()),
            new_file: matches!(c.status, FileStatus::Untracked | FileStatus::Added),
            excluded,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_of_the_commit() {
        let base = "a\nb\nc\nd\n";
        let text = "a\nprint(1)\nb\nc\nprint(2)\nprint(3)\nd\n";
        let lines = |ex: &HashSet<String>| {
            let mut v: Vec<usize> = added_lines(base, text, ex).into_iter().collect();
            v.sort_unstable();
            v
        };
        let mut ex = HashSet::new();
        assert_eq!(lines(&ex), [1, 4, 5]);
        // The first block stays out of the commit.
        let first = hunk_key(&(1..1), ["print(1)\n"]);
        ex.insert(first);
        assert_eq!(lines(&ex), [4, 5]);
        // The second one is committed line by line.
        let second = hunk_key(&(3..3), ["print(2)\n", "print(3)\n"]);
        ex.insert(line_key(&second, false, 0));
        assert!(lines(&ex).is_empty());
        assert_eq!(added_lines("", "x\ny", &HashSet::new()).len(), 2);
    }
}
