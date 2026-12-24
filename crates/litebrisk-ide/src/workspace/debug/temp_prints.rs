//! Print Until the Program Ends: a line prints a value while the program runs, without a change
//! in the file. A debugger gets it as a logpoint, at any time; a plain run from its start
//! ([`run::prints`]). It is a breakpoint that is not stored and goes when the program ends.

use super::*;
use crate::editor::breakpoints::Temporary;
use i18n::tr;

#[derive(Default)]
pub struct Prints {
    /// The popup on a breakpoint was opened for this: its row comes first.
    pub first: bool,
    /// The prints each running tab of the Run window was started with.
    pub runs: HashMap<u64, Vec<u64>>,
    next: u64,
}

impl Workspace {
    /// Asks for the value to print at the caret's line: the selected text, or the name there.
    pub(super) fn ask_print(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.focused_editor(window, cx).or_else(|| self.active_editor().cloned()) else { return };
        if !ed.read(cx).can_debug() {
            self.status = tr("Breakpoints are for Python, JavaScript and TypeScript files").into();
            return;
        }
        let line = ed.read(cx).caret_line_col().0;
        let value = {
            let e = ed.read(cx);
            let selected = e.buffer.selected_text();
            if selected.trim().is_empty() || selected.contains('\n') {
                let (_, col) = e.caret_line_col();
                let text = e.buffer.line(line);
                // The caret can stand right after the name.
                hover_expression(&text, col).or_else(|| hover_expression(&text, col.checked_sub(1)?)).unwrap_or_default()
            } else {
                selected
            }
        };
        self.edit_breakpoint(ed, line, cx);
        self.debugs.prints.first = true;
        if let Some(p) = self.popup.as_mut() {
            p.query = value;
        }
        self.refresh_popup();
    }

    pub(in crate::workspace) fn print_until_end(&mut self, ed: &Entity<Editor>, line: usize, typed: &str, cx: &mut Context<Self>) {
        self.debugs.prints.next += 1;
        let (id, log) = (self.debugs.prints.next, run::prints::message(typed));
        let before = ed.read(cx).breakpoint_list().into_iter().find(|(l, _)| *l == line).and_then(|(_, b)| b.ended(None));
        let print = Breakpoint { log: Some(log), temporary: Some(Temporary { id, before: before.map(Box::new) }), ..Breakpoint::new(None) };
        ed.update(cx, |e, cx| e.update_breakpoint(line, |b| *b = print, cx));
        self.status = if self.any_debug_live(cx) { tr("Printed in the debugger console until the program ends").into() } else { tr("Printed in the next run, until it ends").into() };
    }

    /// The program `cmd` starts prints the values asked for; their ids.
    pub(in crate::workspace) fn prints_for(&self, cmd: &mut run::Command, cx: &gpui::App) -> Vec<u64> {
        if !self.run_is_python(cmd) || self.debugs.breakpoints.read(cx).muted {
            return Vec::new();
        }
        let (mut ids, mut prints) = (Vec::new(), Vec::new());
        for (path, list) in self.all_breakpoints(cx) {
            for (line, b) in list.into_iter().filter(|(_, b)| b.enabled) {
                if let (Some(t), Some(message)) = (&b.temporary, b.log) {
                    ids.push(t.id);
                    prints.push(run::prints::Print { path: path.clone(), line, message });
                }
            }
        }
        if prints.is_empty() {
            return ids;
        }
        match run::prints::attach(cmd, &prints) {
            Ok(()) => ids,
            Err(e) => {
                eprintln!("litebrisk: the program cannot print the temporary values: {e}");
                Vec::new()
            }
        }
    }

    /// The program ended: so do its prints (all of them without a list).
    pub(in crate::workspace) fn end_prints(&mut self, ids: Option<&[u64]>, cx: &mut Context<Self>) {
        for ed in self.debug_editors(cx) {
            ed.update(cx, |e, cx| e.end_temporary(ids, cx));
        }
        let stored = &mut self.debugs.breakpoints.as_mut(cx).stored;
        *stored = std::mem::take(stored).into_iter().filter_map(|b| Some(StoredBp { bp: b.bp.ended(ids)?, path: b.path, line: b.line })).collect();
    }
}
