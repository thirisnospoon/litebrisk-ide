//! Build an Executable…: the few choices PyInstaller needs (`run::freeze`), the build as an
//! ordinary run configuration, and then what came out of it: the file with Show and Run, or
//! why it failed in plain words with the way to repair it.

use super::building::{field, labelled};
use super::git_merge_ui::dialog_frame;
use super::install_offer_ui::{InstallOffer, Then};
use super::Workspace;
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Entity, FocusHandle, Focusable, KeyDownEvent, PathPromptOptions, Window};
use i18n::{tr, trf};
use run::freeze::{self, Build, Cause, Problem};
use run::RunConfig;
use std::path::{Path, PathBuf};

pub(super) struct ExecutableDialog {
    script: Entity<Editor>,
    name: Entity<Editor>,
    icon: Entity<Editor>,
    data: Entity<Editor>,
    hidden: Entity<Editor>,
    one_file: bool,
    windowed: bool,
    error: Option<String>,
    focus: FocusHandle,
    back: Option<FocusHandle>,
}

/// The end of a build, or of the program it made.
pub(super) struct Outcome {
    build: Build,
    /// The size of what was made; `None`: the build failed.
    made: Option<u64>,
    /// The program was run and failed with this code.
    ran: Option<i32>,
    causes: Vec<Cause>,
    focus: FocusHandle,
    back: Option<FocusHandle>,
}

/// The build that goes on, or whose program runs.
pub(super) struct Going {
    build: Build,
    /// The name of its run.
    run: String,
    /// The program, not the build.
    program: bool,
}

impl Going {
    pub(super) fn is_run(&self, name: &str) -> bool {
        self.run == name
    }
}

impl ExecutableDialog {
    pub(super) fn fields(&self) -> Vec<Entity<Editor>> {
        [&self.script, &self.name, &self.icon, &self.data, &self.hidden].into_iter().cloned().collect()
    }

    fn build(&self, cx: &gpui::App) -> Build {
        let text = |e: &Entity<Editor>| e.read(cx).text_string().trim().to_string();
        let list = |e: &Entity<Editor>| text(e).split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        Build { script: text(&self.script), name: text(&self.name), one_file: self.one_file, windowed: self.windowed, icon: text(&self.icon), data: list(&self.data), hidden: list(&self.hidden) }
    }
}

fn problem_text(p: &Problem) -> String {
    match p {
        Problem::NoScript => tr("Choose the script to start").into(),
        Problem::Missing(f) => trf("There is no file or folder {path}", &[("path", f)]),
        Problem::Icon => tr("Windows needs an .ico file for the icon").into(),
        Problem::Name => tr("The name has characters a file name cannot have").into(),
    }
}

/// What a cause means and what helps.
fn cause_text(c: &Cause) -> String {
    match c {
        Cause::HiddenImport(m) => trf("The program needs the module {module}, which PyInstaller did not see: it is imported by name while the program runs. Add it to the modules and build again.", &[("module", m)]),
        Cause::NotInstalled(m) => trf("The module {module} was asked for and is not installed in the project's environment. Install it, or take it out of the modules if its name is wrong.", &[("module", m)]),
        Cause::DataFile(f) => trf("The program did not find {path}. Add it to the files and folders. In the program, build its path from the folder of the script (Path(__file__).parent), not from the current folder.", &[("path", f)]),
        Cause::NoSuchData(f) => trf("PyInstaller did not find {path}, which was to be added.", &[("path", f)]),
        Cause::Antivirus => tr("The antivirus stopped the build or removed the result. It often takes programs packed into one file for a threat: build a folder instead of one file, or allow the dist folder in the antivirus.").into(),
        Cause::InUse(f) if f.is_empty() => tr("The old result cannot be replaced: it is running, or its folder is open in another program.").into(),
        Cause::InUse(f) => trf("{path} cannot be replaced: it is running, or its folder is open in another program.", &[("path", f)]),
        Cause::Icon => tr("The icon cannot be used. Windows needs an .ico file; other pictures are turned into one only when Pillow is installed.").into(),
        Cause::NoSharedPython => tr("This Python was built without a shared library, and PyInstaller needs one. Use the Python of the system or of uv, or build yours with --enable-shared.").into(),
        Cause::Recursion => tr("PyInstaller went too deep into the imports. Large libraries that the program does not use can be left out with --exclude-module in the parameters of the run configuration.").into(),
        Cause::DiskFull => tr("The disk is full.").into(),
    }
}

fn size_text(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1 << 20) as f64)
}

