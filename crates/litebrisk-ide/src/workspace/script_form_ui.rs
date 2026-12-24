//! Run with a Form…: the arguments of an argparse, click or typer script as fields
//! (`syntax::cli_args`, `run::script_form`) instead of a command line. The result is the
//! Parameters of an ordinary run configuration; the script is only read, not run.

use super::building::field;
use super::git_merge_ui::dialog_frame;
use super::menu_ui::Entry;
use super::problems_ui::Intent;
use super::{PopupItem, Target, Workspace};
use crate::editor::run_marks::RunTarget;
use crate::editor::Editor;
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Entity, FocusHandle, Focusable, KeyDownEvent, PathPromptOptions, ScrollHandle, Window};
use i18n::{tr, trf};
use run::script_form::{self, Problem, Values, OFF, ON};
use run::RunConfig;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use syntax::cli_args::{self, Arg, Kind, Many, Missed, Program, Tool};

/// More choices than this are typed, with the list below the field.
const CHIPS: usize = 12;
/// A script larger than this is not parsed for the context menu.
const MENU_LIMIT: usize = 512 << 10;

struct Row {
    arg: Arg,
    /// Of the program, before the command.
    common: bool,
    /// The typed text; `None` for a choice, a flag or a count, which keep theirs in `value`.
    editor: Option<Entity<Editor>>,
    value: String,
}

impl Row {
    fn text(&self, cx: &gpui::App) -> String {
        self.editor.as_ref().map_or_else(|| self.value.clone(), |e| e.read(cx).text_string())
    }

    /// What the chips of a row stand for: the text on them and the value.
    fn chips(&self) -> Vec<(String, String)> {
        let default = || (tr("default").to_string(), String::new());
        match &self.arg.kind {
            Kind::Flag { off: Some(_) } => vec![default(), (tr("yes").into(), ON.into()), (tr("no").into(), OFF.into())],
            Kind::Count => (0..=3).map(|n| (n.to_string(), if n == 0 { String::new() } else { n.to_string() })).collect(),
            Kind::Choice(c) if self.editor.is_none() => {
                let first = (!self.arg.required).then(default);
                first.into_iter().chain(c.iter().map(|c| (c.clone(), script_form::quoted(c)))).collect()
            }
            _ => Vec::new(),
        }
    }

    /// Whether the chip with `value` is on: several may be when the argument takes several.
    fn on(&self, value: &str) -> bool {
        if value.is_empty() || !matches!(self.arg.kind, Kind::Choice(_)) || self.arg.many == Many::One {
            return self.value == value;
        }
        run::split_args(&self.value).iter().any(|v| script_form::quoted(v) == value)
    }

    fn pick(&mut self, value: &str) {
        if value.is_empty() || !matches!(self.arg.kind, Kind::Choice(_)) || self.arg.many == Many::One {
            self.value = value.to_string();
            return;
        }
        let mut all: Vec<String> = run::split_args(&self.value).iter().map(|v| script_form::quoted(v)).collect();
        let n = all.len();
        all.retain(|v| v != value);
        if all.len() == n {
            all.push(value.to_string());
        }
        self.value = all.join(" ");
    }

    /// The next value for Space and the arrow keys.
    fn step(&mut self, back: bool) {
        if matches!(self.arg.kind, Kind::Flag { off: None }) {
            self.value = if self.value == ON { String::new() } else { ON.into() };
            return;
        }
        let chips = self.chips();
        let at = chips.iter().position(|(_, v)| *v == self.value).unwrap_or(0);
        if let Some((_, v)) = chips.get(if back { (at + chips.len() - 1) % chips.len() } else { (at + 1) % chips.len() }) {
            self.value = v.clone();
        }
    }
}

enum From {
    /// A script: its run configuration is found or made on Save and Run.
    Script(PathBuf),
    /// The Parameters field of the open Run/Debug Configurations dialog.
    Dialog { target: String, cwd: PathBuf },
}

