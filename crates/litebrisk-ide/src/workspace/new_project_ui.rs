//! File › New Project: a template, a name and a location, the Python and how packages are
//! installed, Git and GitHub, in one dialog. Creating runs `scaffold`'s steps one after
//! another in the background, each shown with its state; the project then opens.

use super::folder_picker_ui::Purpose;
use super::git_merge_ui::dialog_frame;
use super::git_ui::checkbox;
use super::menu_ui::Entry;
use super::Workspace;
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, Context, Entity, FocusHandle, Focusable, KeyDownEvent, Pixels, Point, Window};
use i18n::{tr, trf};
use scaffold::{GitHub, Options, Packages, Python, Step, Template, Tools};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A choice in the Python menu.
#[derive(Clone, Debug, PartialEq)]
enum PyChoice {
    Installed(run::Interpreter),
    /// A version uv downloads.
    Download(String),
}

impl PyChoice {
    fn label(&self) -> String {
        match self {
            PyChoice::Installed(i) => {
                let v = if i.version.is_empty() { "Python".to_string() } else { format!("Python {}", i.version) };
                format!("{v} · {}", i.path.display())
            }
            PyChoice::Download(v) => trf("Python {version} (uv downloads it)", &[("version", v)]),
        }
    }

    fn python(&self) -> Python {
        match self {
            PyChoice::Installed(i) => Python::Installed { path: i.path.clone(), version: i.version.clone() },
            PyChoice::Download(v) => Python::Uv(v.clone()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StepState {
    Waiting,
    Running,
    Done,
    Failed,
}

struct Running {
    started: Instant,
    opts: Options,
    steps: Vec<(Step, String)>,
    states: Arc<Mutex<Vec<StepState>>>,
    cancel: Arc<AtomicBool>,
    /// The error of the failed step; set when it ends.
    error: Option<String>,
    finished: bool,
}

pub(super) struct NewProjectDialog {
    name: Entity<Editor>,
    location: Entity<Editor>,
    template: usize,
    /// `None` while Python, uv, git and gh are looked for.
    tools: Option<Tools>,
    choices: Vec<PyChoice>,
    python: Option<usize>,
    packages: Packages,
    git: bool,
    github: bool,
    private: bool,
    django_lts: bool,
    data_packages: bool,
    /// Installing uv ("More versions…"): its error when it failed.
    uv_install: Option<Result<(), String>>,
    python_at: Rc<Cell<Point<Pixels>>>,
    focus: FocusHandle,
    running: Option<Running>,
    error: Option<String>,
}

impl NewProjectDialog {
    pub(super) fn fields(&self) -> [Entity<Editor>; 2] {
        [self.name.clone(), self.location.clone()]
    }
}

fn field(text: &str, cx: &mut Context<Workspace>) -> Entity<Editor> {
    cx.new(|cx| {
        let mut e = Editor::scratch(text, cx);
        e.buffer.auto_pairs = false;
        e.is_field = true;
        e
    })
}

/// "untitled", "untitled1", … : the first name not taken in `parent`.
fn free_name(parent: &std::path::Path) -> String {
    (0..1000).map(|i| if i == 0 { "untitled".to_string() } else { format!("untitled{i}") }).find(|n| !parent.join(n).exists()).unwrap_or_default()
}

impl NewProjectDialog {
    fn template(&self) -> Template {
        Template::ALL[self.template]
    }

    fn choice(&self) -> Option<&PyChoice> {
        self.python.and_then(|i| self.choices.get(i))
    }

    fn uv(&self) -> bool {
        self.tools.as_ref().is_some_and(|t| t.uv)
    }

    fn git_found(&self) -> bool {
        self.tools.as_ref().is_some_and(|t| t.git)
    }

    fn github_ready(&self) -> bool {
        self.tools.as_ref().is_some_and(|t| t.github == GitHub::Ready)
    }

    /// The Python menu: interpreters on this machine, then the versions uv downloads that
    /// are not installed.
    fn set_tools(&mut self, tools: Tools) {
        let mut choices: Vec<PyChoice> = tools.pythons.iter().cloned().map(PyChoice::Installed).collect();
        if tools.uv {
            let have: Vec<String> = tools.pythons.iter().map(|i| i.short_version()).collect();
            choices.extend(tools.uv_pythons.iter().filter(|v| !have.contains(v)).cloned().map(PyChoice::Download));
        }
        let keep = self.choice().cloned();
        self.python = keep.and_then(|k| choices.iter().position(|c| *c == k)).or(if choices.is_empty() { None } else { Some(0) });
        self.choices = choices;
        if !tools.uv && self.packages == Packages::Uv {
            self.packages = Packages::Venv;
        }
        if !tools.git {
            self.git = false;
        }
        self.tools = Some(tools);
        self.fit_packages();
    }

    /// A downloaded Python needs uv; pip + venv needs an installed one.
    fn fit_packages(&mut self) {
        match self.choice() {
            Some(PyChoice::Download(_)) => self.packages = Packages::Uv,
            None if self.packages != Packages::None => self.packages = Packages::None,
            _ => {}
        }
    }

    fn options(&self, cx: &gpui::App) -> Options {
        let git = self.git && self.git_found();
        Options {
            template: self.template(),
            name: self.name.read(cx).text_string().trim().to_string(),
            location: PathBuf::from(self.location.read(cx).text_string().trim().trim_matches('"')),
            python: self.choice().map(PyChoice::python),
            packages: self.packages,
            git,
            github: (git && self.github && self.github_ready()).then_some(self.private),
            django_lts: self.django_lts,
            data_packages: self.data_packages,
        }
    }
}

impl Workspace {
    pub(super) fn open_new_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_project.is_some() {
            return;
        }
        self.popup = None;
        let parent = super::clone_ui::default_parent(&super::project_ui::recent_projects(), platform::dirs::home().as_deref());
        let (name, location) = (field(&free_name(&parent), cx), field(&parent.to_string_lossy(), cx));
        cx.observe(&name, |_, _, cx| cx.notify()).detach();
        cx.observe(&location, |_, _, cx| cx.notify()).detach();
        name.update(cx, |e, cx| {
            e.buffer.select_all();
            cx.notify();
        });
        window.focus(&name.read(cx).focus_handle(cx));
        self.new_project = Some(NewProjectDialog {
            name,
            location,
            template: 0,
            tools: None,
            choices: Vec::new(),
            python: None,
            packages: Packages::Uv,
            git: true,
            github: false,
            private: true,
            django_lts: false,
            data_packages: false,
            uv_install: None,
            python_at: Rc::default(),
            focus: cx.focus_handle(),
            running: None,
            error: None,
        });
        self.new_project_probe(cx);
        cx.notify();
    }

    fn new_project_probe(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move { scaffold::probe(&root) });
        cx.spawn(async move |this, cx| {
            let tools = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(d) = this.new_project.as_mut() {
                    d.set_tools(tools);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Browse…'s choice.
    pub(super) fn new_project_location_chosen(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.new_project.as_mut() else { return };
        let field = d.location.clone();
        field.update(cx, |e, cx| e.replace_all_text(&dir.to_string_lossy(), cx));
        let name = d.name.clone();
        window.focus(&name.read(cx).focus_handle(cx));
        cx.notify();
    }

    fn new_project_browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &self.new_project else { return };
        let start = PathBuf::from(d.location.read(cx).text_string().trim());
        self.choose_folder(Purpose::Location, start.is_dir().then_some(start), window, cx);
    }

    fn close_new_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(r) = self.new_project.as_ref().and_then(|d| d.running.as_ref()).filter(|r| !r.finished) {
            r.cancel.store(true, Ordering::Relaxed);
            return;
        }
        self.new_project = None;
        self.focus_editor(window, cx);
        cx.notify();
    }

    fn new_project_set(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut NewProjectDialog)) {
        if let Some(d) = self.new_project.as_mut().filter(|d| d.running.is_none()) {
            f(d);
            d.error = None;
            cx.notify();
        }
    }

    fn python_menu(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.new_project.as_ref().filter(|d| d.running.is_none()) else { return };
        let at = d.python_at.get();
        let mut entries: Vec<Entry> = d
            .choices
            .iter()
            .enumerate()
            .map(|(i, c)| Entry::Item {
                label: c.label(),
                shortcut: if d.python == Some(i) { "\u{2713}".into() } else { String::new() },
                enabled: true,
                run: Rc::new(move |this: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| {
                    this.new_project_set(cx, |d| {
                        d.python = Some(i);
                        d.fit_packages();
                    })
                }),
            })
            .collect();
        if !d.uv() {
            let base = d.choices.iter().find_map(|c| match c {
                PyChoice::Installed(i) => Some(i.path.clone()),
                PyChoice::Download(_) => None,
            });
            if !entries.is_empty() {
                entries.push(Entry::Separator);
            }
            entries.push(Entry::Item {
                label: tr("More Versions… (installs uv)").into(),
                shortcut: String::new(),
                enabled: base.is_some(),
                run: Rc::new(move |this: &mut Workspace, _: &mut Window, cx: &mut Context<Workspace>| {
                    if let Some(b) = base.clone() {
                        this.new_project_install_uv(b, cx);
                    }
                }),
            });
        }
        self.open_menu(at, entries, cx);
    }

    /// Installs uv into the IDE's own environment for it, then looks for the tools again.
    fn new_project_install_uv(&mut self, base: PathBuf, cx: &mut Context<Self>) {
        // Not while the tools are still looked for (or uv is being installed).
        let Some(d) = self.new_project.as_mut().filter(|d| d.tools.is_some()) else { return };
        d.uv_install = Some(Ok(()));
        d.tools = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move { scaffold::install_uv(&base, &AtomicBool::new(false)) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(d) = this.new_project.as_mut() {
                    d.uv_install = Some(res.clone());
                    if res.is_ok() {
                        d.packages = Packages::Uv;
                    }
                }
                this.new_project_probe(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Create: checks the name, then runs the steps one after another in the background.
    fn new_project_create(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.new_project.as_mut() else { return };
        if d.running.is_some() || d.tools.is_none() {
            return;
        }
        let o = d.options(cx);
        if let Some(p) = scaffold::name_problem(&o.name, &o.location) {
            d.error = Some(p.into());
            return cx.notify();
        }
        if o.packages != Packages::None && o.python.is_none() {
            d.error = Some(tr("No Python found: choose None under Packages, or install Python").into());
            return cx.notify();
        }
        let steps: Vec<(Step, String)> = scaffold::steps(&o).into_iter().map(|s| (s, s.title(&o))).collect();
        let states = Arc::new(Mutex::new(vec![StepState::Waiting; steps.len()]));
        let cancel = Arc::new(AtomicBool::new(false));
        d.running = Some(Running { started: Instant::now(), opts: o.clone(), steps: steps.clone(), states: states.clone(), cancel: cancel.clone(), error: None, finished: false });
        d.error = None;
        let task = cx.background_executor().spawn(async move {
            for (i, (step, _)) in steps.iter().enumerate() {
                let set = |s: StepState| {
                    if let Ok(mut g) = states.lock() {
                        g[i] = s;
                    }
                };
                set(StepState::Running);
                if let Err(e) = scaffold::run_step(*step, &o, &cancel) {
                    set(StepState::Failed);
                    return Err(e);
                }
                set(StepState::Done);
            }
            Ok(())
        });
        // The step list is redrawn while the steps run.
        let timer = cx.background_executor().clone();
        cx.spawn(async move |this, cx| loop {
            timer.timer(Duration::from_millis(150)).await;
            let open = this.update(cx, |this, cx| {
                cx.notify();
                this.new_project.as_ref().and_then(|d| d.running.as_ref()).is_some_and(|r| !r.finished)
            });
            if !open.unwrap_or(false) {
                break;
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| this.new_project_finished(res, cx));
        })
        .detach();
        cx.notify();
    }

    fn new_project_finished(&mut self, res: Result<(), String>, cx: &mut Context<Self>) {
        let Some(r) = self.new_project.as_mut().and_then(|d| d.running.as_mut()) else { return };
        r.finished = true;
        let took = (!r.cancel.load(Ordering::Relaxed)).then(|| r.started.elapsed());
        match res {
            Ok(()) => {
                let o = r.opts.clone();
                self.new_project = None;
                self.show_toast(trf("Created {path}", &[("path", &o.dir().display().to_string())]), false, cx);
                self.new_project_open(&o, cx);
            }
            Err(e) => r.error = Some(e),
        }
        if let Some(t) = took {
            self.long_task_ended(t);
        }
        cx.notify();
    }

    /// Opens the new project at its main file (This Window / New Window).
    fn new_project_open(&mut self, o: &Options, cx: &mut Context<Self>) {
        let dir = o.dir();
        let main = scaffold::main_file(o).map(|f| dir.join(f)).filter(|f| f.is_file());
        self.ask_open_where(main.unwrap_or(dir), cx);
    }

    pub(super) fn new_project_open_anyway(&mut self, cx: &mut Context<Self>) {
        let Some(o) = self.new_project.as_ref().and_then(|d| d.running.as_ref()).map(|r| r.opts.clone()) else { return };
        self.new_project = None;
        if o.dir().is_dir() {
            self.new_project_open(&o, cx);
        }
        cx.notify();
    }

    /// Keys of the dialog. False lets a key typed in one of its fields reach the field.
    pub(super) fn new_project_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = &self.new_project else { return false };
        let k = &e.keystroke;
        let m = k.modifiers;
        let fields = d.fields();
        let focused = fields.iter().position(|f| f.read(cx).focus_handle(cx).is_focused(window));
        let running = d.running.is_some();
        match k.key.as_str() {
            "escape" => self.close_new_project(window, cx),
            "enter" if !running => self.new_project_create(cx),
            "enter" => {
                if d.running.as_ref().is_some_and(|r| r.finished) {
                    self.new_project_open_anyway(cx);
                }
            }
            "tab" if !m.control && !m.alt && !running => {
                let next = match focused {
                    Some(i) => (i + 1) % 2,
                    None => 0,
                };
                window.focus(&fields[next].read(cx).focus_handle(cx));
            }
            "up" | "down" if !running && !m.control && !m.alt => {
                let up = k.key == "up";
                self.new_project_set(cx, |d| {
                    let n = Template::ALL.len();
                    d.template = if up { (d.template + n - 1) % n } else { (d.template + 1) % n };
                });
            }
            _ if focused.is_some() && !running => return false,
            _ => {}
        }
        cx.notify();
        true
    }

    pub(super) fn render_new_project(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        // The folder picker sits in its place while a location is chosen.
        if self.folder_picker.is_some() {
            return None;
        }
        let d = self.new_project.as_ref()?;
        let o = d.options(cx);
        let busy = d.running.is_some();
        let label = |t: &'static str| div().w(ui_px(84.)).flex_shrink_0().text_color(Theme::text_muted()).child(t);
        let row = || div().flex().items_center().gap(px(8.)).min_h(ui_px(ui_kit::CONTROL_H));
        let field_el = |e: &Entity<Editor>, placeholder: &'static str, bad: bool, cx: &gpui::App| {
            let focused = e.read(cx).focus_handle(cx).is_focused(window);
            ui_kit::editor_field(e, placeholder, focused, bad, ui_kit::CONTROL_H, cx).flex_1().min_w_0()
        };
        let check = |id: &'static str, on: bool, enabled: bool, text: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(6.))
                .when(enabled, |x| x.cursor_pointer())
                .when(!enabled, |x| x.text_color(Theme::text_dim()))
                .child(checkbox(Some(on && enabled)))
                .child(text)
        };
        let radio = |id: &'static str, on: bool, enabled: bool, text: &'static str| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(6.))
                .when(enabled, |x| x.cursor_pointer())
                .when(!enabled, |x| x.text_color(Theme::text_dim()))
                .child(
                    div()
                        .size(ui_px(14.))
                        .rounded_full()
                        .border_1()
                        .border_color(if on && enabled { Theme::accent() } else { Theme::text_dim() })
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(on && enabled, |x| x.child(div().size(ui_px(6.)).rounded_full().bg(Theme::accent()))),
                )
                .child(text)
        };

        // Templates.
        let templates = div().w(ui_px(170.)).flex_shrink_0().flex().flex_col().gap(px(2.)).children(Template::ALL.iter().enumerate().map(|(i, t)| {
            let on = i == d.template;
            div()
                .id(("np-template", i))
                .px(px(8.))
                .h(ui_px(28.))
                .rounded(px(5.))
                .flex()
                .items_center()
                .gap(px(10.))
                .when(on, |x| x.bg(Theme::selection_row()))
                .when(!on && !busy, |x| x.cursor_pointer().hover(|s| s.bg(Theme::hover_row())))
                .on_click(cx.listener(move |this, _, _, cx| this.new_project_set(cx, |d| d.template = i)))
                .child(crate::icons::ui_icon(template_icon(*t), 16., if on { Theme::accent() } else { Theme::text_muted() }))
                .child(div().flex_1().min_w_0().one_line().child(t.title()))
        }));

        let right: gpui::AnyElement = match &d.running {
            Some(r) => self.render_new_project_steps(r).into_any_element(),
            None => {
                let name_bad = !o.name.is_empty() && scaffold::name_problem(&o.name, &o.location).is_some();
                let python_label = match (&d.tools, d.choice(), &d.uv_install) {
                    (None, _, Some(Ok(()))) => tr("Installing uv…").to_string(),
                    (None, _, _) => tr("Looking for Python…").to_string(),
                    (Some(_), Some(c), _) => c.label(),
                    (Some(_), None, _) => tr("No Python found").to_string(),
                };
                let at = d.python_at.clone();
                let python_btn = div()
                    .id("np-python")
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h(ui_px(ui_kit::CONTROL_H))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(ui_kit::RADIUS))
                    .border_1()
                    .border_color(Theme::divider())
                    .bg(Theme::bg())
                    .cursor_pointer()
                    .hover(|s| s.bg(Theme::hover_row()))
                    .on_click(cx.listener(|this, _, _, cx| this.python_menu(cx)))
                    .child(div().flex_1().min_w_0().one_line().child(python_label))
                    .child(crate::icons::ui_icon("chevron-down", 14., Theme::text_muted()))
                    .child(
                        gpui::canvas(move |b, _, _| at.set(gpui::point(b.origin.x, b.origin.y + b.size.height + px(2.))), |_, _, _, _| {})
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full(),
                    );
                let uv_ok = d.uv();
                let venv_ok = matches!(d.choice(), Some(PyChoice::Installed(_)));
                let options = || div().flex().items_center().gap(px(16.));
                let pkgs = options()
                    .child(radio("np-uv", d.packages == Packages::Uv, uv_ok, "uv").on_click(cx.listener(move |this, _, _, cx| {
                        if uv_ok {
                            this.new_project_set(cx, |d| d.packages = Packages::Uv)
                        }
                    })))
                    .child(radio("np-venv", d.packages == Packages::Venv, venv_ok, tr("pip + venv")).on_click(cx.listener(move |this, _, _, cx| {
                        if venv_ok {
                            this.new_project_set(cx, |d| d.packages = Packages::Venv)
                        }
                    })))
                    .child(radio("np-none", d.packages == Packages::None, true, tr("None")).on_click(cx.listener(|this, _, _, cx| {
                        this.new_project_set(cx, |d| d.packages = Packages::None)
                    })));
                let (git_ok, gh_ok) = (d.git_found(), d.git_found() && d.git && d.github_ready());
                let git_row = options()
                    .child(check("np-git", d.git, git_ok, tr("Git repository")).on_click(cx.listener(move |this, _, _, cx| {
                        if git_ok {
                            this.new_project_set(cx, |d| d.git = !d.git)
                        }
                    })))
                    .child(check("np-github", d.github, gh_ok, tr("GitHub repository")).on_click(cx.listener(move |this, _, _, cx| {
                        if gh_ok {
                            this.new_project_set(cx, |d| d.github = !d.github)
                        }
                    })))
                    .when(gh_ok && d.github, |x| {
                        x.child(check("np-private", d.private, true, tr("Private")).on_click(cx.listener(|this, _, _, cx| this.new_project_set(cx, |d| d.private = !d.private))))
                    });
                let why_not: Option<&'static str> = match d.tools.as_ref() {
                    Some(t) if !t.git => Some(tr("Git is not installed: git-scm.com")),
                    Some(t) if t.github == GitHub::Missing => Some(tr("GitHub needs the GitHub CLI: cli.github.com, then gh auth login")),
                    Some(t) if t.github == GitHub::SignedOut => Some(tr("GitHub needs gh auth login in a terminal")),
                    _ => None,
                };
                let extra: Option<gpui::AnyElement> = match d.template() {
                    Template::Django => Some(
                        row()
                            .child(label(tr("Django:")))
                            .child(check("np-lts", d.django_lts, true, tr("5.2 LTS instead of the latest")).on_click(cx.listener(|this, _, _, cx| {
                                this.new_project_set(cx, |d| d.django_lts = !d.django_lts)
                            })))
                            .into_any_element(),
                    ),
                    Template::Notebook => Some(
                        row()
                            .child(label(tr("Notebook:")))
                            .child(check("np-data", d.data_packages, true, tr("pandas and matplotlib")).on_click(cx.listener(|this, _, _, cx| {
                                this.new_project_set(cx, |d| d.data_packages = !d.data_packages)
                            })))
                            .into_any_element(),
                    ),
                    _ => None,
                };
                let uv_error = match &d.uv_install {
                    Some(Err(e)) => Some(trf("Cannot install uv: {e}", &[("e", e)])),
                    _ => None,
                };
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(d.template().description()))
                    .child(row().child(label(tr("Name:"))).child(field_el(&d.name, tr("Project folder name"), name_bad, cx)))
                    .child(
                        row()
                            .child(label(tr("Location:")))
                            .child(field_el(&d.location, tr("Folder the project goes into"), false, cx))
                            .child(super::git_merge_ui::button("np-browse", tr("Browse…"), false).on_click(cx.listener(|this, _, w, cx| this.new_project_browse(w, cx)))),
                    )
                    .child(row().child(label(tr("Python:"))).child(python_btn))
                    .children(uv_error.map(|e| div().pl(ui_px(92.)).text_size(ui_px(11.5)).text_color(Theme::error()).child(e)))
                    .child(row().child(label(tr("Packages:"))).child(pkgs))
                    .child(row().child(label("Git:")).child(git_row))
                    .children(why_not.map(|w| div().pl(ui_px(92.)).text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(w)))
                    .children(extra)
                    .into_any_element()
            }
        };

        let (status, failed) = match (&d.error, &d.running) {
            (Some(e), _) => (e.clone(), true),
            (None, Some(r)) if r.finished => (tr("The project is not complete: the files made so far are kept").to_string(), true),
            // While the steps run, the folder exists because this dialog made it.
            (None, running) => match scaffold::name_problem(&o.name, &o.location) {
                Some(p) if running.is_none() && !o.name.is_empty() => (p.to_string(), true),
                _ => (trf("Creates {path}", &[("path", &o.dir().display().to_string())]), false),
            },
        };
        let status = div()
            .flex_1()
            .min_w_0()
            .one_line()
            .text_size(ui_px(12.))
            .text_color(if failed { Theme::error() } else { Theme::text_dim() })
            .child(status);
        let finished = d.running.as_ref().is_some_and(|r| r.finished);
        let ready = d.tools.is_some();
        let body = dialog_frame("new-project", 760., tr("New Project"))
            .track_focus(&d.focus)
            // A short window scrolls the form; the buttons stay in view.
            .child(
                div()
                    .id("np-form")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(div().flex().gap(px(16.)).child(templates).child(div().w(px(1.)).flex_shrink_0().bg(Theme::divider())).child(right)),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .pt(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(status)
                    .when(!busy, |x| {
                        x.child(super::git_merge_ui::button("np-cancel", tr("Cancel"), false).on_click(cx.listener(|this, _, w, cx| this.close_new_project(w, cx))))
                            .child(
                                ui_kit::button("np-create", tr("Create"), ready, true)
                                    .on_click(cx.listener(|this, _, _, cx| this.new_project_create(cx))),
                            )
                    })
                    .when(busy && !finished, |x| {
                        x.child(super::git_merge_ui::button("np-stop", tr("Cancel"), false).on_click(cx.listener(|this, _, w, cx| this.close_new_project(w, cx))))
                    })
                    .when(finished, |x| {
                        x.child(super::git_merge_ui::button("np-close", tr("Close"), false).on_click(cx.listener(|this, _, w, cx| this.close_new_project(w, cx))))
                            .child(
                                ui_kit::button("np-open", tr("Open Anyway"), true, true)
                                    .on_click(cx.listener(|this, _, _, cx| this.new_project_open_anyway(cx))),
                            )
                    }),
            );
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(40.)).occlude().child(body).into_any_element())
    }

    fn render_new_project_steps(&self, r: &Running) -> gpui::Div {
        let states = r.states.lock().map(|g| g.clone()).unwrap_or_default();
        div().flex_1().min_w_0().flex().flex_col().gap(px(8.)).pt(px(4.)).children(r.steps.iter().enumerate().map(|(i, (_, title))| {
            let state = states.get(i).copied().unwrap_or(StepState::Waiting);
            let icon: gpui::AnyElement = match state {
                StepState::Waiting => crate::icons::ui_icon("circle", 14., Theme::text_dim()).into_any_element(),
                StepState::Running => super::packages_ui::spinner(("np-step", i)).into_any_element(),
                StepState::Done => crate::icons::ui_icon("circle-check", 14., Theme::run_passed()).into_any_element(),
                StepState::Failed => crate::icons::ui_icon("circle-x", 14., Theme::error()).into_any_element(),
            };
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon)
                        .child(div().flex_1().min_w_0().one_line().when(state == StepState::Waiting, |x| x.text_color(Theme::text_dim())).child(title.clone())),
                )
                .when(state == StepState::Failed, |x| {
                    x.children(r.error.clone().map(|e| div().pl(px(22.)).text_size(ui_px(12.)).text_color(Theme::error()).child(e)))
                })
        }))
    }
}

