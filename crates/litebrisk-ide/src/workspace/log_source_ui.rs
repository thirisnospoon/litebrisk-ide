//! Find the Code That Wrote This Line: from a line of a log file or of the Run window to the
//! logging or print call whose message fits it ([`syntax::log_calls`]). The project's Python
//! files are read when it is asked; nothing runs.

use super::menu_ui::Entry;
use super::{PopupItem, PopupKind, Target, Workspace};
use crate::big_view::{is_log_path, BigView};
use gpui::{ClipboardItem, Context, Entity, Pixels, Point, Window};
use i18n::{tr, trf};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use syntax::{log_calls, parse_full, Lang};

/// Places offered at most.
const MAX: usize = 30;
/// A longer line is cut: a message is at its start.
const LONGEST: usize = 4096;

/// Whether the file can be the output of a program: a log, or text.
pub(super) fn holds_output(path: &Path) -> bool {
    is_log_path(path) || path.extension().is_some_and(|e| ["log", "out", "err", "txt"].iter().any(|k| e.eq_ignore_ascii_case(k)))
}

/// A call whose message fits the line.
#[derive(Clone, Debug, PartialEq)]
struct Place {
    path: PathBuf,
    line: usize,
    /// The code there.
    text: String,
    score: usize,
}

/// The calls that fit `line`, the best first; those that fit much worse are left out.
fn places(line: &str, files: &[PathBuf], root: &Path, read: &dyn Fn(&Path) -> Option<String>) -> Vec<Place> {
    let words = log_calls::words(line);
    let mut found: Vec<Place> = Vec::new();
    for path in files {
        let Some(text) = read(path).filter(|t| words.iter().any(|w| t.contains(w))) else { continue };
        let Some(tree) = parse_full(Lang::Python, &text, None) else { continue };
        let module = lsp::module_name(root, path).unwrap_or_default();
        let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        for call in log_calls::find(&tree, &text) {
            if let Some(score) = log_calls::fits(&call, line, &[&module, &file]) {
                let code = text.lines().nth(call.line).unwrap_or_default().trim().to_string();
                found.push(Place { path: path.clone(), line: call.line, text: code, score });
            }
        }
    }
    found.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| (&a.path, a.line).cmp(&(&b.path, b.line))));
    let best = found.first().map_or(0, |p| p.score);
    found.retain(|p| p.score * 2 >= best);
    found.truncate(MAX);
    found
}

impl Workspace {
    pub(super) fn log_source_entry(&self, line: String) -> Entry {
        Entry::Item {
            label: tr("Find the Code That Wrote This Line").into(),
            shortcut: String::new(),
            enabled: !line.trim().is_empty(),
            run: Rc::new(move |this, window, cx| this.find_log_source(&line, window, cx)),
        }
    }