pub(super) struct FormDialog {
    from: From,
    program: Program,
    command: usize,
    rows: Vec<Row>,
    extra: Entity<Editor>,
    /// The focus while the row at `at` has no text field.
    focus: FocusHandle,
    at: usize,
    /// Save or Run was pressed: empty required fields are marked too.
    tried: bool,
    scroll: ScrollHandle,
    back: Option<FocusHandle>,
}

impl FormDialog {
    pub(super) fn fields(&self) -> impl Iterator<Item = Entity<Editor>> + '_ {
        self.rows.iter().filter_map(|r| r.editor.clone()).chain([self.extra.clone()])
    }

    fn values(&self, cx: &gpui::App) -> Values {
        let of = |common: bool| self.rows.iter().filter(|r| r.common == common).map(|r| r.text(cx)).collect();
        Values { command: self.command, common: of(true), args: of(false), extra: self.extra.read(cx).text_string() }
    }

    fn parameters(&self, cx: &gpui::App) -> String {
        script_form::parameters(&self.program, &self.values(cx))
    }

    fn problem(&self, r: &Row, cx: &gpui::App) -> Option<Problem> {
        script_form::problem(&r.arg, &r.text(cx)).filter(|p| *p != Problem::Missing || self.tried)
    }

    /// The row with the focus; the last index is the extra field.
    fn focused(&self, window: &Window, cx: &gpui::App) -> usize {
        let on = |e: &Entity<Editor>| e.read(cx).focus_handle(cx).is_focused(window);
        if on(&self.extra) {
            return self.rows.len();
        }
        self.rows.iter().position(|r| r.editor.as_ref().is_some_and(on)).unwrap_or(self.at)
    }

    fn focus_row(&mut self, i: usize, window: &mut Window, cx: &gpui::App) {
        self.at = i;
        match self.rows.get(i).map(|r| r.editor.as_ref()) {
            Some(Some(e)) => window.focus(&e.read(cx).focus_handle(cx)),
            Some(None) => window.focus(&self.focus),
            None => window.focus(&self.extra.read(cx).focus_handle(cx)),
        }
        self.scroll.scroll_to_item(i);
    }
}

fn rows(p: &Program, v: &Values, cx: &mut Context<Workspace>) -> Vec<Row> {
    let own = p.commands.get(v.command).map_or(&[][..], |c| &c.args);
    let all = p.common.iter().zip(&v.common).map(|(a, t)| (a, t, true)).chain(own.iter().zip(&v.args).map(|(a, t)| (a, t, false)));
    all.map(|(arg, text, common)| {
        let typed = match &arg.kind {
            Kind::Choice(c) => c.is_empty() || c.len() > CHIPS || matches!(arg.many, Many::Exactly(_)),
            Kind::Flag { .. } | Kind::Count => false,
            _ => true,
        };
        Row { arg: arg.clone(), common, editor: typed.then(|| field(text, cx)), value: if typed { String::new() } else { text.clone() } }
    })
    .collect()
}

fn problem_text(p: &Problem) -> String {
    match p {
        Problem::Missing => tr("Required").into(),
        Problem::NotInteger => tr("Not a whole number").into(),
        Problem::NotNumber => tr("Not a number").into(),
        Problem::NotAChoice => tr("Not one of the choices").into(),
        Problem::Count(n) => trf("Needs {n} values separated by spaces", &[("n", &n.to_string())]),
    }
}

/// What an empty field shows: the default, or what to type.
fn placeholder(a: &Arg) -> String {
    match (&a.default, &a.kind, a.many) {
        (Some(d), ..) => d.clone(),
        (_, _, Many::Exactly(n)) => trf("{n} values separated by spaces", &[("n", &n.to_string())]),
        (_, _, Many::Several | Many::Repeat) => tr("values separated by spaces").into(),
        (_, Kind::Integer, _) => tr("whole number").into(),
        (_, Kind::Float, _) => tr("number").into(),
        (_, Kind::File, _) => tr("file").into(),
        (_, Kind::Folder, _) => tr("folder").into(),
        _ => String::new(),
    }
}

fn missed_text(m: Missed) -> &'static str {
    match m {
        Missed::Computed => tr("made while the script runs"),
        Missed::Decorator => tr("options added by a decorator of the project"),
        Missed::InnerGroup => tr("options of a group inside another one"),
    }
}