fn template_icon(t: Template) -> &'static str {
    match t {
        Template::Python => "file",
        Template::FastApi => "zap",
        Template::Django => "tw-endpoints",
        Template::Flask => "cloud",
        Template::Cli => "terminal",
        Template::Library => "tw-packages",
        Template::Notebook => "list",
        Template::Empty => "folder",
    }
}

#[cfg(feature = "smoke")]
impl Workspace {
    pub(super) fn new_project_smoke_set(&mut self, template: Template, name: &str, location: &std::path::Path, packages: Packages, cx: &mut Context<Self>) {
        let Some(d) = self.new_project.as_mut() else { return };
        d.template = Template::ALL.iter().position(|t| *t == template).unwrap_or(0);
        d.packages = packages;
        d.github = false;
        let (n, l) = (d.name.clone(), d.location.clone());
        n.update(cx, |e, cx| e.replace_all_text(name, cx));
        l.update(cx, |e, cx| e.replace_all_text(&location.to_string_lossy(), cx));
    }

    /// Whether Python, uv, git and gh were looked for.
    pub(super) fn new_project_smoke_ready(&self) -> bool {
        self.new_project.as_ref().is_some_and(|d| d.tools.is_some())
    }

    /// The running steps' states, and the error when one failed.
    pub(super) fn new_project_smoke_state(&self) -> Option<(Vec<String>, bool, Option<String>)> {
        let r = self.new_project.as_ref()?.running.as_ref()?;
        let states = r.states.lock().map(|g| g.iter().map(|s| format!("{s:?}")).collect()).unwrap_or_default();
        Some((states, r.finished, r.error.clone()))
    }

    pub(super) fn new_project_smoke_create(&mut self, cx: &mut Context<Self>) {
        self.new_project_create(cx);
    }
}