    /// The menu of a log or a large file.
    pub(super) fn open_big_menu(&mut self, view: &Entity<BigView>, at: Point<Pixels>, cx: &mut Context<Self>) {
        let v = view.read(cx);
        let mut entries = vec![self.action_entry(tr("Copy"), keymap::Action::Copy, true, true)];
        if holds_output(&v.path) {
            entries.extend(v.caret_line_text().map(|l| self.log_source_entry(l)));
        }
        let path = v.path.clone();
        entries.extend([
            Entry::Separator,
            Entry::Item {
                label: tr("Copy Path").into(),
                shortcut: String::new(),
                enabled: true,
                run: Rc::new(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()))),
            },
        ]);
        self.open_menu(at, entries, cx);
    }

    /// From Find Action: the caret's line of the open file, or the text selected in the Run window.
    pub(super) fn find_source_of_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let run = self.runs.panel.as_ref().filter(|_| self.run_panel_focused(window, cx)).and_then(|p| p.read(cx).selection());
        let line = run.or_else(|| self.active_big().and_then(|v| v.read(cx).caret_line_text())).or_else(|| {
            let e = self.active_editor()?.read(cx);
            Some(e.buffer.line(e.caret_line_col().0))
        });
        match line.as_deref().and_then(|l| l.lines().find(|l| !l.trim().is_empty())) {
            Some(l) => self.find_log_source(l, window, cx),
            None => self.show_toast(tr("Put the caret on a line of a log first, or select one in the Run window").into(), false, cx),
        }
    }

    pub(super) fn find_log_source(&mut self, line: &str, window: &mut Window, cx: &mut Context<Self>) {
        let line: String = line.chars().take(LONGEST).collect();
        let (root, files) = (self.root.clone(), self.project_python_files(&self.root.clone()));
        let open: HashMap<PathBuf, String> = self.editors().filter_map(|e| Some((e.read(cx).path.clone()?, e.read(cx).text_string()))).collect();
        self.status = tr("Looking for the code that wrote the line…").into();
        cx.notify();
        let base = root.clone();
        let task = cx.background_executor().spawn(async move { places(&line, &files, &root, &|p| open.get(p).cloned().or_else(|| search::read_text(p))) });
        // A second question replaces the first.
        self.log_source = Some(cx.spawn_in(window, async move |this, cx| {
            let found = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.status = trf("Places that can have written the line: {n}", &[("n", &found.len().to_string())]);
                match &found[..] {
                    [] => this.show_toast(tr("No logging or print call of the project has a message that fits this line").into(), false, cx),
                    [one] => this.navigate_to(super::lsp_ui::NavPos { path: one.path.clone(), line: one.line, col: 0 }, window, cx),
                    _ => this.choose_log_source(&base, &found, cx),
                }
                cx.notify();
            });
        }));
    }

    fn choose_log_source(&mut self, root: &Path, found: &[Place], cx: &mut Context<Self>) {
        let item = |p: &Place| {
            let rel = p.path.strip_prefix(root).unwrap_or(&p.path).to_string_lossy().replace('\\', "/");
            let label = crate::editor::secrets::masked(&p.text, Some(&p.path), false);
            PopupItem { label, detail: format!("{rel}:{}", p.line + 1), hint: String::new(), target: Target::Place(p.path.clone(), p.line, 0) }
        };
        self.problems.intents = found.iter().map(item).collect();
        self.problems.intents_title = Some(tr("Code That Can Have Written the Line"));
        self.open_popup(PopupKind::Intentions);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_places_of_a_line_in_a_project() {
        let root = PathBuf::from(if cfg!(windows) { "C:/мій проєкт" } else { "/мій проєкт" });
        let files = [
            ("shop/cart.py", "def pay(log, n):\n    log.info('order %s paid', n)\n    log.info('order %s', n)\n"),
            ("shop/other.py", "def pay(log, n):\n    log.info('order %s paid', n)\n"),
            ("shop/none.py", "print('nothing like it')\n"),
        ];
        let paths: Vec<PathBuf> = files.iter().map(|f| root.join(f.0)).chain([root.join("gone.py")]).collect();
        let read = |p: &Path| files.iter().find(|f| root.join(f.0) == p).map(|f| f.1.to_string());
        let found = |line: &str| places(line, &paths, &root, &read).into_iter().map(|p| (p.path.file_name().unwrap().to_string_lossy().into_owned(), p.line)).collect::<Vec<_>>();
        let at = |f: &str, l| (f.to_string(), l);
        assert_eq!(found("INFO:shop.other:order 7 paid"), [at("other.py", 1), at("cart.py", 1), at("cart.py", 2)]);
        assert_eq!(found("something else"), []);
        assert_eq!(found(""), []);
    }

    #[test]
    fn files_that_hold_output() {
        for (name, yes) in [("app.log", true), ("app.log.1", true), ("run.TXT", true), ("server.out", true), ("a.py", false), ("Makefile", false)] {
            assert_eq!(holds_output(Path::new(name)), yes, "{name}");
        }
    }
}
