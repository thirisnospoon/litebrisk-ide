//! What a running Python program is doing (`⋮` of the Run window › Show Threads): the stacks of
//! its threads and asyncio tasks, looked at twice, in a tab of the Run window with links.

use super::menu_ui::Entry;
use super::{trace_ui, BottomTool, Workspace};
use crate::terminal_view::TracePaths;
use gpui::{ClipboardItem, Context, Pixels, Point, Window};
use i18n::{tr, trf};
use run::stacks::{self, Failure};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

/// Between the two looks.
const AGAIN: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Stacks {
    /// Threads tabs and the Run tabs whose programs they show, by their ids.
    tabs: HashMap<u64, u64>,
    /// A look goes on.
    pub looking: bool,
}

impl Workspace {
    /// Makes the program `cmd` starts able to answer.
    pub(super) fn threads_for(&self, cmd: &mut run::Command) {
        if settings::current().thread_stacks {
            if let Err(e) = stacks::attach(cmd) {
                eprintln!("litebrisk: the program cannot show its threads: {e}");
            }
        }
    }

    /// The Run tab Show Threads is about: the active one, or the one a Threads tab came from.
    fn threads_of(&self, cx: &gpui::App) -> Option<(u64, bool)> {
        let id = self.runs.panel.as_ref()?.read(cx).active_id()?;
        Some(self.stacks.tabs.get(&id).map_or((id, false), |run| (*run, true)))
    }

    /// Copy All: the text of the active Run tab.
    pub(super) fn copy_all_entry(&self, cx: &gpui::App) -> Entry {
        Entry::Item {
            label: tr("Copy All").into(),
            shortcut: String::new(),
            enabled: self.threads_of(cx).is_some(),
            run: Rc::new(|this, _, cx| {
                let text = this.runs.panel.as_ref().and_then(|p| {
                    let p = p.read(cx);
                    p.text_of(p.active_id()?)
                });
                if let Some(t) = text {
                    cx.write_to_clipboard(ClipboardItem::new_string(t.trim_end().to_string()));
                }
            }),
        }
    }

    /// What can be done about an error the program printed.
    pub(super) fn error_entries(&self, cx: &gpui::App) -> Vec<Entry> {
        let error = self.runs.panel.as_ref().is_some_and(|p| p.read(cx).error_source(None).is_some());
        let share = error.then(|| self.action_entry(tr("Share Error…"), keymap::Action::ShareError, true, false));
        let test = self.has_failed_call(cx).then(|| self.action_entry(tr("Create Test from This Crash"), keymap::Action::CreateCrashTest, true, false));
        share.into_iter().chain(test).chain([self.action_entry(tr("Analyze Stack Trace…"), keymap::Action::AnalyzeStackTrace, true, false)]).collect()
    }

    /// The `⋮` menu of the Run window.
    pub(super) fn open_run_more_menu(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let of = self.threads_of(cx);
        let running = of.is_some_and(|(id, _)| self.runs.panel.as_ref().is_some_and(|p| p.read(cx).running_process(id).is_some()));
        let look = if of.is_some_and(|o| o.1) { tr("Look Again") } else { tr("Show Threads") };
        let mut entries = self.error_entries(cx);
        entries.extend([Entry::Separator, self.action_entry(look, keymap::Action::ShowThreads, running && !self.stacks.looking, false), self.copy_all_entry(cx)]);
        self.open_menu(at, entries, cx);
    }

    pub(super) fn show_threads(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.threads_of(cx).map(|(id, _)| id) else {
            self.status = tr("Show Threads: no program is running in this tab of the Run window").into();
            return cx.notify();
        };
        self.show_threads_of(id, window, cx);
    }

    /// Whether the program of this Run tab can be asked (the Memory list has a button then).
    pub(super) fn can_show_threads(&self, run: u64, cx: &gpui::App) -> bool {
        self.runs.panel.as_ref().and_then(|p| p.read(cx).running_process(run)).is_some_and(|p| self.run_is_python(&p.cmd))
    }

    pub(super) fn show_threads_of(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(process) = self.runs.panel.as_ref().and_then(|p| p.read(cx).running_process(id)) else {
            self.status = tr("Show Threads: no program is running in this tab of the Run window").into();
            return cx.notify();
        };
        if !self.run_is_python(&process.cmd) {
            self.status = tr("Show Threads: only for Python programs that run on this computer").into();
            return cx.notify();
        }
        if std::mem::replace(&mut self.stacks.looking, true) {
            return;
        }
        self.status = trf("Looking at the threads of '{name}'…", &[("name", &process.name)]);
        // A launcher (`py`, `uv run`) is not the program's interpreter.
        let direct = process.cmd.program.file_stem().is_some_and(|s| s.to_string_lossy().to_lowercase().starts_with("python"));
        let python = if direct { None } else { self.interpreter(cx).map(|i| i.path) }.unwrap_or_else(|| process.cmd.program.clone());
        let (root, files, hook, timer) = (self.root.clone(), self.files.clone(), settings::current().thread_stacks, cx.background_executor().clone());
        let task = cx.background_executor().spawn(async move {
            let text = match stacks::look(&python, process.pid) {
                Ok(first) => {
                    timer.timer(AGAIN).await;
                    let second = stacks::look(&python, process.pid).ok();
                    stacks::report(&process.name, &first, second.as_deref(), &root)
                }
                Err(e) => why_not(&e, hook),
            };
            let known = files.map(|f| f.files.clone()).unwrap_or_default();
            let paths = trace_ui::resolve(&text, &root, &known);
            (text, paths)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (text, paths) = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.stacks.looking = false;
                this.threads_found(id, &text, paths, window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn threads_found(&mut self, run: u64, text: &str, paths: TracePaths, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.ensure_run_panel(window, cx);
        let tab = panel.update(cx, |p, cx| {
            cx.notify();
            let tab = p.open_places(tr("Threads"), text.trim_end(), paths);
            // The user's own code comes first.
            p.show_start();
            tab
        });
        self.stacks.tabs.insert(tab, run);
        self.bottom = Some(BottomTool::Run);
        self.status.clear();
        cx.notify();
    }
}

fn why_not(e: &Failure, hook: bool) -> String {
    match e {
        Failure::Ended => tr("The program has ended.").into(),
        Failure::NoAnswer => tr(
            "The program does not answer: it is inside native code (a C extension, a long call of a library) that holds Python's lock, \
             so no Python code of it can run, not even to say where it is. Python 3.14 and later can be read from outside also then.",
        )
        .into(),
        Failure::NoHook(version) if hook => trf(
            "This program does not have the hook that says what its threads do: it was started before the hook was switched on, or it runs Python with -I, -E or -S. Run it again from here. \
             Python {version} cannot be read from outside; 3.14 and later can.",
            &[("version", version)],
        ),
        Failure::NoHook(version) => trf(
            "Python {version} cannot be read from outside (3.14 and later can). Switch on Settings › Tools › Run › \
             Let running Python programs show their threads, and run the program again.",
            &[("version", version)],
        ),
        Failure::Other(error) => format!("{}\n{error}", tr("The program's threads could not be read.")),
    }
}
