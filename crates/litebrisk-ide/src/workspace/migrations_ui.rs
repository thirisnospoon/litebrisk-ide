//! The migrations of Alembic and Django as an item of Services: what is applied and what is
//! not, the heads, and the commands to go up to one, back to one or make a new one. The
//! commands run in the Run window, after their SQL was shown.

use super::db_form_ui::{Form, Item as Row};
use super::report_list::{Line, ReportEvent, ReportList};
use super::services_ui::Item;
use super::{BottomTool, Workspace};
use crate::helper_python::{self, Failure};
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, Context, Entity, FocusHandle, KeyDownEvent, Window};
use i18n::{tr, trf};
use keymap::Action;
use run::migrations::{Migration, Migrations as Read, Tool};
use run::RunConfig;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const LIST_LIMIT: Duration = Duration::from_secs(60);
/// SQL the dialog shows; a longer one is cut there.
const MAX_SQL: usize = 60_000;
/// Migrations whose SQL is asked for one by one.
const MAX_STEPS: usize = 30;

#[derive(Default)]
pub(super) struct Migrations {
    pub items: Vec<Entry>,
    /// The look for the files that is under way; a newer one ends it.
    look: Option<gpui::Task<()>>,
}

impl Drop for Migrations {
    fn drop(&mut self) {
        self.items.iter().for_each(|e| e.cancel.store(true, Ordering::Relaxed));
    }
}

pub(super) struct Entry {
    pub tool: Tool,
    state: State,
    list: Entity<ReportList>,
    focus: FocusHandle,
    /// The migration of each line, or the app of a heading.
    rows: Vec<Of>,
    folded: HashSet<String>,
    /// Of the reading that runs.
    cancel: Arc<AtomicBool>,
}

enum State {
    Unread,
    Reading,
    Ready(Read),
    Failed(String),
}

#[derive(Clone)]
enum Of {
    App(String),
    Migration(usize),
    Nothing,
}

/// What is asked before it runs.
#[derive(Clone)]
struct Step {
    /// Up to it, or back to it; None: all.
    to: Option<Migration>,
    back: bool,
}

impl Entry {
    pub(super) fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn title(&self) -> String {
        trf("{tool} migrations", &[("tool", self.tool.title())])
    }

    fn rebuild(&mut self, fresh: bool, cx: &mut Context<Workspace>) {
        let State::Ready(r) = &self.state else { return };
        let (mut lines, mut rows) = (Vec::new(), Vec::new());
        let heads = r.several_heads();
        if !heads.is_empty() {
            let names = heads.iter().map(|m| m.id.as_str()).collect::<Vec<_>>().join(", ");
            lines.push(Line { warn: true, text: trf("Several heads: {names}. They have to be merged.", &[("names", &names)]).into(), ..Default::default() });
            rows.push(Of::Nothing);
        }
        if let Some(e) = &r.error {
            lines.push(Line { warn: true, text: trf("What is applied is not known: {e}", &[("e", e.lines().next().unwrap_or_default())]).into(), ..Default::default() });
            rows.push(Of::Nothing);
        }
        let mut groups: Vec<&str> = Vec::new();
        r.list.iter().for_each(|m| if !groups.contains(&m.group.as_str()) { groups.push(&m.group) });
        groups.sort_unstable();
        for g in groups {
            let open = !self.folded.contains(g);
            let of: Vec<usize> = (0..r.list.len()).filter(|&i| r.list[i].group == g).collect();
            if !g.is_empty() {
                let waiting = of.iter().filter(|&&i| r.list[i].applied == Some(false)).count();
                let note = if waiting == 0 { String::new() } else { trf("{n} not applied", &[("n", &waiting.to_string())]) };
                lines.push(Line { open: Some(open), heading: true, text: g.to_string().into(), note: note.into(), ..Default::default() });
                rows.push(Of::App(g.into()));
            }
            for i in of.into_iter().filter(|_| open) {
                let m = &r.list[i];
                let (state, button) = match m.applied {
                    Some(true) => (tr("applied"), (!r.to_roll_back(Some(m)).is_empty()).then(|| tr("Roll Back to Here…"))),
                    Some(false) => (tr("not applied"), Some(tr("Apply up to Here…"))),
                    None => ("", None),
                };
                let text = if m.group.is_empty() { format!("{} {}", m.id, m.name) } else { m.name.clone() };
                let from: Vec<&str> = m.parents.iter().map(String::as_str).filter(|p| m.group.is_empty() || !p.starts_with(&format!("{}.", m.group))).collect();
                let mut note = if m.head { vec![tr("head").to_string()] } else { Vec::new() };
                if m.parents.len() > 1 || (!m.group.is_empty() && !from.is_empty()) {
                    note.push(trf("after {names}", &[("names", &from.join(", "))]));
                }
                lines.push(Line {
                    depth: usize::from(!g.is_empty()),
                    dim: m.applied == Some(true),
                    text: text.trim().to_string().into(),
                    note: note.join(" · ").into(),
                    cells: vec![state.into()],
                    buttons: button.into_iter().collect(),
                    ..Default::default()
                });
                rows.push(Of::Migration(i));
            }
        }
        self.rows = rows;
        self.list.update(cx, |v, cx| if fresh { v.show(lines, cx) } else { v.update_lines(lines, cx) });
    }