/// What is chosen, and what came of the last build: the size of the file, why it failed.
#[cfg(feature = "smoke")]
type ExecutableState = (Option<Build>, Option<(Option<u64>, Vec<Cause>)>);

impl Workspace {
    /// Build an Executable…: with the choices of the last time, else for the script in the
    /// editor.
    pub(super) fn build_executable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.require_trust(cx) {
            return;
        }
        let open = self.active_editor().and_then(|e| e.read(cx).path.clone().filter(|_| e.read(cx).is_python())).filter(|p| p.starts_with(&self.root));
        let script = open.map(|p| run::relativize(&self.root, &p)).unwrap_or_default();
        let build = match freeze::load(&self.root) {
            Some(b) if b.script == script || script.is_empty() || run::resolve(&self.root, &b.script).is_file() => b,
            _ => Build { script, one_file: true, ..Default::default() },
        };
        self.show_executable(build, window, cx);
    }

    fn show_executable(&mut self, b: Build, window: &mut Window, cx: &mut Context<Self>) {
        let back = self.building.outcome.take().and_then(|o| o.back).or_else(|| window.focused(cx));
        let d = ExecutableDialog {
            script: field(&b.script, cx),
            name: field(&b.name, cx),
            icon: field(&b.icon, cx),
            data: field(&b.data.join(";"), cx),
            hidden: field(&b.hidden.join(";"), cx),
            one_file: b.one_file,
            windowed: b.windowed,
            error: None,
            focus: cx.focus_handle(),
            back,
        };
        window.focus(&d.script.read(cx).focus_handle(cx));
        self.building.executable = Some(d);
        cx.notify();
    }

    fn close_executable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let back = match (self.building.executable.take(), self.building.outcome.take()) {
            (Some(d), _) => d.back,
            (_, Some(o)) => o.back,
            _ => return,
        };
        match back {
            Some(f) => window.focus(&f),
            None => self.focus_editor(window, cx),
        }
        cx.notify();
    }

    /// Build: keeps the choices and runs PyInstaller.
    pub(super) fn start_executable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.building.executable.as_mut() else { return };
        let b = d.build(cx);
        if let Some(p) = b.problem(&self.root) {
            d.error = Some(problem_text(&p));
            return cx.notify();
        }
        if let Err(e) = freeze::save(&self.root, &b) {
            d.error = Some(trf("Cannot remember the choices: {error}", &[("error", &e.to_string())]));
            return cx.notify();
        }
        self.close_executable(window, cx);
        self.run_executable_build(b, window, cx);
    }

    /// Runs the build as a run configuration, once PyInstaller is installed.
    pub(super) fn run_executable_build(&mut self, b: Build, window: &mut Window, cx: &mut Context<Self>) {
        let config = b.config(&self.root);
        self.reload_runs(cx);
        let python = match self.ssh_for(&config, cx) {
            Some(_) => return self.show_toast(tr("The project's interpreter is on another machine: choose a local one to build an executable for this computer").into(), true, cx),
            None => self.interpreter(cx).map(|i| i.path),
        };
        let Some(python) = python else {
            return self.show_toast(tr("No Python interpreter configured: create a .venv or install Python").into(), true, cx);
        };
        if run::pytest::has_package(&python, freeze::MODULE) == Some(false) {
            self.install_offer = Some(InstallOffer { package: freeze::PACKAGE, python, then: Then::Executable(Box::new(b)) });
            return cx.notify();
        }
        // The configuration of the last build of this program is the one to change.
        let name = match self.runs.file.configurations.iter_mut().find(|c| c.name == config.name && c.module && c.target == freeze::MODULE) {
            Some(c) => {
                c.parameters = config.parameters.clone();
                c.name.clone()
            }
            None => self.runs.file.use_for_file(RunConfig { temporary: true, ..config }),
        };
        self.save_runs(cx);
        let Some(cfg) = self.runs.file.get(&name).cloned() else { return };
        self.building.going = Some(Going { build: b, run: name, program: false });
        self.run_config(cfg, window, cx);
    }

    /// A run ended: the build, or the program it made.
    pub(super) fn executable_ended(&mut self, name: &str, code: Option<i32>, output: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(g) = self.building.going.take_if(|g| g.is_run(name)) else { return };
        // Stopped by the user, or the program ended well: nothing to say.
        let Some(code) = code.filter(|c| !g.program || *c != 0) else { return };
        let exe = g.build.result(&self.root);
        let causes = if code == 0 { Vec::new() } else { freeze::causes(output, g.program) };
        let one_file = g.build.one_file;
        let found = exe.clone();
        let task = cx.background_executor().spawn(async move { found.is_file().then(|| freeze::size(&found, one_file)) });
        let (build, ran) = (g.build, g.program.then_some(code));
        cx.spawn_in(window, async move |this, cx| {
            let size = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let mut causes = causes;
                // PyInstaller ended well and the file is gone: an antivirus took it.
                if code == 0 && size.is_none() {
                    causes.push(Cause::Antivirus);
                }
                let made = size.filter(|_| code == 0 || ran.is_some());
                let back = window.focused(cx);
                let focus = cx.focus_handle();
                window.focus(&focus);
                this.building.outcome = Some(Outcome { build, made, ran, causes, focus, back });
                cx.notify();
            });
        })
        .detach();
    }

    /// Run: the executable itself, in the Run window.
    pub(super) fn run_executable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(o) = self.building.outcome.take() else { return };
        let exe = o.build.result(&self.root);
        let name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let cwd = exe.parent().unwrap_or(&self.root).to_path_buf();
        self.building.going = Some(Going { build: o.build, run: name.clone(), program: true });
        let cfg = RunConfig { name, target: run::relativize(&self.root, &exe), ..Default::default() };
        self.run_command(cfg, run::Command { program: exe, args: Vec::new(), cwd, env: Default::default() }, window, cx);
        cx.notify();
    }

    /// Adds what was missing and builds again.
    fn repair_executable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(o) = self.building.outcome.take() else { return };
        let Some(b) = repaired(&o.build, &o.causes, &self.root) else { return };
        if let Err(e) = freeze::save(&self.root, &b) {
            return self.show_toast(trf("Cannot remember the choices: {error}", &[("error", &e.to_string())]), true, cx);
        }
        self.run_executable_build(b, window, cx);
    }

    fn pick_for_executable(&mut self, to: &Entity<Editor>, add: bool, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (to, root) = (to.clone(), self.root.clone());
        let rx = cx.prompt_for_paths(PathPromptOptions { files: !folder, directories: folder, multiple: add, prompt: Some(tr("Choose").into()) });
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let _ = cx.update(|_, cx| {
                to.update(cx, |e, cx| {
                    let mut all: Vec<String> = if add { e.text_string().split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect() } else { Vec::new() };
                    all.extend(paths.iter().map(|p| run::relativize(&root, p)));
                    e.replace_all_text(&all.join(";"), cx);
                });
            });
        })
        .detach();
    }

    pub(super) fn executable_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let k = &e.keystroke;
        if let Some(o) = &self.building.outcome {
            match k.key.as_str() {
                "escape" => self.close_executable(window, cx),
                "enter" if o.ran.is_none() && o.made.is_some() => self.run_executable(window, cx),
                "enter" if repaired(&o.build, &o.causes, &self.root).is_some() => self.repair_executable(window, cx),
                _ => {}
            }
            return true;
        }
        let Some(d) = self.building.executable.as_mut() else { return false };
        match k.key.as_str() {
            "escape" => self.close_executable(window, cx),
            "enter" => self.start_executable(window, cx),
            "tab" => {
                let all = d.fields();
                let n = all.len();
                let at = all.iter().position(|e| e.read(cx).focus_handle(cx).is_focused(window)).unwrap_or(n - 1);
                let to = if k.modifiers.shift { (at + n - 1) % n } else { (at + 1) % n };
                window.focus(&all[to].read(cx).focus_handle(cx));
                cx.notify();
            }
            _ => return false,
        }
        true
    }

    #[cfg(feature = "smoke")]
    pub(super) fn executable_state(&self, cx: &gpui::App) -> ExecutableState {
        (self.building.executable.as_ref().map(|d| d.build(cx)), self.building.outcome.as_ref().map(|o| (o.made, o.causes.clone())))
    }

    pub(super) fn render_executable(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let body = match (&self.building.outcome, &self.building.executable) {
            (Some(o), _) => self.render_outcome(o, cx),
            (None, Some(d)) => self.render_choices(d, window, cx),
            _ => return None,
        };
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(40.)).occlude().child(body).into_any_element())
    }

    fn render_choices(&self, d: &ExecutableDialog, window: &Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let input = |e: &Entity<Editor>, placeholder: &'static str, cx: &mut Context<Self>| {
            let on = e.read(cx).focus_handle(cx).is_focused(window);
            div().flex_1().min_w_0().child(ui_kit::editor_field(e, placeholder, on, false, ui_kit::CONTROL_H, cx))
        };
        let pick = |id: &'static str, icon: &'static str, e: &Entity<Editor>, add: bool, folder: bool, cx: &mut Context<Self>| {
            let e = e.clone();
            ui_kit::icon_button(id, icon, true).on_click(cx.listener(move |this, _, w, cx| this.pick_for_executable(&e, add, folder, w, cx)))
        };
        type Set = fn(&mut ExecutableDialog);
        let pair = |id: &'static str, options: [(&'static str, bool, Set); 2], cx: &mut Context<Self>| {
            div().h(ui_px(ui_kit::CONTROL_H)).flex().items_center().gap(px(5.)).children(options.into_iter().enumerate().map(|(i, (label, on, set))| {
                ui_kit::chip((id, i), label.to_string(), on, false).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(d) = this.building.executable.as_mut() {
                        set(d);
                    }
                    cx.notify();
                }))
            }))
        };
        let b = d.build(cx);
        let result = run::relativize(&self.root, &b.result(&self.root));
        let files = pair("exe-one", [(tr("One file"), d.one_file, |d| d.one_file = true), (tr("Folder"), !d.one_file, |d| d.one_file = false)], cx)
            .child(div().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(if d.one_file { tr("easy to hand over; unpacks itself on every start") } else { tr("starts at once; the whole folder is handed over") }));
        let console = pair("exe-console", [(tr("Console"), !d.windowed, |d| d.windowed = false), (tr("Window"), d.windowed, |d| d.windowed = true)], cx)
            .child(div().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(if d.windowed { tr("no console: its prints and errors are not seen") } else { tr("a program for the terminal, or one still being tested") }));
        let row = |label: &'static str, control: gpui::Div| labelled(tr(label), 150., control);
        dialog_frame("executable", 660., tr("Build an Executable"))
            .child(
                div()
                    .id("exe-fields")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .child(row(i18n::mark("Script:"), div().flex().gap(px(6.)).child(input(&d.script, tr("main.py (relative to the project)"), cx)).child(pick("exe-script", "file", &d.script, false, false, cx))))
                    .child(row(i18n::mark("Name:"), div().flex().child(input(&d.name, tr("as the script"), cx))))
                    .child(row(i18n::mark("Result:"), files))
                    .child(row(i18n::mark("Kind:"), console))
                    .child(row(i18n::mark("Icon:"), div().flex().gap(px(6.)).child(input(&d.icon, if cfg!(windows) { tr("none (.ico)") } else { tr("none") }, cx)).child(pick("exe-icon", "file", &d.icon, false, false, cx))))
                    .child(row(
                        i18n::mark("Files and folders:"),
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(input(&d.data, tr("assets;config.json (what the program reads)"), cx))
                            .child(pick("exe-data", "file", &d.data, true, false, cx))
                            .child(pick("exe-data-dir", "folder", &d.data, true, true, cx)),
                    ))
                    .child(row(i18n::mark("Also these modules:"), div().flex().child(input(&d.hidden, tr("only when the program misses one: package.plugin"), cx)))),
            )
            .children(d.error.clone().map(|e| div().flex_none().pt(px(8.)).text_size(ui_px(12.5)).text_color(Theme::error()).child(e)))
            .child(
                div()
                    .flex_none()
                    .pt(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .track_focus(&d.focus)
                    .child(div().flex_1().min_w_0().one_line().text_size(ui_px(11.5)).text_color(Theme::text_dim()).when(!b.script.is_empty(), |x| x.child(trf("PyInstaller makes {path}", &[("path", &result)]))))
                    .child(ui_kit::button("exe-cancel", tr("Cancel"), true, false).on_click(cx.listener(|this, _, w, cx| this.close_executable(w, cx))))
                    .child(ui_kit::button("exe-build", tr("Build"), true, true).on_click(cx.listener(|this, _, w, cx| this.start_executable(w, cx)))),
            )
    }

    fn render_outcome(&self, o: &Outcome, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let exe = o.build.result(&self.root);
        let path = run::relativize(&self.root, &exe);
        let good = o.made.is_some() && o.ran.is_none();
        let title = match (o.ran, good) {
            (Some(_), _) => tr("The Program Failed"),
            (None, true) => tr("The Executable Is Ready"),
            (None, false) => tr("The Build Failed"),
        };
        let first = match (o.ran, o.made) {
            (Some(code), _) => trf("{path} ended with exit code {code}.", &[("path", &path), ("code", &code.to_string())]),
            (None, Some(size)) => format!("{path}  ·  {}", size_text(size)),
            (None, None) => tr("PyInstaller did not make the program. Its output is in the Run window.").into(),
        };
        let mut said: Vec<String> = o.causes.iter().map(cause_text).collect();
        if said.is_empty() && !good {
            said.push(match (o.ran.is_some(), o.build.windowed) {
                (true, true) => tr("A program without a console shows no error. Build it with a console to see what is wrong.").into(),
                (true, false) => tr("Its output is in the Run window: the last lines say why.").into(),
                (false, _) => tr("No usual reason is recognized: look for the first line with ERROR.").into(),
            });
        }
        if good && cfg!(windows) && o.build.one_file {
            said.push(tr("On another computer Windows may warn about an unknown publisher: the file has no signature.").into());
        }
        let reveal = if platform::fs::FILE_MANAGER == "Explorer" { tr("Show in Explorer") } else { tr("Show in Files") };
        let repair = repaired(&o.build, &o.causes, &self.root).is_some();
        let (show, b) = (exe, o.build.clone());
        let show = if o.made.is_some() { show } else { self.root.clone() };
        dialog_frame("executable-result", 560., title)
            .child(div().flex_none().track_focus(&o.focus).font_weight(gpui::FontWeight::MEDIUM).child(first))
            .child(div().id("exe-said").flex_1().min_h_0().overflow_y_scroll().pt(px(8.)).flex().flex_col().gap(px(8.)).text_size(ui_px(12.5)).text_color(Theme::text_muted()).children(said.into_iter().map(|s| div().child(s))))
            .child(
                div()
                    .flex_none()
                    .pt(px(16.))
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(8.))
                    .child(ui_kit::button("exe-close", tr("Close"), true, false).on_click(cx.listener(|this, _, w, cx| this.close_executable(w, cx))))
                    .when(o.made.is_some(), |x| x.child(ui_kit::button("exe-show", reveal, true, false).on_click(move |_, _, cx| cx.reveal_path(&show))))
                    .when(!good, |x| x.child(ui_kit::button("exe-change", tr("Change the Choices…"), true, !repair).on_click(cx.listener(move |this, _, w, cx| this.show_executable(b.clone(), w, cx)))))
                    .when(repair, |x| x.child(ui_kit::button("exe-repair", tr("Add and Build Again"), true, true).on_click(cx.listener(|this, _, w, cx| this.repair_executable(w, cx)))))
                    .when(good, |x| x.child(ui_kit::button("exe-run", tr("Run"), true, true).on_click(cx.listener(|this, _, w, cx| this.run_executable(w, cx))))),
            )
    }
}