impl Workspace {
    /// Alt+Enter in a script with a command line.
    pub(super) fn script_form_item(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Option<PopupItem> {
        has_arguments(ed.read(cx)).then(|| PopupItem {
            label: tr("Run with a form…").into(),
            detail: tr("the script's arguments as fields").into(),
            hint: String::new(),
            target: Target::Intention(Box::new(Intent::ScriptForm)),
        })
    }

    /// The gutter menu on the ▶ of a script.
    pub(super) fn script_form_menu(&self, ed: &Entity<Editor>, line: usize, cx: &gpui::App) -> Vec<Entry> {
        let e = ed.read(cx);
        if e.run_target(line) != Some(&RunTarget::Script) || !has_arguments(e) {
            return Vec::new();
        }
        let run: super::menu_ui::MenuFn = Rc::new(|this, window, cx| this.run_with_form(window, cx));
        vec![Entry::Item { label: tr(keymap::Action::RunWithForm.info().title).into(), shortcut: String::new(), enabled: true, run }, Entry::Separator]
    }

    /// Run with a Form…: for the script in the editor.
    pub(super) fn run_with_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, text)) = self.active_editor().and_then(|e| {
            let e = e.read(cx);
            Some((e.path.clone().filter(|_| e.is_python())?, e.text_string()))
        }) else {
            return self.show_toast(tr("Open the script first").into(), true, cx);
        };
        self.reload_runs(cx);
        let target = run::relativize(&self.root, &path);
        let parameters = self.runs.file.configurations.iter().find(|c| c.kind == run::RunKind::Python && !c.module && c.target == target).map(|c| c.parameters.clone());
        self.read_script(path.clone(), Some(text), From::Script(path), parameters.unwrap_or_default(), window, cx);
    }

    /// The button of the Parameters field: the script or the module of the configuration.
    pub(super) fn form_for_dialog(&mut self, cfg: &RunConfig, window: &mut Window, cx: &mut Context<Self>) {
        let target = cfg.target.trim();
        let script = if cfg.module {
            let base = self.root.join(target.replace('.', "/"));
            [base.with_extension("py"), base.join("__main__.py")].into_iter().find(|p| p.is_file())
        } else {
            Some(run::resolve(&self.root, target)).filter(|p| p.is_file())
        };
        let Some(script) = script else {
            return self.show_toast(tr("The script of this configuration is not found").into(), true, cx);
        };
        let open = self.editors().find(|e| e.read(cx).path.as_deref() == Some(&script)).map(|e| e.read(cx).text_string());
        let cwd = match cfg.working_directory.trim() {
            "" if cfg.module => self.root.clone(),
            "" => script.parent().unwrap_or(&self.root).to_path_buf(),
            dir => run::resolve(&self.root, dir),
        };
        self.read_script(script, open, From::Dialog { target: target.to_string(), cwd }, cfg.parameters.clone(), window, cx);
    }

    /// Reads the script in the background, from the disk unless it is open, and shows its form.
    fn read_script(&mut self, script: PathBuf, text: Option<String>, from: From, parameters: String, window: &mut Window, cx: &mut Context<Self>) {
        let task = cx.background_executor().spawn(async move {
            let text = match text {
                Some(t) => t,
                None => std::fs::read_to_string(&script).map_err(|e| e.to_string())?,
            };
            let p = cli_args::program(&text).ok_or_else(|| tr("No arguments of argparse, click or typer found in this file").to_string())?;
            let v = script_form::read(&p, &parameters);
            Ok::<_, String>((p, v))
        });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok((p, v)) => this.show_form(from, p, v, window, cx),
                Err(e) => this.show_toast(e, true, cx),
            });
        })
        .detach();
    }

    fn show_form(&mut self, from: From, program: Program, v: Values, window: &mut Window, cx: &mut Context<Self>) {
        // The configurations dialog may have been closed meanwhile.
        if matches!(from, From::Dialog { .. }) && self.runs.dialog.is_none() {
            return;
        }
        let mut d = FormDialog {
            from,
            command: v.command,
            rows: rows(&program, &v, cx),
            program,
            extra: field(&v.extra, cx),
            focus: cx.focus_handle(),
            at: 0,
            tried: false,
            scroll: ScrollHandle::new(),
            back: window.focused(cx),
        };
        d.focus_row(0, window, cx);
        self.building.form = Some(d);
        cx.notify();
    }

    fn close_script_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.building.form.take() else { return };
        match &d.back {
            Some(f) => window.focus(f),
            None => self.focus_editor(window, cx),
        }
        cx.notify();
    }

    /// Another command: what was typed into fields it has too stays.
    fn form_command(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.building.form.as_mut().filter(|d| d.command != i && i < d.program.commands.len()) else { return };
        let mut v = d.values(cx);
        let before = std::mem::replace(&mut v.command, i);
        let old = std::mem::take(&mut v.args);
        let was = &d.program.commands[before].args;
        v.args = d.program.commands[i].args.iter().map(|a| was.iter().position(|b| b.label() == a.label() && b.kind == a.kind).map_or(String::new(), |k| old[k].clone())).collect();
        d.rows = rows(&d.program, &v, cx);
        d.command = i;
        d.tried = false;
        let first = d.rows.iter().position(|r| !r.common).unwrap_or(0);
        d.focus_row(first, window, cx);
        cx.notify();
    }

    /// Save (`run`: and run). Not while a field is wrong: the first one gets the focus.
    pub(super) fn finish_form(&mut self, run_it: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.building.form.as_mut() else { return };
        d.tried = true;
        if let Some(bad) = d.rows.iter().position(|r| script_form::problem(&r.arg, &r.text(cx)).is_some()) {
            d.focus_row(bad, window, cx);
            return cx.notify();
        }
        let parameters = d.parameters(cx);
        match &d.from {
            From::Dialog { .. } => {
                self.close_script_form(window, cx);
                self.set_dialog_parameters(parameters, cx);
            }
            From::Script(path) => {
                let context = RunConfig::for_file(&self.root, path);
                self.close_script_form(window, cx);
                self.reload_runs(cx);
                let name = self.runs.file.use_for_file(context);
                let Some(c) = self.runs.file.configurations.iter_mut().find(|c| c.name == name) else { return };
                c.parameters = parameters;
                if !run_it {
                    c.temporary = false;
                }
                let cfg = c.clone();
                self.save_runs(cx);
                if run_it {
                    self.run_config(cfg, window, cx);
                } else {
                    self.status = trf("Saved '{name}'", &[("name", &name)]);
                }
            }
        }
        cx.notify();
    }

    fn form_cwd(&self) -> PathBuf {
        match self.building.form.as_ref().map(|d| &d.from) {
            Some(From::Script(p)) => p.parent().unwrap_or(&self.root).to_path_buf(),
            Some(From::Dialog { cwd, .. }) => cwd.clone(),
            None => self.root.clone(),
        }
    }

    fn form_pick(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.building.form.as_ref().and_then(|d| d.rows.get(i)) else { return };
        let (folder, many) = (r.arg.kind == Kind::Folder, r.arg.many != Many::One);
        let Some(editor) = r.editor.clone() else { return };
        let cwd = self.form_cwd();
        let rx = cx.prompt_for_paths(PathPromptOptions { files: !folder, directories: folder, multiple: many, prompt: Some(tr("Choose").into()) });
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let _ = cx.update(|_, cx| editor.update(cx, |e, cx| e.replace_all_text(&picked(&paths, &cwd, many), cx)));
        })
        .detach();
    }

    pub(super) fn script_form_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.building.form.as_mut() else { return false };
        let k = &e.keystroke;
        let at = d.focused(window, cx);
        let typing = d.rows.get(at).is_none_or(|r| r.editor.is_some());
        match k.key.as_str() {
            "escape" => self.close_script_form(window, cx),
            "enter" if !k.modifiers.shift && !k.modifiers.alt => {
                let run_it = matches!(d.from, From::Script(_));
                self.finish_form(run_it, window, cx);
            }
            "tab" | "up" | "down" if !k.modifiers.control && !k.modifiers.alt => {
                let back = k.key == "up" || k.modifiers.shift;
                let n = d.rows.len() + 1;
                d.focus_row(if back { (at + n - 1) % n } else { (at + 1) % n }, window, cx);
                cx.notify();
            }
            // Between the commands, wherever the focus is.
            "pageup" | "pagedown" if d.program.commands.len() > 1 => {
                let (n, i) = (d.program.commands.len(), d.command);
                self.form_command(if k.key == "pageup" { (i + n - 1) % n } else { (i + 1) % n }, window, cx);
            }
            "space" | "right" | "left" if !typing => {
                d.rows[at].step(k.key == "left");
                cx.notify();
            }
            _ => return !typing,
        }
        true
    }

    #[cfg(feature = "smoke")]
    pub(super) fn form_state(&self, cx: &gpui::App) -> Option<(Vec<String>, String)> {
        let d = self.building.form.as_ref()?;
        Some((d.rows.iter().map(|r| r.arg.label().to_string()).collect(), d.parameters(cx)))
    }

    /// Types into a row as the user would.
    #[cfg(feature = "smoke")]
    pub(super) fn script_form_set(&mut self, label: &str, text: &str, cx: &mut Context<Self>) {
        let Some(r) = self.building.form.as_mut().and_then(|d| d.rows.iter_mut().find(|r| r.arg.label() == label)) else {
            eprintln!("smoke-form: FAIL no field {label}");
            return;
        };
        match &r.editor {
            Some(e) => e.update(cx, |e, cx| e.replace_all_text(text, cx)),
            None => r.pick(text),
        }
        cx.notify();
    }

    pub(super) fn render_script_form(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.building.form.as_ref()?;
        let at = d.focused(window, cx);
        let (name, for_dialog) = match &d.from {
            From::Script(p) => (run::relativize(&self.root, p), false),
            From::Dialog { target, .. } => (target.clone(), true),
        };
        let tool = match d.program.tool {
            Tool::Argparse => "argparse",
            Tool::Click => "click",
            Tool::Typer => "typer",
        };
        let muted = |text: String| div().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(text);
        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().one_line().font_family(mono_font()).text_size(ui_px(12.5)).child(name.clone()))
            .child(div().flex_none().px(px(6.)).rounded(px(4.)).bg(Theme::selection_row()).text_size(ui_px(11.)).text_color(Theme::text_muted()).child(tool));
        let commands = (d.program.commands.len() > 1).then(|| {
            div().flex_none().flex().flex_wrap().gap(px(5.)).children(d.program.commands.iter().enumerate().map(|(i, c)| {
                let label = if c.name.is_empty() { tr("no command").to_string() } else { c.name.clone() };
                ui_kit::chip(("form-command", i), label, i == d.command, false).on_click(cx.listener(move |this, _, w, cx| this.form_command(i, w, cx)))
            }))
        });
        let about = d.program.commands.get(d.command).map(|c| c.help.clone()).filter(|h| !h.is_empty()).unwrap_or_else(|| d.program.about.clone());

        let mut list: Vec<AnyElement> = d.rows.iter().enumerate().map(|(i, r)| self.form_row(d, i, r, at == i, cx)).collect();
        list.push(
            self.form_line(tr("Other arguments").to_string(), false, false)
                .child(div().flex_1().min_w_0().child(ui_kit::editor_field(&d.extra, tr("added at the end as they are"), at == d.rows.len(), false, ui_kit::CONTROL_H, cx)))
                .into_any_element(),
        );
        let unread = (!d.program.unread.is_empty()).then(|| {
            let places: Vec<String> = d.program.unread.iter().take(4).map(|u| trf("line {n}: {what}", &[("n", &(u.line + 1).to_string()), ("what", missed_text(u.what))])).collect();
            let more = if d.program.unread.len() > 4 { "…" } else { "" };
            muted(trf("Not in the form, because the script is only read: {places}", &[("places", &format!("{}{more}", places.join("; ")))]))
        });
        // The command as it will be run.
        let line = format!("python {}{} {}", if name.ends_with(".py") || name.ends_with(".pyw") { "" } else { "-m " }, script_form::quoted(&name), d.parameters(cx));
        let preview = div()
            .flex_none()
            .mt(px(10.))
            .px(px(10.))
            .py(px(7.))
            .rounded(px(ui_kit::RADIUS))
            .bg(Theme::editor_bg())
            .border_1()
            .border_color(Theme::divider())
            .font_family(mono_font())
            .text_size(ui_px(12.))
            .max_h(ui_px(64.))
            .id("form-preview")
            .overflow_y_scroll()
            .child(line.trim_end().to_string());
        let (save, primary) = if for_dialog { (tr("OK"), true) } else { (tr("Save"), false) };
        let hint = if d.program.commands.len() > 1 { tr("Tab next field · Page Up and Page Down the command") } else { tr("Tab next field · Space changes a choice") };
        let body = dialog_frame("script-form", 720., tr("Run with a Form"))
            .child(header)
            .when(!about.is_empty(), |b| b.child(div().flex_none().pt(px(4.)).text_size(ui_px(12.5)).text_color(Theme::text_muted()).child(about)))
            .children(commands.map(|c| c.pt(px(10.))))
            .child(div().id("form-rows").track_scroll(&d.scroll).flex_1().min_h_0().overflow_y_scroll().mt(px(10.)).pr(px(8.)).flex().flex_col().gap(px(9.)).children(list))
            .children(unread.map(|u| u.flex_none().pt(px(8.))))
            .child(preview)
            .child(
                div()
                    .flex_none()
                    .pt(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .track_focus(&d.focus)
                    .child(div().flex_1().min_w_0().one_line().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(hint))
                    .child(ui_kit::button("form-cancel", tr("Cancel"), true, false).on_click(cx.listener(|this, _, w, cx| this.close_script_form(w, cx))))
                    .child(ui_kit::button("form-save", save, true, primary).on_click(cx.listener(|this, _, w, cx| this.finish_form(false, w, cx))))
                    .when(!for_dialog, |x| x.child(ui_kit::button("form-run", tr("Run"), true, true).on_click(cx.listener(|this, _, w, cx| this.finish_form(true, w, cx))))),
            );
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(30.)).occlude().child(body).into_any_element())
    }

    /// A row with its label on the left.
    fn form_line(&self, label: String, required: bool, mono: bool) -> gpui::Div {
        div().flex_none().flex().items_start().gap(px(12.)).child(
            div()
                .w(ui_px(170.))
                .flex_none()
                .h(ui_px(ui_kit::CONTROL_H))
                .flex()
                .items_center()
                .gap(px(3.))
                .child(div().min_w_0().one_line().when(mono, |d| d.font_family(mono_font())).text_size(ui_px(12.5)).child(label))
                .when(required, |d| d.child(div().flex_none().text_color(Theme::error()).child("*"))),
        )
    }

    fn form_row(&self, d: &FormDialog, i: usize, r: &Row, active: bool, cx: &mut Context<Self>) -> AnyElement {
        let problem = d.problem(r, cx);
        let a = &r.arg;
        let control: AnyElement = if let Some(e) = &r.editor {
            let picker = matches!(a.kind, Kind::File | Kind::Folder);
            div()
                .flex()
                .gap(px(6.))
                .child(div().flex_1().min_w_0().child(ui_kit::editor_field(e, placeholder(a), active, problem.is_some(), ui_kit::CONTROL_H, cx)))
                .when(picker, |x| {
                    let icon = if a.kind == Kind::Folder { "folder" } else { "file" };
                    x.child(div().id(("form-pick", i)).child(ui_kit::icon_button("form-pick-button", icon, true)).on_click(cx.listener(move |this, _, w, cx| this.form_pick(i, w, cx))))
                })
                .into_any_element()
        } else if matches!(a.kind, Kind::Flag { off: None }) {
            let help: gpui::SharedString = if a.help.is_empty() { tr("add it").into() } else { a.help.clone().into() };
            div()
                .min_h(ui_px(ui_kit::CONTROL_H))
                .flex()
                .items_center()
                .child(ui_kit::checkbox(("form-flag", i), r.value == ON, active, help, "").on_click(cx.listener(move |this, _, w, cx| this.form_press(i, None, w, cx))))
                .into_any_element()
        } else {
            div()
                .min_h(ui_px(ui_kit::CONTROL_H))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(5.))
                .children(r.chips().into_iter().enumerate().map(|(k, (label, value))| {
                    let label = match &a.default {
                        // The default is named on its chip.
                        Some(d) if value.is_empty() && !matches!(a.kind, Kind::Count) => format!("{label}: {d}"),
                        _ => label,
                    };
                    let on = r.on(&value);
                    ui_kit::chip(("form-chip", i * 1000 + k), label, on, active && on).on_click(cx.listener(move |this, _, w, cx| this.form_press(i, Some(value.clone()), w, cx)))
                }))
                .into_any_element()
        };
        let mut below = Vec::new();
        if let Some(p) = &problem {
            below.push(div().text_color(Theme::error()).child(problem_text(p)));
        }
        if !a.help.is_empty() && !matches!(a.kind, Kind::Flag { off: None }) {
            below.push(div().text_color(Theme::text_dim()).child(a.help.clone()));
        }
        if let (Kind::Choice(c), true) = (&a.kind, r.editor.is_some()) {
            below.push(div().text_color(Theme::text_dim()).one_line().child(c.iter().take(40).cloned().collect::<Vec<_>>().join(", ")));
        }
        self.form_line(a.label().to_string(), a.required, true)
            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(3.)).child(control).children(below.into_iter().map(|b| b.text_size(ui_px(11.5)))))
            .into_any_element()
    }

    /// A click on a chip (its value) or a checkbox.
    fn form_press(&mut self, i: usize, value: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.building.form.as_mut() else { return };
        let Some(r) = d.rows.get_mut(i) else { return };
        match value {
            Some(v) => r.pick(&v),
            None => r.step(false),
        }
        d.at = i;
        window.focus(&d.focus);
        cx.notify();
    }
}

