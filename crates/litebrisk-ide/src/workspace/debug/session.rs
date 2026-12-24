//! Debug sessions: start, attach, stop, stepping, adapter events, Smart Step Into and Attach to Process.

use super::*;
use crate::ui_kit::OneLine as _;
use crate::workspace::install_offer_ui::Then;
use i18n::{tr, trf};
use run::ssh::SshInterpreter;

impl Workspace {
    pub(in crate::workspace) fn debug_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use Action as A;
        match action {
            A::ToggleBreakpoint => self.toggle_breakpoint_here(window, cx),
            A::PrintUntilEnd => self.ask_print(window, cx),
            A::ViewBreakpoints => self.open_bp_dialog(cx),
            A::StopAllDebugSessions => self.stop_all_debug(cx),
            A::MuteBreakpoints => self.toggle_mute_breakpoints(cx),
            A::SmartStepInto => self.smart_step_into(cx),
            A::AttachToProcess => self.debug.update(cx, |d, cx| d.list_processes(cx)),
            A::SetNextStatement => {
                let Some(ed) = self.focused_editor(window, cx).or_else(|| self.active_editor().cloned()) else { return true };
                let line = ed.read(cx).caret_line_col().0;
                self.set_next_statement(ed, line, cx);
            }
            A::Debug => {
                self.reload_runs(cx);
                let cfg = self.runs.file.selected_config().cloned().or_else(|| self.context_config(window, cx));
                match cfg {
                    Some(cfg) => self.start_debug(cfg, window, cx),
                    None => self.status = tr("Nothing to debug: open a Python file or select a configuration").into(),
                }
            }
            A::DebugContext => {
                if let Some(nb) = self.focused_notebook(window, cx) {
                    nb.update(cx, |v, cx| v.debug_selected(window, cx));
                    return true;
                }
                let Some(ctx) = self.context_config(window, cx) else {
                    self.status = tr("Debug: open a Python file first").into();
                    return true;
                };
                self.launch_context(ctx, true, window, cx);
            }
            A::Resume | A::StepOver | A::StepInto | A::StepIntoMyCode | A::StepOut | A::RunToCursor | A::ForceStepOver | A::ForceRunToCursor => {
                let Some(thread) = self.debug.read(cx).paused_thread() else {
                    self.status = tr("The debugger is not paused").into();
                    return true;
                };
                let command = match action {
                    A::StepOver | A::ForceStepOver => "next",
                    // debugpy runs with justMyCode: Step Into never enters library code.
                    A::StepInto | A::StepIntoMyCode => "stepIn",
                    A::StepOut => "stepOut",
                    _ => "continue",
                };
                if matches!(action, A::ForceStepOver | A::ForceRunToCursor) {
                    // The user's breakpoints leave the debugger until the next stop.
                    if let Some(s) = self.debug.as_mut(cx).session.as_mut() {
                        s.force = true;
                    }
                    self.send_all_breakpoints(&self.debug.clone(), cx);
                }
                if matches!(action, A::RunToCursor | A::ForceRunToCursor) {
                    let Some(ed) = self.focused_editor(window, cx).or_else(|| self.active_editor().cloned()) else { return true };
                    let (path, line) = (self.debug_path(&ed, cx), ed.read(cx).caret_line_col().0);
                    let Some(path) = path else { return true };
                    if let Some(s) = self.debug.as_mut(cx).session.as_mut() {
                        s.temp = Some((path.clone(), line));
                    }
                    self.send_breakpoints_to(&self.debug.clone(), &path, cx);
                }
                self.debug.update(cx, |d, cx| d.go_on(command, json!({"threadId": thread}), cx));
            }
            A::Stop if self.any_debug_live(cx) => {
                if let Some(d) = self.debug_to_stop(cx).cloned() {
                    d.update(cx, |d, cx| d.stop(cx));
                }
            }
            A::PauseProgram => {
                if self.debug.read(cx).state() != Some(State::Running) {
                    self.status = tr("Pause: the program is not running").into();
                    return true;
                }
                self.debug.update(cx, |d, cx| d.pause(cx));
            }
            A::AddToWatches => {
                // The selection or the word at the caret; nothing there: type one in.
                let text = self.active_editor().map(|ed| {
                    let e = ed.read(cx);
                    let sel = e.buffer.selected_text();
                    if sel.trim().is_empty() {
                        e.buffer.slice(e.buffer.word_range_at(e.buffer.primary().head))
                    } else {
                        sel
                    }
                });
                let text = text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty() && !t.contains('\n'));
                self.debug.as_mut(cx).tab = DebugTab::Debugger;
                self.bottom = Some(BottomTool::Debug);
                match text {
                    Some(t) if self.focused_editor(window, cx).is_some() => self.debug.update(cx, |d, cx| d.add_watch(t, cx)),
                    _ => self.debug.as_mut(cx).edit = Some(VarEdit { target: EditTarget::NewWatch, text: String::new() }),
                }
                window.focus(&self.debug.read(cx).focus.clone());
            }
            A::RerunDebug if self.debug.read(cx).cell.is_some() => {
                if let Some(c) = self.debug.read(cx).cell.clone() {
                    let _ = c.notebook.update(cx, |v, cx| v.debug_uid(c.uid, cx));
                }
            }
            A::RerunDebug => match (self.debug.read(cx).last.clone(), self.debug.read(cx).last_attach.clone()) {
                (Some(cfg), _) => {
                    let repeat = self.debug.read(cx).last_repeat.clone();
                    self.start_debug_as(cfg, DebugHow { tab: Some(self.debug.downgrade()), repeat, ..Default::default() }, window, cx);
                }
                (None, Some((pid, label))) => self.reattach(pid, label, cx),
                (None, None) => self.status = tr("Rerun: nothing has been debugged yet").into(),
            },
            A::EvaluateExpression => {
                if self.debug.read(cx).paused_thread().is_none() {
                    self.status = tr("Evaluate: the debugger is not paused").into();
                    return true;
                }
                // The selection or the word at the caret goes into the console's input.
                if let Some(ed) = self.active_editor() {
                    let e = ed.read(cx);
                    let sel = e.buffer.selected_text();
                    let t = if sel.trim().is_empty() {
                        let r = e.buffer.word_range_at(e.buffer.primary().head);
                        e.buffer.slice(r)
                    } else {
                        sel
                    };
                    self.debug.as_mut(cx).input = t.trim().to_string();
                }
                self.debug.as_mut(cx).tab = DebugTab::Console;
                self.bottom = Some(BottomTool::Debug);
                window.focus(&self.debug.read(cx).focus.clone());
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    /// Debug a configuration (also pytest ones: a file, a folder or `file::test`).
    pub(in crate::workspace) fn start_debug(&mut self, cfg: RunConfig, window: &mut Window, cx: &mut Context<Self>) {
        self.start_debug_as(cfg, DebugHow::default(), window, cx);
    }

    pub(in crate::workspace) fn start_debug_as(&mut self, cfg: RunConfig, how: DebugHow, window: &mut Window, cx: &mut Context<Self>) {
        if !self.require_trust(cx) {
            return;
        }
        if cfg.kind == run::RunKind::Compound {
            return self.debug_compound(&cfg, window, cx);
        }
        if cfg.kind == run::RunKind::JsDebug {
            return self.start_browser_debug(cfg, how, window, cx);
        }
        if cfg.kind.is_js_tests() {
            return self.start_node_debug(cfg, how, window, cx);
        }
        let remote = self.ssh_for(&cfg, cx);
        if remote.is_none() && self.remote_blocks(&cfg, tr("Debugging"), cx) {
            return;
        }
        if self.before_launch(&cfg, crate::workspace::before_launch_ui::Then::Debug(how.clone()), window, cx) {
            return;
        }
        self.save_all(cx);
        let python = match (&remote, &cfg.interpreter) {
            (Some(r), _) => Some(PathBuf::from(&r.python)),
            (None, Some(p)) => Some(run::resolve(&self.root, p)),
            (None, None) => self.interpreter(cx).map(|i| i.path),
        };
        let Some(python) = python else {
            self.show_toast(tr("No Python interpreter configured: create a .venv or install Python").into(), true, cx);
            return;
        };
        // pytest runs as `-m pytest <targets>` (a file, a folder or `file::test`); without the
        // Run window's reporting plugin its output is plain text in the console.
        if !self.env_files_ok(&cfg, cx) {
            return;
        }
        let mut cmd = run::build(&self.root, &cfg, &python);
        if remote.is_none() {
            self.plots_for(&mut cmd, cx);
            self.requests_for(&cfg, &mut cmd, window, cx);
        }
        let mut launch = launch_for(&cmd);
        if let Some(r) = &remote {
            // The same launch, as the host sees it: its paths and environment.
            let map = |s: &str| run::ssh::to_remote(&self.root, &r.remote_root, s);
            launch.target = map(&launch.target);
            launch.args = launch.args.iter().map(|a| map(a)).collect();
            launch.cwd = PathBuf::from(map(&cmd.cwd.to_string_lossy()));
            launch.env = run::ssh::remote_env(&self.root, r, &cmd.env);
        }
        let name = cfg.name.clone();
        let session = self.debug_tab_for(&cfg, &how, window, cx);
        self.status = trf("Debugging '{name}'", &[("name", &name)]);
        let intro = match &remote {
            Some(r) => trf("{command} (on {host})", &[("command", &cmd.display()), ("host", &run::ssh::place(&r.host))]),
            None => cmd.display(),
        };
        session.update(cx, |d, cx| {
            d.cwd = if remote.is_some() { self.root.clone() } else { launch.cwd.clone() };
            let then = Then::Debug(vec![(cfg, how)]);
            d.start(Adapter::Python(python), remote, name, intro, ("launch", dap::launch_args(&launch)), Some(then), cx);
        });
        cx.notify();
    }

    /// The session a configuration is being debugged in.
    pub(in crate::workspace) fn live_debug_of(&self, name: &str, cx: &gpui::App) -> Option<Entity<DebugModel>> {
        let of = |d: &DebugModel| d.is_live() && d.last.as_ref().is_some_and(|l| l.name == name);
        self.debugs.list.iter().find(|d| of(d.read(cx))).cloned()
    }

    /// [`Self::live_debug_of`] when the program answers its requests itself, as `cfg` has it.
    pub(in crate::workspace) fn debugged_without_reloader(&self, cfg: &RunConfig, cx: &gpui::App) -> Option<Entity<DebugModel>> {
        self.live_debug_of(&cfg.name, cx).filter(|d| d.read(cx).last.as_ref().is_some_and(|l| l.parameters == cfg.parameters))
    }

    /// The tab a configuration is debugged in, which remembers it for Rerun.
    fn debug_tab_for(&mut self, cfg: &RunConfig, how: &DebugHow, window: &mut Window, cx: &mut Context<Self>) -> Entity<DebugModel> {
        let same = |d: &DebugModel| d.last.as_ref().is_some_and(|l| l.name == cfg.name) && !(cfg.allow_multiple && d.is_live());
        let session = self.debug_tab(how, same, window, cx);
        let mut d = session.as_mut(cx);
        d.last = Some(cfg.clone());
        d.last_attach = None;
        d.last_repeat = how.repeat.clone();
        d.hunted = how.repeat.clone();
        drop(d);
        session
    }

    /// A JavaScript Debug configuration: the page in Chrome or Edge, debugged through the
    /// DevTools protocol (dap::cdp) in the same Debug window.
    fn start_browser_debug(&mut self, cfg: RunConfig, how: DebugHow, window: &mut Window, cx: &mut Context<Self>) {
        if self.before_launch(&cfg, crate::workspace::before_launch_ui::Then::Debug(how.clone()), window, cx) {
            return;
        }
        self.save_all(cx);
        let url = cfg.target.trim().to_string();
        let browser = cfg.interpreter.clone().unwrap_or_default();
        let args = dap::cdp::launch_args(&url, &browser, &self.root);
        let name = cfg.name.clone();
        let session = self.debug_tab_for(&cfg, &how, window, cx);
        self.status = trf("Debugging '{name}' in the browser", &[("name", &name)]);
        let root = self.root.clone();
        session.update(cx, |d, cx| {
            d.cwd = root;
            d.start(Adapter::Browser, None, name, trf("Opening {url}", &[("url", &url)]), ("launch", args), None, cx);
        });
        cx.notify();
    }

    /// Debug Vitest / Jest tests: Node.js under the inspector, through the same in-process
    /// adapter as browser debugging.
    fn start_node_debug(&mut self, cfg: RunConfig, how: DebugHow, window: &mut Window, cx: &mut Context<Self>) {
        if self.before_launch(&cfg, crate::workspace::before_launch_ui::Then::Debug(how.clone()), window, cx) {
            return;
        }
        if !self.env_files_ok(&cfg, cx) {
            return;
        }
        self.save_all(cx);
        let cmd = dap::cdp::node::free_port().map_err(|e| e.to_string()).and_then(|port| run::jstest::debug_command(&self.root, &cfg, port).map(|c| (c, port)));
        let (cmd, port) = match cmd {
            Ok(c) => c,
            Err(e) => {
                self.show_toast(e, true, cx);
                return;
            }
        };
        let args = dap::cdp::node_launch_args(&cmd.program, &cmd.args, &cmd.cwd, &cmd.env, port, &self.root);
        let name = cfg.name.clone();
        let runner = if cfg.kind == run::RunKind::Jest { "Jest" } else { "Vitest" };
        let session = self.debug_tab_for(&cfg, &how, window, cx);
        self.status = trf("Debugging '{name}' with {runner}", &[("name", &name), ("runner", runner)]);
        session.update(cx, |d, cx| {
            d.cwd = cmd.cwd.clone();
            d.start(Adapter::Browser, None, name, trf("Starting {runner}", &[("runner", runner)]), ("launch", args), None, cx);
        });
        cx.notify();
    }

    /// A link in the console, or a breakpoint's line: the file at that 1-based line.
    pub(in crate::workspace) fn open_console_link(&mut self, path: &Path, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.open_file(path, window, cx);
        if let Some(ed) = self.active_editor().cloned() {
            ed.update(cx, |e, cx| e.go_to_line(line.saturating_sub(1), cx));
        }
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// Shift+F7: the calls on the stop line (read from its editor, or the file on disk).
    pub(super) fn smart_step_into(&mut self, cx: &mut Context<Self>) {
        let d = self.debug.read(cx);
        let (Some(_), Some(f)) = (d.paused_thread(), d.frames.get(d.frame).cloned()) else {
            self.status = tr("The debugger is not paused").into();
            return;
        };
        let stmt = f.path.clone().and_then(|p| {
            let lines: Vec<String> = match self.editors().find(|e| e.read(cx).path.as_ref() == Some(&p)) {
                Some(ed) => {
                    let b = &ed.read(cx).buffer;
                    (f.line..(f.line + 30).min(b.len_lines())).map(|l| b.line(l)).collect()
                }
                None => std::fs::read_to_string(&p).ok()?.lines().skip(f.line).take(30).map(String::from).collect(),
            };
            Some(statement_text(&lines, 0))
        });
        self.debug.update(cx, |d, cx| d.smart_step_into(stmt, cx));
    }

    /// Jump to Cursor / a dragged execution arrow, in this editor's file.
    pub(in crate::workspace) fn set_next_statement(&mut self, ed: Entity<Editor>, line: usize, cx: &mut Context<Self>) {
        if self.debug.read(cx).paused_thread().is_none() {
            self.status = tr("Jump to Cursor: the debugger is not paused").into();
            return;
        }
        let Some(path) = self.debug_path(&ed, cx) else { return };
        self.debug.update(cx, |d, cx| d.set_next_statement(path, line, cx));
    }

    /// Ctrl+F2: does it stop a debug session rather than a run?
    /// The focused window decides (Debug or Run), else the one started last.
    pub(in crate::workspace) fn stop_targets_debug(&self, window: &Window, cx: &gpui::App) -> bool {
        let Some(debug) = self.debug_to_stop(cx) else { return false };
        let Some(panel) = self.runs.panel.as_ref().filter(|p| p.read(cx).is_running()) else { return true };
        if self.debug.read(cx).focus.contains_focused(window, cx) {
            return true;
        }
        if gpui::Focusable::focus_handle(panel.read(cx), cx).contains_focused(window, cx) {
            return false;
        }
        match (debug.read(cx).started, panel.read(cx).last_started_running()) {
            (Some(d), Some(r)) => d >= r,
            _ => true,
        }
    }

    /// Rerun after an Attach: the same process again if it still runs.
    pub(in crate::workspace) fn reattach(&mut self, pid: u32, label: String, cx: &mut Context<Self>) {
        self.debug.update(cx, |d, cx| d.reattach(pid, label, cx));
    }

    /// debugpy's adapter (with the project interpreter) injects itself into `pid`.
    pub(super) fn attach_to_process(&mut self, pid: u32, label: String, window: &mut Window, cx: &mut Context<Self>) {
        // The adapter runs with the project's interpreter.
        if !self.require_trust(cx) {
            return;
        }
        let Some(python) = self.interpreter(cx).map(|i| i.path) else {
            self.show_toast(tr("No Python interpreter configured: create a .venv or install Python").into(), true, cx);
            return;
        };
        let session = self.debug_tab(&DebugHow::default(), |d| d.last_attach.as_ref().is_some_and(|(p, _)| *p == pid), window, cx);
        {
            let mut d = session.as_mut(cx);
            d.last = None;
            d.last_repeat = None;
            d.hunted = None;
            d.last_attach = Some((pid, label.clone()));
        }
        self.status = trf("Attaching to process {pid}", &[("pid", &pid.to_string())]);
        let intro = trf("Attaching to {process}", &[("process", &label)]);
        let req = ("attach", dap::attach_args(pid, true));
        session.update(cx, |d, cx| d.start(Adapter::Python(python), None, format!("pid {pid}"), intro, req, Some(Then::Attach(pid, label)), cx));
        cx.notify();
    }

    pub(in crate::workspace) fn chooser_key(&mut self, e: &gpui::KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.debug.update(cx, |d, cx| d.chooser_key(e, cx));
    }

    pub(in crate::workspace) fn render_chooser(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        self.debug.update(cx, |d, cx| d.render_chooser(cx))
    }
}

impl DebugModel {
    /// A console link: `File "x.py", line N` (relative to the session's directory).
    pub(super) fn console_link(&self, path: &str, line: usize) -> Option<(PathBuf, usize)> {
        let local = self.remote.as_ref().and_then(|m| m.to_local(path));
        let p = PathBuf::from(local.as_deref().unwrap_or(path));
        let p = if p.is_absolute() { p } else { self.cwd.join(p) };
        p.is_file().then_some((p, line))
    }

    /// Send a request; an error reply goes to the status bar (a refused step, a stale thread).
    pub(super) fn request(&self, command: &'static str, args: Value, cx: &mut Context<Self>) {
        let Some(s) = &self.session else { return };
        let reply = s.client.request(command, args);
        cx.spawn(async move |this, cx| {
            // A dropped reply means the adapter went away: the session's end says so.
            if let Ok(Err(e)) = reply.await {
                let _ = this.update(cx, |_, cx| {
                    cx.emit(DebugEvent::Status(trf("Debugger: {command} failed: {error}", &[("command", command), ("error", &e.to_string())])))
                });
            }
        })
        .detach();
    }

    /// A step or Resume the user asked for.
    pub(super) fn go_on(&mut self, command: &'static str, args: Value, cx: &mut Context<Self>) {
        match self.told() {
            None => self.request(command, args, cx),
            Some(told) => {
                let gen = self.gen;
                cx.spawn(async move |this, cx| {
                    told.await;
                    let _ = this.update(cx, |this, cx| {
                        if this.gen == gen {
                            this.request(command, args, cx);
                        }
                    });
                })
                .detach();
            }
        }
        self.set_running(cx);
        self.commanded = Some((std::time::Instant::now(), command != "continue"));
        cx.emit(DebugEvent::Resumed);
    }

    fn set_running(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.session.as_mut() {
            if s.state != State::Ended {
                s.state = State::Running;
            }
        }
        self.frames.clear();
        self.threads.clear();
        self.threads_open = false;
        self.waiting = None;
        self.idle_watches();
        self.exception = None;
        self.value_change = None;
        self.clear_marks(cx);
        cx.emit(DebugEvent::StaleDataViews(tr("Running: rows of the last stop").into()));
    }

    pub(super) fn clear_marks(&mut self, cx: &mut Context<Self>) {
        cx.emit(DebugEvent::ClearMarks(std::mem::take(&mut self.marked)));
    }

    /// Pause Program: debugpy pauses all threads; the main one is asked.
    pub(super) fn pause(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &self.session else { return };
        let client = s.client.clone();
        let threads = client.request("threads", json!({}));
        cx.spawn(async move |this, cx| {
            let list = match threads.await {
                Ok(Ok(v)) => v.get("threads").and_then(Value::as_array).cloned().unwrap_or_default(),
                _ => Vec::new(),
            };
            let main = list.iter().find(|t| t.get("name").and_then(Value::as_str) == Some("MainThread")).or(list.first());
            let id = main.and_then(|t| t.get("id")).and_then(Value::as_i64).unwrap_or(0);
            if let Ok(Err(e)) = client.request("pause", json!({"threadId": id})).await {
                let _ = this.update(cx, |this, cx| {
                    this.info(trf("Cannot pause: {error}", &[("error", &e.to_string())]));
                    cx.notify();
                });
            }
        })
        .detach();
        cx.emit(DebugEvent::Status(tr("Pausing…").into()));
    }

    /// Start debugpy's adapter for `python`, then `req` (launch or attach) as session `name`.
    /// Without debugpy, `then` is what an install starts again (None: nothing to offer). With an SSH interpreter the
    /// project is uploaded, the bundled debugpy goes to the host once, and the adapter runs
    /// there over `ssh`, its paths mapped to the project's.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn start(
        &mut self,
        adapter: Adapter,
        remote: Option<SshInterpreter>,
        name: String,
        intro: impl Into<String>,
        req: (&'static str, Value),
        then: Option<Then>,
        cx: &mut Context<Self>,
    ) {
        if !matches!(adapter, Adapter::Kernel(_)) {
            self.cell = None;
            self.cell_names.clear();
        }
        self.name = name.clone();
        self.exception = None;
        self.console.clear();
        self.console_changed(false);
        self.frames.clear();
        self.histories.clear();
        self.idle_watches();
        self.tab = DebugTab::Console;
        self.info(intro);
        let root = self.root.clone();
        self.gen += 1;
        self.pending = true;
        self.started = Some(std::time::Instant::now());
        let gen = self.gen;
        self.remote = remote.as_ref().map(|r| dap::PathMap { local: root.clone(), remote: r.remote_root.clone() });
        if let Some(r) = &remote {
            self.info(crate::workspace::ssh_ui::preparing(&r.host, &root, &r.remote_root));
        }
        cx.spawn(async move |this, cx| {
            let started = match remote {
                Some(r) => {
                    let task = cx.background_executor().spawn(async move { start_remote(&root, &r) });
                    Ok(task.await)
                }
                None => match adapter.clone() {
                    Adapter::Browser => Ok(dap::cdp::start().map_err(|e| trf("cannot start the browser debugger: {error}", &[("error", &e.to_string())]))),
                    Adapter::Kernel(port) => Ok(cx
                        .background_executor()
                        .spawn(async move { Client::connect(port) })
                        .await
                        .map_err(|e| trf("cannot reach the debugger in the kernel: {error}", &[("error", &e.to_string())]))),
                    Adapter::Python(python) => {
                        let adapter = cx.background_executor().spawn(async move { dap::adapter_command(&python) }).await;
                        adapter.map(|a| {
                            Client::start(&a.program, &a.args, &root, &[]).map_err(|e| trf("cannot start debugpy: {error}", &[("error", &e.to_string())]))
                        })
                    }
                },
            };
            let _ = this.update(cx, |this, cx| {
                if this.gen != gen {
                    // Stopped (or started again) while debugpy was starting.
                    if let Ok(Ok((client, _))) = &started {
                        client.kill();
                    }
                    return;
                }
                this.pending = false;
                match started {
                    Err(missing) => {
                        this.info(missing.to_string());
                        let (Adapter::Python(python), Some(then)) = (adapter, then) else { return };
                        cx.emit(DebugEvent::OfferDebugpy(missing.to_string(), python, Box::new(then)));
                    }
                    Ok(Err(e)) => {
                        this.info(e.clone());
                        cx.emit(DebugEvent::Toast(e, true));
                        this.cell_stopped(cx);
                    }
                    Ok(Ok((client, events))) => this.attach_session(client, events, name, req, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// A started adapter becomes the session: initialize, then `req` (launch or attach).
    fn attach_session(
        &mut self,
        client: Arc<Client>,
        mut events: futures::channel::mpsc::UnboundedReceiver<Event>,
        name: String,
        req: (&'static str, Value),
        cx: &mut Context<Self>,
    ) {
        let task = cx.spawn(async move |this, cx| {
            while let Some(ev) = events.next().await {
                if this.update(cx, |this, cx| this.adapter_event(ev, cx)).is_err() {
                    break;
                }
            }
        });
        let attached = req.0 == "attach";
        self.session =
            Some(Session { client: client.clone(), name, state: State::Starting, _events: task, temp: None, force: false, exit_code: None, attached });
        cx.spawn(async move |this, cx| {
            let init = client.request("initialize", dap::initialize_args()).await;
            let err = match init {
                Ok(Ok(_)) => None,
                Ok(Err(e)) => Some(e),
                Err(_) => Some(tr("no reply").to_string()),
            };
            if let Some(e) = err {
                let _ = this.update(cx, |this, cx| {
                    this.info(trf("The debugger did not start: {error}", &[("error", &e.to_string())]));
                    cx.notify();
                });
                return;
            }
            let (command, args) = req;
            let res = client.request(command, args).await;
            if let Ok(Err(e)) = res {
                let _ = this.update(cx, |this, cx| {
                    this.info(trf("Cannot {command}: {error}", &[("command", command), ("error", &e.to_string())]));
                    this.end_session(cx);
                    this.cell_stopped(cx);
                    cx.notify();
                });
            } else {
                let _ = this.update(cx, |this, cx| {
                    if let Some(c) = this.cell.clone() {
                        cx.emit(DebugEvent::CellAttached(c));
                    }
                });
            }
        })
        .detach();
    }

    pub(in crate::workspace) fn stop(&mut self, cx: &mut Context<Self>) {
        let detached = self.cell.is_none() && self.session.as_ref().is_some_and(|s| s.attached && s.state != State::Ended);
        self.disconnect(self.cell.clone(), cx);
        self.info(if detached { tr("Detached: the process keeps running") } else { tr("Stopped") });
        self.end_session(cx);
    }

    /// The debugged cell finished: the debugger leaves the kernel.
    pub(super) fn cell_finished(&mut self, cx: &mut Context<Self>) {
        self.disconnect(None, cx);
        self.info(tr("The cell finished"));
        self.end_session(cx);
        cx.notify();
    }

    /// The debugger could not attach: the notebook lets the cell go.
    fn cell_stopped(&self, cx: &mut Context<Self>) {
        if let Some(c) = self.cell.clone() {
            cx.emit(DebugEvent::CellStopped(c));
        }
    }

    /// Ends the connection to the adapter. `cell` is interrupted after it: until then the
    /// debugger may hold it at a breakpoint.
    fn disconnect(&mut self, cell: Option<DebuggedCell>, cx: &mut Context<Self>) {
        self.gen += 1;
        self.pending = false;
        if self.session.as_ref().is_some_and(|s| s.attached && s.state != State::Ended) {
            self.drop_value_stops(cx);
        }
        if let Some(s) = self.session.as_ref().filter(|s| s.state != State::Ended) {
            let (client, attached) = (s.client.clone(), s.attached);
            // Only a program that runs on needs to have heard it.
            let told = self.told().filter(|_| attached);
            cx.spawn(async move |this, cx| {
                let end = async {
                    if let Some(t) = told {
                        t.await;
                    }
                    let _ = client.request("disconnect", json!({"terminateDebuggee": !attached})).await;
                };
                let _ = futures::future::select(Box::pin(end), cx.background_executor().timer(std::time::Duration::from_secs(2))).await;
                client.kill();
                if let Some(c) = cell {
                    let _ = this.update(cx, |_, cx| cx.emit(DebugEvent::CellStopped(c)));
                }
            })
            .detach();
        } else if let Some(c) = cell {
            cx.emit(DebugEvent::CellStopped(c));
        }
    }

    fn end_session(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.session.as_mut() {
            s.state = State::Ended;
        }
        self.frames.clear();
        self.threads.clear();
        self.threads_open = false;
        self.idle_watches();
        self.edit = None;
        self.exception = None;
        self.value_change = None;
        self.value_stops.clear();
        self.waiting = None;
        self.commanded = None;
        self.verified.clear();
        self.hunted = None;
        self.clear_marks(cx);
        cx.emit(DebugEvent::StaleDataViews(tr("The debug session ended").into()));
        cx.emit(DebugEvent::Ended);
    }

    /// After `DebugEvent::Initialized` and the breakpoints: the exception breakpoints, then
    /// the program runs.
    pub(super) fn configure(&mut self, cx: &mut Context<Self>) {
        self.send_exception_breakpoints(cx);
        self.request("configurationDone", json!({}), cx);
        if let Some(s) = self.session.as_mut() {
            s.state = State::Running;
        }
    }

    /// The exit code, and in words what it says when it says anything.
    fn exit_text(&self, code: i64) -> String {
        // An adapter may report Windows' statuses without a sign.
        let code = code as i32;
        let end = crate::terminal_view::finished(code);
        match run::exit::meaning(code, run::exit::Codes::on(self.remote.is_some()), run::RunKind::Python) {
            Some(m) => format!("{end}\n{}", crate::terminal_view::words(m)),
            None => end,
        }
    }

    fn adapter_event(&mut self, ev: Event, cx: &mut Context<Self>) {
        let Event::Dap { event, body } = ev else {
            if self.state().is_some_and(|s| s != State::Ended) {
                let code = self.session.as_ref().and_then(|s| s.exit_code);
                self.info(match code {
                    Some(c) => self.exit_text(c),
                    None => tr("Debugger disconnected").into(),
                });
                self.not_repeated(code, cx);
                self.program_ended(cx);
                self.end_session(cx);
            }
            cx.notify();
            return;
        };
        match event.as_str() {
            // The breakpoints live in the editors: the workspace sends them, then `configure`.
            "initialized" => cx.emit(DebugEvent::Initialized),
            "output" => {
                let cat = body.get("category").and_then(Value::as_str).unwrap_or("console");
                let text = body.get("output").and_then(Value::as_str).unwrap_or("");
                match cat {
                    "stdout" => self.print(text, Line::Out),
                    "stderr" => self.print(text, Line::Err),
                    "telemetry" | "important" => {}
                    _ => self.print(text, Line::Info),
                }
            }
            "stopped" => {
                let thread = body.get("threadId").and_then(Value::as_i64).unwrap_or(1);
                let exception = (body.get("reason").and_then(Value::as_str) == Some("exception"))
                    .then(|| body.get("text").or_else(|| body.get("description")).and_then(Value::as_str).unwrap_or("exception").to_string());
                match self.hunted.clone() {
                    Some(repeat) if exception.is_some() => self.check_failure(thread, exception, repeat, cx),
                    None if exception.is_some() && self.breakpoints.read(cx).ignores_libraries() => self.check_library(thread, exception, cx),
                    _ => self.stopped(thread, exception, cx),
                }
            }
            "continued" => self.set_running(cx),
            "exited" => {
                if let Some(s) = self.session.as_mut() {
                    s.exit_code = body.get("exitCode").and_then(Value::as_i64);
                }
            }
            "terminated" => {
                let code = self.session.as_ref().and_then(|s| s.exit_code);
                if self.state() != Some(State::Ended) {
                    self.info(match code {
                        Some(c) => format!("\n{}", self.exit_text(c)),
                        None => format!("\n{}", tr("Process finished")),
                    });
                    self.not_repeated(code, cx);
                    self.program_ended(cx);
                    // After Stop the adapter is told already, and may be gone.
                    self.request("disconnect", json!({}), cx);
                }
                self.end_session(cx);
            }
            _ => {}
        }
        cx.notify();
    }

    /// Ignore library files: goes on when the project's code did not raise the exception.
    fn check_library(&mut self, thread: i64, exception: Option<String>, cx: &mut Context<Self>) {
        let Some(s) = &self.session else { return };
        let client = s.client.clone();
        let gen = self.gen;
        cx.spawn(async move |this, cx| {
            let ask = async {
                let info = client.request("exceptionInfo", json!({"threadId": thread})).await.ok()?.ok()?;
                if info.get("breakMode").and_then(Value::as_str) != Some("always") {
                    return None;
                }
                let frames = client.request("stackTrace", json!({"threadId": thread, "levels": 1})).await.ok()?.ok()?;
                let frame = dap::parse_frames(&frames).first()?.id;
                let args = json!({"expression": exceptions::RAISED, "frameId": frame, "context": "clipboard"});
                let reply = client.request("evaluate", args).await.ok()?.ok()?;
                exceptions::raised(&dap::parse_evaluate(&reply).0)
            };
            let raised = ask.await;
            let _ = this.update(cx, |this, cx| {
                if this.gen != gen || this.state().is_none_or(|s| s == State::Ended) {
                    return;
                }
                // Without a word about it, better to stop once too often.
                let library = raised.is_some_and(|r| !this.is_own_file(&r.file) && {
                    let b = this.breakpoints.read(cx);
                    !exceptions::stops_in_libraries(b.exc_raised.then_some(b.exc_ignore_libraries), &b.exc_classes, &r)
                });
                if library {
                    // A step the exception came in the way of goes on as one.
                    let command = if this.commanded.is_some_and(|(_, step)| step) { "next" } else { "continue" };
                    this.request(command, json!({"threadId": thread}), cx);
                } else {
                    this.stopped(thread, exception, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// A file of the project, as the program names it, or one of the folder the program runs in.
    fn is_own_file(&self, file: &str) -> bool {
        let file = self.remote.as_ref().and_then(|m| m.to_local(file)).unwrap_or_else(|| file.to_string());
        [&self.root, &self.cwd].iter().any(|dir| run::traceback::in_project(dir, &file))
    }

    /// The program stopped on `thread` (on an `exception`): show where.
    pub(super) fn stopped(&mut self, thread: i64, exception: Option<String>, cx: &mut Context<Self>) {
        self.commanded = None;
        let (temp, forced) = self.session.as_mut().map_or((None, false), |s| {
            s.state = State::Paused(thread);
            (s.temp.take(), std::mem::take(&mut s.force))
        });
        if forced {
            cx.emit(DebugEvent::RestoreBreakpoints);
        }
        // Run to Cursor reached (or another breakpoint): the temporary one goes.
        if let Some((p, _)) = temp {
            cx.emit(DebugEvent::SendBreakpoints(p));
        }
        if exception.is_some() {
            self.exception = exception;
            self.exception_info(thread, cx);
        }
        self.tab = DebugTab::Debugger;
        cx.emit(DebugEvent::Stopped);
        self.load_frames(thread, cx);
        self.load_threads(cx);
    }

    fn program_ended(&self, cx: &mut Context<Self>) {
        if let Some(t) = self.started {
            cx.emit(DebugEvent::ProgramEnded(t.elapsed()));
        }
    }

    /// While it is paused: the debugger and the frame it stands in.
    pub(in crate::workspace) fn paused_client(&self) -> Option<(Arc<Client>, i64)> {
        self.paused_thread()?;
        Some((self.session.as_ref()?.client.clone(), self.frames.first()?.id))
    }

    /// Paused on an exception: what a snapshot of it is made from.
    pub(in crate::workspace) fn for_snapshot(&self) -> Option<Failed> {
        self.paused_thread()?;
        let error = self.exception.clone()?;
        let client = self.session.as_ref()?.client.clone();
        (!self.frames.is_empty()).then(|| Failed { client, frames: self.frames.clone(), error, name: self.name.clone() })
    }

    /// Stopped on an exception: its type, message and traceback (DAP exceptionInfo).
    fn exception_info(&mut self, thread: i64, cx: &mut Context<Self>) {
        let Some(s) = &self.session else { return };
        let rx = s.client.request("exceptionInfo", json!({"threadId": thread}));
        cx.spawn(async move |this, cx| {
            let res = rx.await;
            let _ = this.update(cx, |this, cx| {
                let (head, stack) = match res {
                    Ok(Ok(v)) => {
                        let id = v.get("exceptionId").and_then(Value::as_str).unwrap_or("");
                        let ty = exception_name(v.pointer("/details/typeName").and_then(Value::as_str).unwrap_or(id)).0;
                        let msg = v.pointer("/details/message").or_else(|| v.get("description")).and_then(Value::as_str).unwrap_or("");
                        let head = if msg.is_empty() { ty.to_string() } else { format!("{ty}: {msg}") };
                        (head, v.pointer("/details/stackTrace").and_then(Value::as_str).unwrap_or("").to_string())
                    }
                    _ => (this.exception.clone().unwrap_or_else(|| "exception".into()), String::new()),
                };
                this.print("Traceback (most recent call last):\n", Line::Err);
                let stack = python_order(&stack);
                if !stack.is_empty() {
                    this.print(&format!("{stack}\n"), Line::Err);
                }
                this.print(&format!("{head}\n"), Line::Err);
                this.exception = Some(head);
                cx.notify();
            });
        })
        .detach();
    }

    // --- Smart Step Into ----------------------------------------------------------------

    /// The calls on the stop line (`stmt`: its statement); one call steps into it right away.
    pub(super) fn smart_step_into(&mut self, stmt: Option<String>, cx: &mut Context<Self>) {
        let (Some(thread), Some(frame)) = (self.paused_thread(), self.frames.get(self.frame).map(|f| f.id)) else { return };
        let Some(s) = &self.session else { return };
        let rx = s.client.request("stepInTargets", json!({"frameId": frame}));
        cx.spawn(async move |this, cx| {
            let res = rx.await;
            let _ = this.update(cx, |this, cx| {
                if this.paused_thread() != Some(thread) {
                    return;
                }
                let targets: Vec<(i64, String)> = match &res {
                    Ok(Ok(v)) => v
                        .get("targets")
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter().filter_map(|t| Some((t.get("id")?.as_i64()?, t.get("label").and_then(Value::as_str).unwrap_or("?").to_string()))).collect()
                        })
                        .unwrap_or_default(),
                    _ => Vec::new(),
                };
                let targets = match &stmt {
                    Some(s) => targets_on_statement(s, targets),
                    None => targets,
                };
                match targets.len() {
                    // Nothing to choose (or no support): a plain Step Into.
                    0 => {
                        this.go_on("stepIn", json!({"threadId": thread}), cx);
                    }
                    1 => {
                        this.go_on("stepIn", json!({"threadId": thread, "targetId": targets[0].0}), cx);
                    }
                    _ => this.chooser = Some(Chooser { kind: ChooserKind::StepInto(thread), targets, sel: 0 }),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Step into the chosen call / attach to the chosen process.
    pub(super) fn chooser_go(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(st) = self.chooser.take() else { return };
        if let Some((id, label)) = st.targets.get(i) {
            match st.kind {
                ChooserKind::StepInto(thread) => {
                    if self.paused_thread() == Some(thread) {
                        self.go_on("stepIn", json!({"threadId": thread, "targetId": id}), cx);
                    }
                }
                ChooserKind::Attach => cx.emit(DebugEvent::Attach(*id as u32, label.clone())),
            }
        }
        cx.notify();
    }

    // --- Set Next Statement -----------------------------------------------------------------

    /// The paused thread continues from `line` of `path` without running the lines between
    /// (debugpy gotoTargets + goto).
    pub(super) fn set_next_statement(&mut self, path: PathBuf, line: usize, cx: &mut Context<Self>) {
        let Some(thread) = self.paused_thread() else { return };
        let Some(s) = &self.session else { return };
        let client = s.client.clone();
        // debugpy moves the innermost frame, whatever file the target names: another file
        // would mean that line number in the paused one. Other limits (into a loop, out of the
        // function) debugpy reports itself, and the program stays paused where it was.
        if self.frames.first().and_then(|f| f.path.as_ref()) != Some(&path) {
            let msg = trf("Cannot jump to line {line}: only in the file where the program is paused", &[("line", &(line + 1).to_string())]);
            self.info(msg.clone());
            cx.emit(DebugEvent::Toast(msg, true));
            return;
        }
        cx.spawn(async move |this, cx| {
            let targets = client.request("gotoTargets", json!({"source": {"path": path.to_string_lossy()}, "line": line + 1})).await;
            let target = match &targets {
                Ok(Ok(v)) => v.pointer("/targets/0/id").and_then(Value::as_i64),
                _ => None,
            };
            let res = match target {
                Some(id) => match client.request("goto", json!({"threadId": thread, "targetId": id})).await {
                    Ok(Ok(_)) => Ok(()),
                    Ok(Err(e)) => Err(e),
                    Err(_) => Err(tr("no reply").into()),
                },
                None => Err(match targets {
                    Ok(Err(e)) => e,
                    _ => tr("no target on this line").into(),
                }),
            };
            let _ = this.update(cx, |this, cx| {
                match res {
                    // The thread stops again on the new line ("stopped", reason "goto").
                    Ok(()) => cx.emit(DebugEvent::Status(trf("Next statement: line {line}", &[("line", &(line + 1).to_string())]))),
                    Err(e) => {
                        let msg = trf("Cannot jump to line {line}: {error}", &[("line", &(line + 1).to_string()), ("error", &e.to_string())]);
                        this.info(msg.clone());
                        cx.emit(DebugEvent::Toast(msg, true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    // --- Attach to Process ----------------------------------------------------------------

    /// Ctrl+Alt+F5: running Python processes (not debugpy's own) to choose from.
    pub(super) fn list_processes(&mut self, cx: &mut Context<Self>) {
        cx.emit(DebugEvent::Status(tr("Looking for Python processes…").into()));
        cx.spawn(async move |this, cx| {
            let ps = cx.background_executor().spawn(async move { process_lines() }).await;
            let _ = this.update(cx, |this, cx| {
                let procs = dap::python_processes(&ps, std::process::id());
                if procs.is_empty() {
                    cx.emit(DebugEvent::Status(tr("No Python processes to attach to").into()));
                } else {
                    cx.emit(DebugEvent::Status(String::new()));
                    let targets = procs.into_iter().map(|(pid, cmd)| (pid as i64, format!("{pid}  {}    {cmd}", process_target(&cmd)))).collect();
                    this.chooser = Some(Chooser { kind: ChooserKind::Attach, targets, sel: 0 });
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Rerun after an Attach: the same process again if it still runs.
    pub(super) fn reattach(&mut self, pid: u32, label: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let ps = cx.background_executor().spawn(async move { process_lines() }).await;
            let alive = dap::python_processes(&ps, std::process::id()).iter().any(|p| p.0 == pid);
            let _ = this.update(cx, |this, cx| {
                if alive {
                    cx.emit(DebugEvent::Attach(pid, label));
                } else {
                    let msg = trf("Process {pid} has exited: use Attach to Process (Ctrl+Alt+F5) to choose another", &[("pid", &pid.to_string())]);
                    this.info(msg.clone());
                    cx.emit(DebugEvent::Toast(msg, false));
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn chooser_key(&mut self, e: &gpui::KeyDownEvent, cx: &mut Context<Self>) {
        let Some(st) = self.chooser.as_mut() else { return };
        let n = st.targets.len().max(1);
        match e.keystroke.key.as_str() {
            "escape" => self.chooser = None,
            "up" => st.sel = (st.sel + n - 1) % n,
            "down" | "tab" => st.sel = (st.sel + 1) % n,
            "enter" | "f7" => {
                let sel = st.sel;
                self.chooser_go(sel, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    /// Smart Step Into / Attach to Process, over the whole window (drawn by the workspace).
    pub(super) fn render_chooser(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let st = self.chooser.as_ref()?;
        let title = match st.kind {
            ChooserKind::StepInto(_) => tr("Smart Step Into  (Enter: step into · Esc: cancel)"),
            ChooserKind::Attach => tr("Attach to Process  (Enter: attach · Esc: cancel)"),
        };
        let rows = st.targets.iter().enumerate().map(|(i, (_, label))| {
            let selected = i == st.sel;
            div()
                .id(("smart-step", i))
                .h(ui_px(24.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .cursor_pointer()
                .font_family(mono_font())
                .when(selected, |x| x.bg(Theme::selection_row()))
                .when(!selected, |x| x.hover(|s| s.bg(Theme::hover_row())))
                .overflow_hidden()
                .one_line()
                .child(label.clone())
                .on_click(cx.listener(move |this, _, _, cx| this.chooser_go(i, cx)))
        });
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(120.))
                .occlude()
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.chooser = None;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .id("smart-step-popup")
                        .min_w(px(260.))
                        .max_w(px(900.))
                        .flex()
                        .flex_col()
                        .p(px(6.))
                        .gap(px(2.))
                        .bg(Theme::panel())
                        .border_1()
                        .border_color(Theme::divider())
                        .rounded(px(8.))
                        .map(crate::ui_kit::floating)
                        .text_size(ui_px(13.))
                        .text_color(Theme::text())
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(div().px(px(10.)).pb(px(4.)).text_size(ui_px(12.)).text_color(Theme::text_dim()).child(title))
                        .children(rows),
                )
                .into_any_element(),
        )
    }
}

/// What [`DebugModel::start`] does off the UI thread for an SSH interpreter: upload what
/// changed, put the bundled debugpy on the host (once per version), start its adapter there.
fn start_remote(root: &Path, r: &SshInterpreter) -> Result<(Arc<Client>, futures::channel::mpsc::UnboundedReceiver<Event>), String> {
    use run::ssh;
    ssh::sync(&r.host, root, &r.remote_root).map_err(|e| trf("Cannot upload the project: {error}", &[("error", &e.to_string())]))?;
    let lib = dap::bundled_debugpy().ok_or(tr("debugpy is not bundled with this build of Litebrisk IDE"))?;
    // `debugpy-1.8.22.dist-info` names the version; a new Litebrisk IDE with a newer one uploads again.
    let version = std::fs::read_dir(&lib)
        .ok()
        .and_then(|rd| rd.flatten().find_map(|e| e.file_name().to_string_lossy().strip_suffix(".dist-info").map(String::from)))
        .unwrap_or_else(|| "debugpy".into());
    let helper = ssh::ensure_helper(&r.host, &lib, &version)
        .map_err(|e| trf("Cannot put debugpy on {host}: {error}", &[("host", &ssh::place(&r.host)), ("error", &e.to_string())]))?;
    let (program, args) = ssh::debug_adapter(r, &helper);
    let map = dap::PathMap { local: root.to_path_buf(), remote: r.remote_root.clone() };
    Client::start_mapped(&program, &args, root, &[], Some(map)).map_err(|e| trf("cannot start ssh: {error}", &[("error", &e.to_string())]))
}