/// The build with what its failures miss added; `None` when that is not something to add.
fn repaired(b: &Build, causes: &[Cause], root: &Path) -> Option<Build> {
    let mut new = b.clone();
    for c in causes {
        match c {
            Cause::HiddenImport(m) if !new.hidden.contains(m) => new.hidden.push(m.clone()),
            Cause::DataFile(f) => {
                // Only a file of the project that is there, by the path the program asked for.
                let path = Path::new(f);
                let rel = if path.is_absolute() { unpacked(path) } else { Some(path.to_path_buf()) };
                let found = rel.filter(|r| root.join(r).exists()).map(|r| r.to_string_lossy().replace('\\', "/"));
                if let Some(r) = found.filter(|r| !new.data.contains(r)) {
                    new.data.push(r);
                }
            }
            _ => {}
        }
    }
    (new != *b).then_some(new)
}

/// `C:\Temp\_MEI1234\assets\a.png`, `dist\app\_internal\assets\a.png` → `assets\a.png`.
fn unpacked(p: &Path) -> Option<PathBuf> {
    let mut parts = p.components();
    parts.by_ref().find(|c| {
        let c = c.as_os_str().to_string_lossy();
        c.starts_with("_MEI") || c == "_internal"
    })?;
    Some(parts.collect()).filter(|p: &PathBuf| p.components().next().is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_repair_adds() {
        let root = std::env::temp_dir().join(format!("litebrisk-repair-{}", std::process::id()));
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::write(root.join("assets/a.png"), "").unwrap();
        let b = Build { script: "a.py".into(), ..Default::default() };
        let missing = Path::new("tmp").join("_MEI123").join("assets").join("a.png");
        let missing = std::env::temp_dir().join(missing).to_string_lossy().into_owned();
        let new = repaired(&b, &[Cause::HiddenImport("x.y".into()), Cause::DataFile(missing), Cause::DataFile("gone.txt".into())], &root).unwrap();
        assert_eq!((new.hidden, new.data), (vec!["x.y".to_string()], vec!["assets/a.png".to_string()]));
        assert_eq!(repaired(&b, &[Cause::Antivirus, Cause::DataFile("gone.txt".into())], &root), None);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(unpacked(Path::new("a/b")), None);
    }
}