fn has_arguments(e: &Editor) -> bool {
    if !e.is_python() || e.buffer.len_chars() > MENU_LIMIT {
        return false;
    }
    let text = e.text_string();
    e.tree_copy().is_some_and(|t| cli_args::program_of(&t, &text).is_some())
}

/// Chosen paths as a field's text: relative to where the script runs when they are in there.
fn picked(paths: &[PathBuf], cwd: &Path, many: bool) -> String {
    let all: Vec<String> = paths.iter().map(|p| p.strip_prefix(cwd).unwrap_or(p).to_string_lossy().into_owned()).collect();
    if many {
        all.iter().map(|p| script_form::quoted(p)).collect::<Vec<_>>().join(" ")
    } else {
        all.into_iter().next().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chosen_paths() {
        let cwd = Path::new("work");
        assert_eq!(picked(&[cwd.join("a b.txt")], cwd, false), "a b.txt");
        assert_eq!(picked(&[cwd.join("a b.txt"), PathBuf::from("other")], cwd, true), "\"a b.txt\" other");
    }

    #[test]
    fn several_choices_on_chips() {
        let p = cli_args::program("import argparse\np = argparse.ArgumentParser()\np.add_argument('--x', choices=['a', 'b c'], action='append')\np.add_argument('-v', action='count')\n").unwrap();
        let mut rows: Vec<Row> = p.commands[0].args.iter().map(|a| Row { arg: a.clone(), common: false, editor: None, value: String::new() }).collect();
        let chips = rows[0].chips();
        assert_eq!(chips.len(), 3);
        rows[0].pick(&chips[2].1);
        rows[0].pick(&chips[1].1);
        assert_eq!(rows[0].value, "\"b c\" a");
        assert!(rows[0].on(&chips[2].1));
        rows[0].pick(&chips[2].1);
        assert_eq!(rows[0].value, "a");
        rows[1].step(true);
        assert_eq!(rows[1].value, "3");
        rows[1].step(false);
        assert_eq!(rows[1].value, "");
    }
}
