//! Show Value Beside the Line (Alt+Shift+R, Alt+Enter): the selection, or the caret's
//! statement, runs in the Python Console's session and its value appears after the line,
//! without opening the console; in a notebook cell it runs in the notebook's kernel. An edit
//! or Esc removes it.

use super::console_ui::Snippet;
use super::problems_ui::Intent;
use super::script_cells_ui::dedent;
use super::{PopupItem, Target, Workspace};
use crate::editor::{Editor, LineResult, ResultKind};
use crate::notebook_view::NotebookView;
use gpui::{Context, Entity, WeakEntity, Window};
use i18n::tr;
use keymap::Action;
use run::value::Answer;

/// The place that waits for a value.
#[derive(Clone)]
pub(super) struct ValueFor {
    pub editor: WeakEntity<Editor>,
    pub request: u64,
    /// The steps of a chain wait for it, not a line.
    pub chain: Option<WeakEntity<crate::chain_view::ChainView>>,
}

/// Code to evaluate: its text without shared indentation, its first line in the editor and
/// the line its value goes after.
struct Asked {
    code: String,
    line: usize,
    after: usize,
}

fn asked(ed: &mut Editor) -> Option<Asked> {
    let (caret, r) = (ed.caret_line_col().0, ed.buffer.primary().range());
    // The caret's line counts; a selection counts as it is.
    let (range, after) = if r.is_empty() {
        (ed.value_range_at(caret)?, caret)
    } else {
        let (last, col) = ed.buffer.pos_to_line_col(r.end);
        let first = ed.buffer.pos_to_line_col(r.start).0;
        (r, if col == 0 && last > first { last - 1 } else { last })
    };
    let (line, col) = ed.buffer.pos_to_line_col(range.start);
    // Code that starts after its line's indentation has it back.
    let indent: String = ed.buffer.line(line).chars().take(col).collect();
    let indent = if indent.trim().is_empty() { indent } else { String::new() };
    let code = indent + &ed.buffer.slice(range);
    let skipped = code.lines().take_while(|l| l.trim().is_empty()).count();
    let code = dedent(&code.lines().skip(skipped).collect::<Vec<_>>().join("\n"));
    let code = code.trim_end().to_string();
    (!code.is_empty()).then_some(Asked { code, line: line + skipped, after })
}

fn result_of(answer: Answer) -> LineResult {
    let (kind, text, full) = match answer {
        Answer::Value { text, full, .. } => (ResultKind::Value, text, full),
        Answer::Error { text, full } => (ResultKind::Error, text, full),
        Answer::None => (ResultKind::Note, tr("Done, no value").into(), String::new()),
        Answer::Nothing => (ResultKind::Note, tr("No value on this line").into(), String::new()),
    };
    LineResult { kind, text, full }
}

impl Workspace {
    pub(super) fn show_line_value(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ed = self.focused_editor(window, cx).filter(|e| !e.read(cx).is_field).or_else(|| self.active_editor().cloned());
        let Some(ed) = ed.filter(|e| e.read(cx).is_python()) else {
            self.status = tr("Values are shown in Python code").into();
            return cx.notify();
        };
        self.show_value_in(ed, cx);
    }

    /// The Alt+Enter entry, where the caret or the selection has code to run.
    pub(super) fn value_item(&self, ed: &Entity<Editor>, cx: &mut Context<Self>) -> Option<PopupItem> {
        ed.update(cx, |e, _| asked(e))?;
        let runs_in = if self.notebook_of(ed, cx).is_some() { tr("runs it in the notebook's kernel") } else { tr("runs it in the Python Console") };
        Some(PopupItem {
            label: tr(Action::ShowLineValue.info().title).into(),
            detail: runs_in.into(),
            hint: String::new(),
            target: Target::Intention(Box::new(Intent::ShowValue(ed.clone()))),
        })
    }

    pub(super) fn show_value_in(&mut self, ed: Entity<Editor>, cx: &mut Context<Self>) {
        let Some(Asked { code, line, after }) = ed.update(cx, |e, _| asked(e)) else {
            self.status = tr("No value on this line").into();
            return cx.notify();
        };
        let notebook = self.notebook_of(&ed, cx);
        self.last_value += 1;
        let to = ValueFor { editor: ed.downgrade(), request: self.last_value, chain: None };
        let running = LineResult { kind: ResultKind::Running, text: tr("Running…").into(), full: String::new() };
        ed.update(cx, |e, cx| e.show_result(after, to.request, running, cx));
        if let Some(nb) = notebook {
            if !nb.update(cx, |v, _| v.evaluate(to.request, &code)) {
                self.answer_value(to, Err(tr("The kernel is not running: run a cell first")), cx);
            }
            return;
        }
        // The console's input, a scratch without a file: their code has no lines to name.
        let file = ed.read(cx).path.as_ref().map(|p| p.strip_prefix(&self.root).unwrap_or(p).to_string_lossy().replace('\\', "/"));
        let snippet = Snippet { code, file: file.unwrap_or_else(|| "<console>".into()), line, value: Some(to) };
        self.python_console_queue(snippet, cx);
    }

    /// The answer for `to`, or why there is none.
    pub(super) fn answer_value(&mut self, to: ValueFor, answer: Result<Answer, &str>, cx: &mut Context<Self>) {
        if let Some(v) = &to.chain {
            return super::chain_ui::show(v, to.request, answer, cx);
        }
        let result = match answer {
            Ok(a) => result_of(a),
            Err(why) => LineResult { kind: ResultKind::Error, text: why.into(), full: String::new() },
        };
        let hidden = to.editor.update(cx, |e, cx| {
            e.answer_result(to.request, result, cx);
            e.result_behind_problem(to.request)
        });
        // An error: the editor is closed by now.
        if let Ok(Some(text)) = hidden {
            self.status = text.to_string();
            cx.notify();
        }
    }

    /// The kernel's answer to `request`, asked for in a cell of `nb`; None when it is gone.
    pub(super) fn kernel_value(&mut self, nb: &Entity<NotebookView>, request: u64, value: Option<&serde_json::Value>, cx: &mut Context<Self>) {
        let answer = value.map(Answer::parse).ok_or(tr("The kernel stopped"));
        if self.chains.iter().any(|c| c.0 == request) {
            return self.chain_answer(request, answer, cx);
        }
        // Not found: an edit or Esc came first.
        let Some((_, ed)) = nb.read(cx).code_cells().into_iter().find(|(_, e)| e.read(cx).waits_for_result(request)) else { return };
        self.answer_value(ValueFor { editor: ed.downgrade(), request, chain: None }, answer, cx);
    }

    /// An edit or Esc removed a value that was still being worked out: its code stops.
    pub(super) fn value_dropped(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) {
        if let Some(nb) = self.notebook_of(ed, cx) {
            return nb.update(cx, |v, cx| v.stop_evaluating(cx));
        }
        self.python_console_drop_value(ed, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_become_results() {
        let r = result_of(Answer::Value { text: "1".into(), full: "1 full".into(), printed: false });
        assert_eq!((r.kind, r.text.as_str(), r.full.as_str()), (ResultKind::Value, "1", "1 full"));
        assert_eq!(result_of(Answer::Error { text: "E".into(), full: "T".into() }).kind, ResultKind::Error);
        assert_eq!(result_of(Answer::None).kind, ResultKind::Note);
    }
}