    fn at(&self, row: usize) -> Option<&Migration> {
        match (&self.state, self.rows.get(row)?) {
            (State::Ready(r), Of::Migration(i)) => r.list.get(*i),
            _ => None,
        }
    }
}

impl Workspace {
    /// Looks for the tools' files again; reads nothing else.
    pub(super) fn migrations_look(&mut self, cx: &mut Context<Self>) {
        if !settings::current().migrations {
            self.migrations = Default::default();
            return;
        }
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move { run::migrations::find(&root) });
        self.migrations.look = Some(cx.spawn(async move |this, cx| {
            let tools = task.await;
            let _ = this.update(cx, |this, cx| this.migrations_found(tools, cx));
        }));
    }

    fn migrations_found(&mut self, tools: Vec<Tool>, cx: &mut Context<Self>) {
        self.migrations.look = None;
        if self.migrations.items.iter().map(|e| &e.tool).eq(tools.iter()) {
            return;
        }
        let mut old = std::mem::take(&mut self.migrations.items);
        for tool in tools {
            if let Some(i) = old.iter().position(|e| e.tool == tool) {
                self.migrations.items.push(old.remove(i));
                continue;
            }
            let focus = cx.focus_handle();
            let list = cx.new(|_| ReportList::new(focus.clone(), 90.));
            cx.subscribe(&list, |this, list, e: &ReportEvent, cx| this.migrations_event(&list, e, cx)).detach();
            self.migrations.items.push(Entry { tool, state: State::Unread, list, focus, rows: Vec::new(), folded: HashSet::new(), cancel: Arc::default() });
        }
        cx.notify();
    }

    fn migrations_event(&mut self, list: &Entity<ReportList>, e: &ReportEvent, cx: &mut Context<Self>) {
        let Some(ix) = self.migrations.items.iter().position(|x| x.list == *list) else { return };
        let entry = &mut self.migrations.items[ix];
        match e {
            ReportEvent::Fold(i) => {
                if let Some(Of::App(g)) = entry.rows.get(*i).cloned() {
                    if !entry.folded.remove(&g) {
                        entry.folded.insert(g);
                    }
                    entry.rebuild(false, cx);
                }
            }
            ReportEvent::Open(i) => {
                if let Some(p) = entry.at(*i).and_then(|m| m.file.clone()) {
                    self.with_window(cx, move |this, window, cx| this.open_file(&p, window, cx));
                }
            }
            ReportEvent::Press(i, _) => {
                let i = *i;
                self.with_window(cx, move |this, window, cx| this.migrations_step(ix, i, window, cx));
            }
            ReportEvent::Check(_) | ReportEvent::FocusEditor => {}
        }
        cx.notify();
    }

    /// Events of a list come without the window.
    pub(super) fn with_window(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static) {
        let this = cx.entity();
        let Some(w) = cx.active_window() else { return };
        cx.defer(move |cx| {
            let _ = w.update(cx, |_, window, cx| this.update(cx, |this, cx| f(this, window, cx)));
        });
    }

    /// Before Services looked for the tools they may be there.
    /// Has the project a tool for migrations? The main menu shows their submenu then.
    pub(super) fn has_migrations(&self) -> bool {
        !self.migrations.items.is_empty()
    }

    pub(super) fn migrations_enabled(&self, a: Action) -> bool {
        let items = &self.migrations.items;
        let alembic = |e: &Entry| matches!(e.tool, Tool::Alembic(_));
        settings::current().migrations && (items.is_empty() || a == Action::ShowMigrations || items.iter().any(|e| alembic(e) == (a == Action::AlembicTask)))
    }

    /// Show Migrations: Services on the first tool, read when it is not yet.
    pub(super) fn show_migrations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.migrations_found(run::migrations::find(&self.root), cx);
        if self.migrations.items.is_empty() {
            return self.show_toast(tr("No alembic.ini and no manage.py in this project").into(), false, cx);
        }
        self.bottom = Some(BottomTool::Services);
        let at = match self.services.selected {
            Some(Item::Migrations(i)) if i < self.migrations.items.len() => i,
            _ => 0,
        };
        self.services.selected = Some(Item::Migrations(at));
        window.focus(&self.migrations.items[at].focus);
        self.migrations_read(at, cx);
    }

    /// Lists the migrations with the project's Python.
    pub(super) fn migrations_read(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(tool) = self.migrations.items.get(ix).map(|e| e.tool.clone()) else { return };
        let python = self.helper_python(&tool.dir(), cx);
        let e = &mut self.migrations.items[ix];
        let python = match python {
            Ok(p) => p,
            Err(why) => {
                e.state = State::Failed(why);
                return cx.notify();
            }
        };
        e.cancel.store(true, Ordering::Relaxed);
        let cancel: Arc<AtomicBool> = Arc::default();
        e.cancel = cancel.clone();
        let fresh = !matches!(e.state, State::Ready(_));
        if fresh {
            e.state = State::Reading;
        }
        let own = tool.env();
        let task = cx.background_executor().spawn({
            let cancel = cancel.clone();
            async move {
                let (args, var) = tool.list_args();
                let mut cmd = platform::process::command(&python.exe);
                cmd.args(args).envs(&python.env).envs(own).envs(var).env("PYTHONIOENCODING", "utf-8").current_dir(&python.cwd);
                match helper_python::output(cmd, None, LIST_LIMIT, &cancel) {
                    Ok(out) => Some(Read::parse(&String::from_utf8_lossy(&out))),
                    Err(Failure::Cancelled) => None,
                    Err(Failure::TimedOut) => Some(Err(tr("It took too long to list the migrations").into())),
                    Err(Failure::Failed(e)) => Some(Err(e)),
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let Some(r) = task.await else { return };
            let _ = this.update(cx, |this, cx| {
                let root = this.root.clone();
                let Some(e) = this.migrations.items.iter_mut().find(|e| Arc::ptr_eq(&e.cancel, &cancel)) else { return };
                if let (Ok(r), true) = (&r, fresh) {
                    // The apps of packages are folded: their migrations are not the project's.
                    let foreign = r.list.iter().filter(|m| m.file.as_ref().is_some_and(|f| !f.starts_with(&root) || f.components().any(|c| c.as_os_str() == "site-packages")));
                    e.folded = foreign.map(|m| m.group.clone()).filter(|g| !g.is_empty()).collect();
                }
                e.state = r.map_or_else(State::Failed, State::Ready);
                e.rebuild(fresh, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Apply up to the migration of a line, or roll back to it.
    fn migrations_step(&mut self, ix: usize, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.migrations.items.get(ix).and_then(|e| e.at(line)).cloned() else { return };
        let back = m.applied == Some(true);
        self.migrations_ask(ix, Step { to: Some(m), back }, window, cx);
    }

    /// Shows the SQL, then runs the command.
    fn migrations_ask(&mut self, ix: usize, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.migrations.items.get(ix) else { return };
        let State::Ready(all) = &e.state else { return };
        let (tool, to) = (e.tool.clone(), step.to.as_ref());
        let count = if step.back { all.to_roll_back(to) } else { all.to_apply(to) }.len();
        if count == 0 && all.error.is_none() {
            return self.show_toast(tr("There is nothing to do: the database is there already").into(), false, cx);
        }
        let command = if step.back { tool.downgrade(to, "") } else { tool.upgrade(to) };
        let name = to.map_or_else(|| tr("all").to_string(), |m| if m.name.is_empty() { m.id.clone() } else { m.name.clone() });
        let title = if step.back { trf("Roll back to {name}", &[("name", &name)]) } else { trf("Apply up to {name}", &[("name", &name)]) };
        let sql = tool.sql(all, to, step.back);
        let line = command.join(" ");
        let alive: Rc<()> = Rc::default();
        let held = alive.clone();
        let label = title.clone();
        let go = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let _open = &held;
            this.close_form(window, cx);
            this.migrations_run(ix, &label, command.clone(), window, cx);
        };
        let mut f = Form::new(title, if step.back { tr("Roll Back") } else { tr("Apply") }, Vec::new(), go, cx);
        f.note = format!("{}\npython {line}", trf("{n} migrations. The command runs in the Run window:", &[("n", &count.to_string())]));
        f.careful = true;
        if step.back {
            f.warning = Some(tr("Rolling back can delete columns and tables with what is in them.").into());
        }
        f.code = tr("Asking for the SQL…").into();
        self.open_form(f, window, cx);
        let python = self.helper_python(&tool.dir(), cx);
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let task = cx.background_executor().spawn(async move {
            let (python, commands) = (python?, sql?);
            let more = commands.len().saturating_sub(MAX_STEPS);
            let mut out = String::new();
            for args in commands.into_iter().take(MAX_STEPS) {
                let mut cmd = platform::process::command(&python.exe);
                cmd.args(["-X", "utf8"]).args(args).envs(&python.env).envs(tool.env()).current_dir(&python.cwd);
                match helper_python::output(cmd, None, LIST_LIMIT, &stop) {
                    Ok(o) => out.push_str(&String::from_utf8_lossy(&o).replace("\r\n", "\n")),
                    Err(Failure::Failed(e)) => return Err(e),
                    Err(_) => return Err(tr("It took too long").to_string()),
                }
                if out.len() > MAX_SQL {
                    out.truncate(out.floor_char_boundary(MAX_SQL));
                    out.push_str("\n…");
                    return Ok(out);
                }
            }
            if more > 0 {
                out.push_str(&trf("\n… and {n} more migrations", &[("n", &more.to_string())]));
            }
            Ok(out)
        });
        cx.spawn(async move |this, cx| {
            let r: Result<String, String> = task.await;
            let _ = this.update(cx, |this, cx| {
                // The dialog was closed, or another one is open.
                let Some(f) = this.form.as_mut().filter(|_| Rc::strong_count(&alive) > 1) else { return };
                f.code = match r {
                    Ok(sql) if sql.trim().is_empty() => tr("-- No SQL: this is done in Python").into(),
                    Ok(sql) => crate::editor::masked_message(sql.trim()),
                    Err(e) => trf("-- The SQL cannot be shown: {e}", &[("e", &e)]),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn migrations_new(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.migrations.items.get(ix) else { return };
        let tool = e.tool.clone();
        let apps: Vec<String> = match &e.state {
            State::Ready(r) => {
                let mut v: Vec<String> = r.list.iter().map(|m| m.group.clone()).filter(|g| !g.is_empty() && !e.folded.contains(g)).collect();
                v.sort();
                v.dedup();
                v
            }
            _ => Vec::new(),
        };
        let mut items = vec![Row::text("message", tr("Name"), "", tr("what it changes"), cx)];
        let django = matches!(tool, Tool::Django(..));
        if django {
            let all = std::iter::once(tr("(all with changes)").to_string()).chain(apps.iter().cloned()).collect();
            items.push(Row::choice(("app", 0), tr("App"), all, 0, cx));
        }
        items.push(Row::check("auto", tr("Fill it with the differences between the models and the database"), true, cx));
        let go = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let Some(f) = &this.form else { return };
            let (message, auto) = (f.text("message"), f.checked("auto"));
            let app = f.choice(("app", 0)).checked_sub(1).and_then(|i| apps.get(i)).cloned().unwrap_or_default();
            if message.is_empty() && !django {
                return this.form_error(tr("Enter a name").into(), cx);
            }
            if django && !auto && app.is_empty() {
                return this.form_error(tr("Choose the app of an empty migration").into(), cx);
            }
            let args = tool.create(&app, &message, auto);
            this.close_form(window, cx);
            this.migrations_run(ix, tr("New migration"), args, window, cx);
        };
        let f = Form::new(tr("New Migration").into(), tr("Create"), items, go, cx);
        self.open_form(f, window, cx);
    }

    /// Any other command: Tools › Run Alembic Task… and Run manage.py Task….
    pub(super) fn migration_task(&mut self, alembic: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.migrations_found(run::migrations::find(&self.root), cx);
        let Some(ix) = self.migrations.items.iter().position(|e| matches!(e.tool, Tool::Alembic(_)) == alembic) else {
            return self.show_toast(if alembic { tr("No alembic.ini in this project") } else { tr("No manage.py in this project") }.into(), true, cx);
        };
        let hint = if alembic { tr("history --verbose") } else { tr("check --deploy") };
        let items = vec![Row::text("task", tr("Command"), "", hint, cx)];
        let go = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let Some(task) = this.form.as_ref().map(|f| f.text("task")).filter(|t| !t.is_empty()) else {
                return this.form_error(tr("Enter a command").into(), cx);
            };
            let words = run::split_args(&task);
            let args = this.migrations.items[ix].tool.args(&words.iter().map(String::as_str).collect::<Vec<_>>());
            this.close_form(window, cx);
            this.migrations_run(ix, &task, args, window, cx);
        };
        let title = if alembic { tr("Run Alembic Task") } else { tr("Run manage.py Task") };
        let f = Form::new(title.into(), tr("Run"), items, go, cx);
        self.open_form(f, window, cx);
    }

    /// Runs a command of the tool in the Run window; its list is read again when it ends.
    fn migrations_run(&mut self, ix: usize, name: &str, args: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tool) = self.migrations.items.get(ix).map(|e| e.tool.clone()) else { return };
        let python = match self.helper_python(&tool.dir(), cx) {
            Ok(p) => p,
            Err(e) => return self.show_toast(e, true, cx),
        };
        let mut env = python.env;
        env.extend(tool.env());
        let name = format!("{}: {name}", tool.title());
        let cfg = RunConfig { name: name.clone(), temporary: true, ..Default::default() };
        self.run_command_now(cfg, run::Command { program: python.exe, args, cwd: python.cwd, env }, None, window, cx);
        let Some(id) = self.runs_list(cx).into_iter().find(|r| r.active && r.name == name).map(|r| r.id) else { return };
        if matches!(self.migrations.items[ix].state, State::Unread) {
            return;
        }
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let more = this.update(cx, |this, cx| {
                let running = this.runs_list(cx).iter().any(|r| r.id == id && r.running);
                if !running {
                    this.migrations_read(ix, cx);
                }
                running
            });
            if !more.unwrap_or(false) {
                break;
            }
        })
        .detach();
    }

    /// Keys while the list has the focus.
    pub(super) fn migrations_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(ix) = self.migrations.items.iter().position(|x| x.focus.is_focused(window)) else { return false };
        let k = &e.keystroke;
        let list = self.migrations.items[ix].list.clone();
        match k.key.as_str() {
            "escape" => self.focus_editor(window, cx),
            "enter" if k.modifiers.control => self.migrations_step(ix, list.read(cx).selected, window, cx),
            "insert" if !k.modifiers.modified() || k.modifiers.alt => self.migrations_new(ix, window, cx),
            "f5" if k.modifiers.control => self.migrations_read(ix, cx),
            "enter" if matches!(self.migrations.items[ix].state, State::Unread | State::Failed(_)) => self.migrations_read(ix, cx),
            _ => return list.update(cx, |l, cx| l.key(k, cx)),
        }
        true
    }

    /// The rows in the tree of Services.
    pub(super) fn migration_rows(&self, selected: Option<Item>, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let row = |(i, e): (usize, &Entry)| {
            let on = selected == Some(Item::Migrations(i));
            let note = match &e.state {
                State::Ready(r) => match r.list.iter().filter(|m| m.applied == Some(false)).count() {
                    0 => String::new(),
                    n => trf("{n} not applied", &[("n", &n.to_string())]),
                },
                _ => String::new(),
            };
            div()
                .id(("svc-migrations", i))
                .w_full()
                .h(ui_px(24.))
                .pl(px(14.))
                .pr(px(6.))
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .when(on, |d| d.bg(Theme::selection_row()))
                .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
                .on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, _, w, cx| {
                        this.services_select(Item::Migrations(i), cx);
                        w.focus(&this.migrations.items[i].focus);
                    }),
                )
                .child(crate::icons::ui_icon("history", 12., Theme::accent()))
                .child(div().flex_none().child(e.title()))
                .child(div().flex_1().min_w_0().one_line().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(note))
                .into_any_element()
        };
        self.migrations.items.iter().enumerate().map(row).collect()
    }

    pub(super) fn render_migrations(&self, ix: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(e) = self.migrations.items.get(ix) else { return div().into_any_element() };
        let known = matches!(&e.state, State::Ready(r) if r.error.is_none());
        let link = |id: &'static str, label: &'static str, on: bool| ui_kit::button(id, label, on, false).h(ui_px(24.));
        let message = |t: String, color| div().id("migrations-message").size_full().p(px(14.)).overflow_y_scroll().text_size(ui_px(13.)).text_color(color).child(t).into_any_element();
        let body = match &e.state {
            State::Unread => message(tr("Press Enter or Read to list the migrations. This runs the project's code and asks its database.").into(), Theme::text_muted()),
            State::Reading => message(tr("Reading the migrations…").into(), Theme::text_muted()),
            State::Failed(e) => message(e.clone(), Theme::error()),
            State::Ready(r) if r.list.is_empty() => message(tr("There are no migrations yet").into(), Theme::text_muted()),
            State::Ready(_) => e.list.clone().into_any_element(),
        };
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .track_focus(&e.focus)
            .child(
                div()
                    .h(ui_px(36.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(10.))
                    .text_size(ui_px(12.))
                    .child(link("migrations-read", tr("Read"), true).on_click(cx.listener(move |this, _, _, cx| this.migrations_read(ix, cx))))
                    .child(link("migrations-all", tr("Apply All…"), known).when(known, |d| d.on_click(cx.listener(move |this, _, window, cx| this.migrations_ask(ix, Step { to: None, back: false }, window, cx)))))
                    .child(link("migrations-new", tr("New…"), true).on_click(cx.listener(move |this, _, window, cx| this.migrations_new(ix, window, cx))))
                    .child(div().flex_1().min_w_0().one_line().text_color(Theme::text_dim()).child(tr("Enter: open · Ctrl+Enter: apply or roll back · Insert: new · Ctrl+F5: read again"))),
            )
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    #[cfg(feature = "smoke")]
    pub(super) fn migrations_for_smoke(&self, ix: usize, cx: &gpui::App) -> Option<Result<Vec<String>, String>> {
        let e = self.migrations.items.get(ix)?;
        match &e.state {
            State::Unread | State::Reading => None,
            State::Failed(e) => Some(Err(e.clone())),
            State::Ready(_) => Some(Ok(e.list.read(cx).lines().iter().map(|l| format!("{} | {} | {} | {}", l.text, l.note, l.cells.first().cloned().unwrap_or_default(), l.buttons.join(""))).collect())),
        }
    }

    #[cfg(feature = "smoke")]
    pub(super) fn migration_step_for_smoke(&mut self, ix: usize, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.migrations_step(ix, line, window, cx);
    }
}
