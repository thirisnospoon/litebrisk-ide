//! Release a Version…: the new number, the changelog from the commits, the commit and tag, the
//! build and the upload of the project's package (`run::release`), as a list of steps. Every
//! step is shown before it happens and can be left out; publishing and pushing ask once more.
//! A token is kept in the system's password storage and reaches the tool in its environment.

use super::building::{field, labelled};
use super::git_merge_ui::dialog_frame;
use super::install_offer_ui::{InstallOffer, Then};
use super::packages_ui::spinner;
use super::Workspace;
use crate::editor::Editor;
use crate::theme::{mono_font, ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Entity, FocusHandle, Focusable, KeyDownEvent, Window};
use i18n::{tr, trf};
use run::env::logged::{self, Failure, Log};
use run::release::{self, BadVersion, Bump, Index, Package, Place, Tool};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Commits read for the changelog.
const COMMITS: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum What {
    Version,
    Changelog,
    Commit,
    Tag,
    Build,
    Publish,
    Push,
}

const STEPS: [What; 7] = [What::Version, What::Changelog, What::Commit, What::Tag, What::Build, What::Publish, What::Push];

impl What {
    fn title(self) -> &'static str {
        match self {
            What::Version => tr("Write the version"),
            What::Changelog => tr("Changelog"),
            What::Commit => tr("Commit"),
            What::Tag => tr("Tag"),
            What::Build => tr("Build the package"),
            What::Publish => tr("Publish"),
            What::Push => tr("Push"),
        }
    }

    /// Cannot be taken back.
    fn asks(self) -> bool {
        matches!(self, What::Publish | What::Push)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum State {
    Waiting,
    Running,
    Done(String),
    Failed(String),
    LeftOut,
}

struct Step {
    what: What,
    on: bool,
    /// Why it cannot be done in this project.
    cannot: Option<String>,
    state: State,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Choose,
    /// The question before step `.0`.
    Asking(usize),
    Running(usize),
    Stopped(usize),
    Done,
}

/// What is known of the project before the window opens.
struct Loaded {
    package: Package,
    tool: Tool,
    program: Option<PathBuf>,
    /// Packages of the project's environment the tool lacks, with whether only publishing
    /// needs it.
    missing: Vec<(&'static str, bool)>,
    repo: Option<Arc<git::Repo>>,
    last_tag: Option<String>,
    has_remote: bool,
    /// Other changed files, which stay out of the commit.
    others: usize,
    changelog: Option<String>,
    changes: String,
    /// `uv.lock` names the project's version too.
    locks: bool,
    /// Tokens saved for TestPyPI and PyPI.
    tokens: [bool; 2],
}

fn load(root: &Path, python: Option<&Path>) -> Result<Loaded, String> {
    let package = release::read(root).ok_or_else(|| tr("This project is not a package: pyproject.toml, setup.cfg or setup.py with a name is needed").to_string())?;
    let tool = Tool::of(root);
    let missing = tool.packages().iter().copied().filter(|(p, _)| python.is_some_and(|py| run::pytest::has_package(py, p) == Some(false))).collect();
    let repo = git::Repo::discover(root).map(Arc::new);
    let last_tag = repo.as_ref().and_then(|r| r.last_tag());
    let subjects = repo.as_ref().and_then(|r| r.subjects_since(last_tag.as_deref(), COMMITS).ok()).unwrap_or_default();
    let status = repo.as_ref().and_then(|r| r.status().ok());
    let changelog = release::changelog_file(root);
    // What the author wrote for the next version goes before the list of commits.
    let written = changelog.as_ref().and_then(|f| release::unreleased(&std::fs::read_to_string(root.join(f)).ok()?));
    let changes = written.unwrap_or_else(|| release::entries(&subjects, &package.name));
    let has_remote = repo.as_ref().and_then(|r| r.remotes().ok()).is_some_and(|r| !r.is_empty());
    let locks = tool == Tool::Uv && root.join("uv.lock").is_file();
    let tokens = [Index::TestPyPi, Index::PyPi].map(|i| platform::secrets::load_password(&i.token_id(&package.name)).is_some());
    Ok(Loaded { locks, tokens, package, tool, program: tool.program(python), missing, repo, last_tag, has_remote, others: status.map_or(0, |s| s.changes.len()), changelog, changes })
}

pub(super) struct ReleaseDialog {
    loaded: Loaded,
    number: Entity<Editor>,
    changes: Entity<Editor>,
    /// The places the new number is written to.
    places: Vec<bool>,
    steps: Vec<Step>,
    phase: Phase,
    index: Index,
    /// The token while it is typed.
    token: Option<String>,
    log: Log,
    cancel: Option<Arc<AtomicBool>>,
    error: Option<String>,
    focus: FocusHandle,
    back: Option<FocusHandle>,
}

impl Drop for ReleaseDialog {
    fn drop(&mut self) {
        if let Some(c) = &self.cancel {
            c.store(true, Ordering::Relaxed);
        }
    }
}

/// Everything a step needs, away from the window.
#[derive(Clone)]
struct Work {
    root: PathBuf,
    package: Package,
    places: Vec<Place>,
    version: String,
    date: String,
    changes: String,
    changelog: String,
    /// Steps that change files and are on.
    writes: Vec<What>,
    tag: String,
    repo: Option<Arc<git::Repo>>,
    tool: Tool,
    program: Option<PathBuf>,
    /// `uv.lock` is brought up with the version.
    locks: bool,
    index: Index,
}

impl Work {
    fn message(&self) -> String {
        format!("Release {}", self.version)
    }

    /// The files of the release commit, relative to the project.
    fn files(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        if self.writes.contains(&What::Version) {
            for p in &self.places {
                if !out.contains(&p.file) {
                    out.push(p.file.clone());
                }
            }
            if self.locks {
                out.push("uv.lock".into());
            }
        }
        if self.writes.contains(&What::Changelog) {
            out.push(self.changelog.clone());
        }
        out
    }

    fn run(&self, what: What, log: &Log, cancel: &AtomicBool) -> Result<String, Failure> {
        let fail = |e: String| Failure::Failed(e);
        let git = || self.repo.as_ref().ok_or_else(|| fail(tr("This project is not in a Git repository").into()));
        let program = || self.program.as_ref().ok_or_else(|| fail(trf("{tool} is not found on this computer", &[("tool", self.tool.name())])));
        match what {
            What::Version => {
                release::write(&self.root, &self.places, &self.version).map_err(fail)?;
                if self.locks {
                    let mut c = std::process::Command::new(program()?);
                    c.arg("lock").current_dir(&self.root);
                    platform::process::no_window(&mut c);
                    logged::run(c, log, cancel)?;
                }
                Ok(self.version.clone())
            }
            What::Changelog => {
                let path = self.root.join(&self.changelog);
                let old = match std::fs::read_to_string(&path) {
                    Ok(t) => t,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
                    Err(e) => return Err(fail(format!("{}: {e}", self.changelog))),
                };
                let new = release::with_section(&old, &self.version, &self.date, &self.changes);
                platform::fs::write_atomic(&path, new.as_bytes()).map_err(|e| fail(format!("{}: {e}", self.changelog)))?;
                Ok(self.changelog.clone())
            }
            What::Commit => {
                let repo = git()?;
                let files: Vec<String> = self.files().iter().filter_map(|f| repo.rel(&self.root.join(f))).collect();
                let status = repo.status().map_err(|e| fail(e.to_string()))?;
                // A file that was not changed (or is ignored) has nothing to commit.
                let files: Vec<String> = files.into_iter().filter(|f| status.changes.iter().any(|c| c.path == *f)).collect();
                if files.is_empty() {
                    return Err(fail(tr("Nothing to commit: no file of the release is changed").into()));
                }
                let untracked: Vec<String> = status.untracked().map(|c| c.path.clone()).filter(|p| files.contains(p)).collect();
                repo.commit(&self.message(), &files, false, &untracked).map_err(|e| fail(e.to_string()))?;
                Ok(self.message())
            }
            What::Tag => {
                git()?.create_tag(&self.tag, &self.message()).map_err(|e| fail(e.to_string()))?;
                Ok(self.tag.clone())
            }
            What::Build => {
                logged::run(self.tool.build(&self.root, program()?), log, cancel)?;
                let files = release::built(&self.root, &self.package.name, &self.version);
                if files.is_empty() {
                    return Err(fail(trf("The build ended, and dist has no file of version {version}", &[("version", &self.version)])));
                }
                Ok(names(&files))
            }
            What::Publish => {
                let files = release::built(&self.root, &self.package.name, &self.version);
                if files.is_empty() {
                    return Err(fail(trf("dist has no file of version {version}: build it first", &[("version", &self.version)])));
                }
                let mut c = self.tool.publish(&self.root, program()?, self.index, &files);
                if let Some(t) = platform::secrets::load_password(&self.index.token_id(&self.package.name)) {
                    c.envs(self.tool.token_env(self.index, &t));
                }
                logged::run(c, log, cancel)?;
                Ok(self.index.page(&self.package.name, &self.version))
            }
            What::Push => {
                let repo = git()?;
                repo.push().map_err(|e| fail(e.to_string()))?;
                if self.has_tag(repo) {
                    repo.push_tag(&self.tag).map_err(|e| fail(e.to_string()))?;
                }
                Ok(tr("pushed").into())
            }
        }
    }

    fn has_tag(&self, repo: &git::Repo) -> bool {
        repo.refs().is_ok_and(|r| r.tags.iter().any(|(t, _)| *t == self.tag))
    }
}

fn names(files: &[PathBuf]) -> String {
    files.iter().filter_map(|f| Some(f.file_name()?.to_string_lossy().into_owned())).collect::<Vec<_>>().join(", ")
}

fn bad_version(b: BadVersion, now: &str) -> String {
    match b {
        BadVersion::NotAVersion => tr("Not a version of a Python package: 1.2.3, 2.0.0rc1").into(),
        BadVersion::NotNewer => trf("Not newer than {version}", &[("version", now)]),
        BadVersion::Local => tr("PyPI does not take versions with a + part").into(),
    }
}

impl ReleaseDialog {
    pub(super) fn fields(&self) -> Vec<Entity<Editor>> {
        vec![self.number.clone(), self.changes.clone()]
    }

    fn token_saved(&mut self) -> &mut bool {
        &mut self.loaded.tokens[usize::from(self.index == Index::PyPi)]
    }

    fn version(&self, cx: &gpui::App) -> String {
        self.number.read(cx).text_string().trim().to_string()
    }

    fn problem(&self, cx: &gpui::App) -> Option<String> {
        let now = self.loaded.package.version.as_deref();
        release::check(&self.version(cx), now).map(|b| bad_version(b, now.unwrap_or_default()))
    }

    fn on(&self, what: What) -> bool {
        self.steps.iter().any(|s| s.what == what && s.on && s.cannot.is_none())
    }

    fn work(&self, root: &Path, cx: &gpui::App) -> Work {
        let version = self.version(cx);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let l = &self.loaded;
        Work {
            root: root.to_path_buf(),
            package: l.package.clone(),
            places: l.package.places.iter().zip(&self.places).filter(|(_, on)| **on).map(|(p, _)| p.clone()).collect(),
            tag: release::tag(&version, l.last_tag.as_deref()),
            version,
            date: crate::editor::annotate::date(now),
            changes: self.changes.read(cx).text_string(),
            changelog: l.changelog.clone().unwrap_or_else(|| "CHANGELOG.md".into()),
            writes: [What::Version, What::Changelog].into_iter().filter(|w| self.on(*w)).collect(),
            repo: l.repo.clone(),
            tool: l.tool,
            program: l.program.clone(),
            locks: l.locks && self.places.contains(&true),
            index: self.index,
        }
    }

    /// The next step that is on, from `i`.
    fn next(&self, i: usize) -> Option<usize> {
        (i..self.steps.len()).find(|i| self.steps[*i].on && self.steps[*i].cannot.is_none())
    }
}

fn steps(l: &Loaded) -> Vec<Step> {
    let no_git = || Some(tr("the project is not in a Git repository").to_string());
    let tool = |publish: bool| {
        if l.program.is_none() {
            return Some(match l.tool {
                Tool::Build => tr("the project has no Python interpreter").to_string(),
                t => trf("{tool} is not found on this computer", &[("tool", t.name())]),
            });
        }
        l.missing.iter().find(|(_, p)| *p == publish).map(|(p, _)| trf("{package} is not installed in the project's environment", &[("package", p)]))
    };
    STEPS
        .into_iter()
        .map(|what| {
            let cannot = match what {
                What::Version if l.package.places.is_empty() && l.package.from_tag => Some(tr("the version comes from the git tag").to_string()),
                What::Version if l.package.places.is_empty() => Some(tr("no version is found in the project's files").to_string()),
                What::Commit | What::Tag if l.repo.is_none() => no_git(),
                What::Build => tool(false),
                What::Publish => tool(true),
                What::Push if l.repo.is_none() => no_git(),
                What::Push if !l.has_remote => Some(tr("the repository has no remote").to_string()),
                _ => None,
            };
            // What leaves this computer is chosen, not left out.
            Step { what, on: cannot.is_none() && !what.asks(), cannot, state: State::Waiting }
        })
        .collect()
}

/// The number, the phase, the changes, and each step: on, and its state.
#[cfg(feature = "smoke")]
type ReleaseState = (String, String, String, Vec<(What, bool, String)>);

impl Workspace {
    /// Release a Version…
    pub(super) fn release_version(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.require_trust(cx) {
            return;
        }
        // The steps read and write files.
        self.save_all(cx);
        let (root, python) = (self.root.clone(), self.interpreter(cx).map(|i| i.path));
        let task = cx.background_executor().spawn(async move { load(&root, python.as_deref()) });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok(l) => this.show_release(l, window, cx),
                Err(e) => this.show_toast(e, true, cx),
            });
        })
        .detach();
    }

    fn show_release(&mut self, l: Loaded, window: &mut Window, cx: &mut Context<Self>) {
        if self.building.release.as_ref().is_some_and(|d| d.cancel.is_some()) {
            return;
        }
        let from = l.package.version.clone().or_else(|| l.last_tag.clone().map(|t| t.trim_start_matches(|c: char| !c.is_ascii_digit()).to_string()));
        let number = from.as_deref().and_then(|v| release::next(v, Bump::Patch)).unwrap_or_else(|| "0.1.0".into());
        let changes = l.changes.clone();
        let d = ReleaseDialog {
            number: field(&number, cx),
            changes: cx.new(|cx| Editor::text_area(&changes, cx)),
            // A place that has fallen behind is brought up too.
            places: vec![true; l.package.places.len()],
            steps: steps(&l),
            phase: Phase::Choose,
            index: Index::TestPyPi,
            token: None,
            log: Log::default(),
            cancel: None,
            error: None,
            focus: cx.focus_handle(),
            back: window.focused(cx),
            loaded: l,
        };
        window.focus(&d.number.read(cx).focus_handle(cx));
        self.building.release = Some(d);
        cx.notify();
    }

    fn close_release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut d) = self.building.release.take() else { return };
        match d.back.take() {
            Some(f) => window.focus(&f),
            None => self.focus_editor(window, cx),
        }
        self.refresh_git(cx);
        cx.notify();
    }

    pub(super) fn start_release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.building.release.as_mut().filter(|d| d.cancel.is_none()) else { return };
        if let Some(e) = d.problem(cx) {
            d.error = Some(e);
            return cx.notify();
        }
        d.error = None;
        window.focus(&d.focus);
        for s in &mut d.steps {
            s.state = if s.on && s.cannot.is_none() { State::Waiting } else { State::LeftOut };
        }
        self.release_goes_on(0, false, cx);
    }

    /// Runs the next step from `i`; before one that asks it stops unless `agreed`.
    fn release_goes_on(&mut self, i: usize, agreed: bool, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let Some(d) = self.building.release.as_mut() else { return };
        let Some(i) = d.next(i) else {
            d.phase = Phase::Done;
            self.refresh_git(cx);
            return cx.notify();
        };
        let what = d.steps[i].what;
        if what.asks() && !agreed {
            d.phase = Phase::Asking(i);
            return cx.notify();
        }
        let work = d.work(&root, cx);
        let cancel = Arc::new(AtomicBool::new(false));
        d.cancel = Some(cancel.clone());
        d.phase = Phase::Running(i);
        d.steps[i].state = State::Running;
        d.log = Log::default();
        let (log, stop) = (d.log.clone(), cancel.clone());
        let task = cx.background_executor().spawn(async move { work.run(what, &log, &stop) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                // Another window, or none: what came of it is not shown.
                let Some(d) = this.building.release.as_mut().filter(|d| d.cancel.as_ref().is_some_and(|c| Arc::ptr_eq(c, &cancel))) else { return };
                d.cancel = None;
                match res {
                    Ok(said) => {
                        d.steps[i].state = State::Done(said);
                        this.release_goes_on(i + 1, false, cx);
                    }
                    Err(e) => {
                        d.phase = Phase::Stopped(i);
                        d.steps[i].state = State::Failed(match e {
                            Failure::Failed(e) => e,
                            Failure::Cancelled => tr("Stopped").into(),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The answer to a question, or to a step that failed: `go` does it (again), else it is
    /// left out and the next one comes.
    pub(super) fn answer_release(&mut self, go: bool, cx: &mut Context<Self>) {
        let Some(d) = self.building.release.as_mut() else { return };
        let (Phase::Asking(i) | Phase::Stopped(i)) = d.phase else { return };
        if go {
            // A question is asked again after a failure: the first answer is used up.
            let agreed = matches!(d.phase, Phase::Asking(_));
            return self.release_goes_on(i, agreed, cx);
        }
        d.steps[i].state = State::LeftOut;
        self.release_goes_on(i + 1, false, cx);
    }

    fn release_index(&mut self, index: Index, cx: &mut Context<Self>) {
        let Some(d) = self.building.release.as_mut() else { return };
        d.index = index;
        d.token = None;
        cx.notify();
    }

    fn save_token(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.building.release.as_mut() else { return };
        let Some(t) = d.token.take().map(|t| t.trim().to_string()) else { return };
        let id = d.index.token_id(&d.loaded.package.name);
        if t.is_empty() {
            return cx.notify();
        }
        match platform::secrets::store_password(&id, &t) {
            Ok(()) => *d.token_saved() = true,
            Err(e) => d.error = Some(trf("The token is not saved: {error}", &[("error", &e.to_string())])),
        }
        cx.notify();
    }

    pub(super) fn release_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.building.release.as_mut() else { return false };
        let k = &e.keystroke;
        if let Some(t) = d.token.as_mut() {
            match k.key.as_str() {
                "escape" => d.token = None,
                "enter" => self.save_token(cx),
                "backspace" => {
                    t.pop();
                }
                "v" if k.modifiers.secondary() => t.extend(cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default().chars().filter(|c| !c.is_whitespace())),
                _ if !k.modifiers.control && !k.modifiers.alt => t.extend(k.key_char.iter().flat_map(|s| s.chars()).filter(|c| !c.is_whitespace())),
                _ => {}
            }
            cx.notify();
            return true;
        }
        let choosing = d.phase == Phase::Choose;
        let on_number = d.number.read(cx).focus_handle(cx).is_focused(window);
        match k.key.as_str() {
            "escape" => match &d.cancel {
                Some(c) => c.store(true, Ordering::Relaxed),
                None => self.close_release(window, cx),
            },
            "enter" if choosing && (on_number || k.modifiers.secondary()) => self.start_release(window, cx),
            "tab" if choosing => {
                let to = if on_number { &d.changes } else { &d.number };
                window.focus(&to.read(cx).focus_handle(cx));
                cx.notify();
            }
            // Enter does not answer the questions: they are about what cannot be taken back.
            _ => return !choosing,
        }
        true
    }

    #[cfg(feature = "smoke")]
    pub(super) fn release_state(&self, cx: &gpui::App) -> Option<ReleaseState> {
        let d = self.building.release.as_ref()?;
        Some((d.version(cx), format!("{:?}", d.phase), d.changes.read(cx).text_string(), d.steps.iter().map(|s| (s.what, s.on, format!("{:?}", s.state))).collect()))
    }

    #[cfg(feature = "smoke")]
    pub(super) fn release_set(&mut self, version: Option<&str>, on: Option<(What, bool)>, cx: &mut Context<Self>) {
        let Some(d) = self.building.release.as_mut() else { return };
        if let Some(v) = version {
            d.number.update(cx, |e, cx| e.replace_all_text(v, cx));
        }
        if let Some((w, on)) = on {
            d.steps.iter_mut().filter(|s| s.what == w).for_each(|s| s.on = on);
        }
        cx.notify();
    }

    pub(super) fn render_release(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.building.release.as_ref()?;
        let work = d.work(&self.root, cx);
        let choosing = d.phase == Phase::Choose;
        let now = d.loaded.package.version.clone();
        let dim = |s: String| div().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(s);

        let number = {
            let on = d.number.read(cx).focus_handle(cx).is_focused(window);
            let bumps = now.as_deref().into_iter().flat_map(|v| [Bump::Patch, Bump::Minor, Bump::Major].into_iter().filter_map(move |b| release::next(v, b)));
            let version = work.version.clone();
            let mut seen: Vec<String> = Vec::new();
            let chips = bumps.filter(|b| !seen.contains(b) && { seen.push(b.clone()); true }).enumerate().map(|(i, b)| {
                let set = b.clone();
                ui_kit::chip(("rel-bump", i), b.clone(), b == version, false).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(d) = this.building.release.as_mut() {
                        d.error = None;
                        d.number.update(cx, |e, cx| e.replace_all_text(&set, cx));
                    }
                    cx.notify();
                }))
            }).collect::<Vec<_>>();
            let was = now.as_ref().map(|v| trf("now {version}", &[("version", v)])).unwrap_or_default();
            let row = div().flex().items_center().gap(px(6.));
            let row = if choosing { row.child(div().w(ui_px(130.)).child(ui_kit::editor_field(&d.number, "", on, d.problem(cx).is_some(), ui_kit::CONTROL_H, cx))).children(chips) } else { row.child(work.version.clone()) };
            labelled(tr("New version:"), 110., row.child(dim(was)))
        };

        let rows: Vec<AnyElement> = d.steps.iter().enumerate().map(|(i, s)| self.render_step(d, i, s, &work, window, cx)).collect();
        let busy = d.cancel.is_some();
        let hint = match d.phase {
            Phase::Choose if d.loaded.others > 0 => trf("{n} changed files are not in the commit, but the build takes the project as it is", &[("n", &d.loaded.others.to_string())]),
            Phase::Done => tr("The release is done").into(),
            _ => String::new(),
        };
        let mut buttons: Vec<AnyElement> = Vec::new();
        match d.phase {
            Phase::Choose => {
                buttons.push(ui_kit::button("rel-cancel", tr("Cancel"), true, false).on_click(cx.listener(|this, _, w, cx| this.close_release(w, cx))).into_any_element());
                buttons.push(ui_kit::button("rel-start", tr("Release"), true, true).on_click(cx.listener(|this, _, w, cx| this.start_release(w, cx))).into_any_element());
            }
            Phase::Running(_) => buttons.push(
                ui_kit::button("rel-stop", tr("Stop"), busy, false)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(c) = this.building.release.as_ref().and_then(|d| d.cancel.as_ref()) {
                            c.store(true, Ordering::Relaxed);
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            ),
            Phase::Asking(_) | Phase::Stopped(_) | Phase::Done => {
                buttons.push(ui_kit::button("rel-close", tr("Close"), true, d.phase == Phase::Done).on_click(cx.listener(|this, _, w, cx| this.close_release(w, cx))).into_any_element());
            }
        }
        let body = dialog_frame("release", 760., &trf("Release a Version of {package}", &[("package", &d.loaded.package.name)]))
            .track_focus(&d.focus)
            .child(number.pb(px(8.)))
            .child(div().id("rel-steps").flex_1().min_h_0().overflow_y_scroll().border_t_1().border_color(Theme::divider()).children(rows))
            .children(d.error.clone().map(|e| div().flex_none().pt(px(8.)).text_size(ui_px(12.5)).text_color(Theme::error()).child(e)))
            .child(div().flex_none().pt(px(12.)).flex().items_center().gap(px(8.)).child(dim(hint).flex_1().min_w_0()).children(buttons));
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(24.)).occlude().child(body).into_any_element())
    }

    fn render_step(&self, d: &ReleaseDialog, i: usize, s: &Step, work: &Work, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let choosing = d.phase == Phase::Choose;
        let active = s.on && s.cannot.is_none();
        let mono = |t: String| div().font_family(mono_font()).text_size(ui_px(12.)).text_color(Theme::text_muted()).child(t);
        let dim = |t: String| div().text_size(ui_px(12.)).text_color(Theme::text_dim()).child(t);
        let mark: AnyElement = match &s.state {
            State::Running => spinner("rel-spin").into_any_element(),
            State::Done(_) => div().text_color(Theme::run_passed()).child("✓").into_any_element(),
            State::Failed(_) => div().text_color(Theme::error()).child("✗").into_any_element(),
            State::LeftOut => div().text_color(Theme::text_dim()).child("–").into_any_element(),
            State::Waiting if choosing && s.cannot.is_none() => ui_kit::checkbox(("rel-on", i), s.on, false, "", "")
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(s) = this.building.release.as_mut().and_then(|d| d.steps.get_mut(i)) {
                        s.on = !s.on;
                    }
                    cx.notify();
                }))
                .into_any_element(),
            State::Waiting => div().text_color(Theme::text_dim()).child("·").into_any_element(),
        };
        let mut body: Vec<AnyElement> = Vec::new();
        match (&s.state, &s.cannot) {
            (_, Some(why)) => {
                let package = d.loaded.missing.iter().find(|(_, publish)| *publish == (s.what == What::Publish)).map(|(p, _)| *p).filter(|_| matches!(s.what, What::Build | What::Publish) && d.loaded.program.is_some());
                body.push(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(dim(why.clone()))
                        .children(package.filter(|_| choosing).map(|p| ui_kit::button(if p == "build" { "rel-get-build" } else { "rel-get-twine" }, tr("Install…"), true, false).on_click(cx.listener(move |this, _, w, cx| this.install_for_release(p, w, cx)))))
                        .into_any_element(),
                );
            }
            (State::Done(said), _) => {
                if s.what == What::Publish {
                    let url = said.clone();
                    body.push(div().id("rel-page").cursor_pointer().text_color(Theme::accent()).text_size(ui_px(12.)).child(said.clone()).on_click(move |_, _, cx| cx.open_url(&url)).into_any_element());
                } else {
                    body.push(dim(said.clone()).into_any_element());
                }
            }
            (State::Failed(e), _) => {
                body.push(div().text_size(ui_px(12.)).text_color(Theme::error()).child(e.clone()).into_any_element());
                let lines = d.log.lines();
                if !lines.is_empty() {
                    let last = lines[lines.len().saturating_sub(12)..].to_vec();
                    body.push(mono(last.join("\n")).id("rel-log").max_h(ui_px(120.)).overflow_y_scroll().p(px(8.)).rounded(px(ui_kit::RADIUS)).bg(Theme::editor_bg()).into_any_element());
                }
                if d.phase == Phase::Stopped(i) {
                    body.push(self.release_buttons(tr("Try Again"), false, cx));
                }
            }
            (State::Running, _) => body.push(dim(d.log.last().unwrap_or_default()).one_line().into_any_element()),
            (State::LeftOut, _) => body.push(dim(tr("left out").into()).into_any_element()),
            (State::Waiting, None) => match s.what {
                What::Version => body.extend(d.loaded.package.places.iter().enumerate().map(|(k, p)| {
                    let row = div().flex().items_center().gap(px(6.)).child(mono(format!("{}:{}", p.file, p.line + 1))).child(dim(format!("{} → {}", p.version, work.version)));
                    let on = d.places.get(k).copied().unwrap_or(false);
                    if d.loaded.package.places.len() < 2 || !choosing {
                        return row.when(!on, |r| r.opacity(0.5)).into_any_element();
                    }
                    let check = ui_kit::checkbox(("rel-place", k), on, false, "", "").on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(on) = this.building.release.as_mut().and_then(|d| d.places.get_mut(k)) {
                            *on = !*on;
                        }
                        cx.notify();
                    }));
                    div().flex().items_center().gap(px(4.)).child(check).child(row).into_any_element()
                })),
                What::Changelog => {
                    let on = d.changes.read(cx).focus_handle(cx).is_focused(window);
                    let since = match &d.loaded.last_tag {
                        Some(t) => trf("{file}, from the commits since {tag}", &[("file", &work.changelog), ("tag", t)]),
                        None => trf("{file}, from the commits", &[("file", &work.changelog)]),
                    };
                    body.push(dim(since).into_any_element());
                    if active && choosing {
                        body.push(ui_kit::text_area(&d.changes, tr("what a user of the package gets"), on, cx).h(ui_px(110.)).into_any_element());
                    }
                }
                What::Commit => body.push(dim(format!("\"{}\": {}", work.message(), work.files().join(", "))).into_any_element()),
                What::Tag => body.push(mono(work.tag.clone()).into_any_element()),
                What::Build => {
                    if let Some(p) = &work.program {
                        body.push(mono(logged::command_line(&work.tool.build(&self.root, p))).into_any_element());
                    }
                }
                What::Publish => body.extend(self.render_publish(d, work, active, cx)),
                What::Push => body.push(dim(tr("the branch and the tag").into()).into_any_element()),
            },
        }
        if d.phase == Phase::Asking(i) {
            let question = match s.what {
                What::Publish => trf("Publish {package} {version} to {index}? A version that is published stays: it can be hidden, but not replaced.", &[("package", &work.package.name), ("version", &work.version), ("index", work.index.title())]),
                _ => tr("Push the commit and the tag? Others can see them then.").into(),
            };
            let yes = if s.what == What::Publish { tr("Publish") } else { tr("Push") };
            body.push(div().pt(px(4.)).child(question).into_any_element());
            body.push(self.release_buttons(yes, true, cx));
        }
        div()
            .id(("rel-step", i))
            .flex()
            .items_start()
            .gap(px(8.))
            .py(px(7.))
            .border_b_1()
            .border_color(Theme::divider())
            .child(div().w(ui_px(20.)).h(ui_px(20.)).pl(px(2.)).flex_none().flex().items_center().child(mark))
            .child(div().w(ui_px(130.)).flex_none().pt(px(1.)).when(!active, |t| t.text_color(Theme::text_dim())).child(s.what.title()))
            .child(div().flex_1().min_w_0().pt(px(1.)).flex().flex_col().gap(px(4.)).when(choosing && !active && s.cannot.is_none(), |b| b.opacity(0.6)).children(body))
            .into_any_element()
    }

    /// Do it, or leave the step out.
    fn release_buttons(&self, yes: &'static str, primary: bool, cx: &mut Context<Self>) -> AnyElement {
        div()
            .pt(px(4.))
            .flex()
            .gap(px(8.))
            .child(ui_kit::button("rel-yes", yes, true, primary).on_click(cx.listener(|this, _, _, cx| this.answer_release(true, cx))))
            .child(ui_kit::button("rel-skip", tr("Leave It Out"), true, false).on_click(cx.listener(|this, _, _, cx| this.answer_release(false, cx))))
            .into_any_element()
    }

    fn render_publish(&self, d: &ReleaseDialog, work: &Work, active: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let chips = [Index::TestPyPi, Index::PyPi].into_iter().enumerate().map(|(i, x)| ui_kit::chip(("rel-index", i), x.title().to_string(), x == d.index, false).on_click(cx.listener(move |this, _, _, cx| this.release_index(x, cx))));
        out.push(div().flex().gap(px(5.)).children(chips).into_any_element());
        if !active {
            return out;
        }
        if let Some(p) = &work.program {
            let files = [PathBuf::from("dist/…")];
            out.push(div().font_family(mono_font()).text_size(ui_px(12.)).text_color(Theme::text_muted()).child(logged::command_line(&work.tool.publish(&self.root, p, d.index, &files))).into_any_element());
        }
        let line = div().flex().flex_wrap().items_center().gap(px(8.)).text_size(ui_px(12.));
        out.push(match &d.token {
            Some(t) => line
                .child(ui_kit::input_frame(true, false, ui_kit::CONTROL_H).w(ui_px(260.)).px(px(8.)).flex().items_center().overflow_hidden().text_color(Theme::text()).child(if t.is_empty() { tr("type or paste the token").to_string() } else { "•".repeat(t.chars().count().min(40)) }))
                .child(ui_kit::button("rel-token-save", tr("Save"), !t.is_empty(), true).on_click(cx.listener(|this, _, _, cx| this.save_token(cx))))
                .into_any_element(),
            None => {
                let saved = d.loaded.tokens[usize::from(d.index == Index::PyPi)];
                let text = if saved { tr("The token is in the system's password storage") } else { token_hint(work.tool) };
                line.child(div().text_color(Theme::text_dim()).child(text))
                    .child(ui_kit::button("rel-token", if saved { tr("Change…") } else { tr("Set a Token…") }, true, false).on_click(cx.listener(|this, _, w, cx| {
                        if let Some(d) = this.building.release.as_mut() {
                            d.token = Some(String::new());
                            w.focus(&d.focus);
                        }
                        cx.notify();
                    })))
                    .when(saved, |l| {
                        l.child(ui_kit::button("rel-token-forget", tr("Forget"), true, false).on_click(cx.listener(|this, _, _, cx| {
                            if let Some(d) = this.building.release.as_mut() {
                                platform::secrets::forget_password(&d.index.token_id(&d.loaded.package.name));
                                *d.token_saved() = false;
                            }
                            cx.notify();
                        })))
                    })
                    .into_any_element()
            }
        });
        out
    }

    fn install_for_release(&mut self, package: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(python) = self.interpreter(cx).map(|i| i.path) else { return };
        self.close_release(window, cx);
        self.install_offer = Some(InstallOffer { package, python, then: Then::Release });
        cx.notify();
    }
}

/// Where the tool looks for a token when none is saved here.
fn token_hint(tool: Tool) -> &'static str {
    match tool {
        Tool::Uv => tr("No token here: uv uses its own keyring settings"),
        Tool::Poetry => tr("No token here: Poetry uses the one it keeps itself (poetry config pypi-token)"),
        Tool::Hatch => tr("No token here: hatch uses the one it keeps itself"),
        Tool::Build => tr("No token here: twine uses its keyring or .pypirc"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_in_a_repository() {
        let root = std::env::temp_dir().join(format!("litebrisk-rel-ui é {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("pyproject.toml"), "[project]\nname = \"demo\"\nversion = \"1.0.0\"\n").unwrap();
        std::fs::write(root.join("other.py"), "x = 1\n").unwrap();
        let l = load(&root, None).unwrap();
        let s = steps(&l);
        assert!(s.iter().filter(|s| s.on).all(|s| matches!(s.what, What::Version | What::Changelog)), "without git and Python only files change");
        let work = Work {
            root: root.clone(),
            package: l.package.clone(),
            places: l.package.places.clone(),
            version: "1.1.0".into(),
            date: "2025-01-02".into(),
            changes: "- new\n".into(),
            changelog: "CHANGELOG.md".into(),
            writes: vec![What::Version, What::Changelog],
            tag: "v1.1.0".into(),
            repo: None,
            tool: Tool::Build,
            program: None,
            locks: false,
            index: Index::TestPyPi,
        };
        let go = |w| work.run(w, &Log::default(), &AtomicBool::new(false));
        assert_eq!(go(What::Version), Ok("1.1.0".into()));
        assert!(matches!(go(What::Version), Err(Failure::Failed(_))), "the file is not what was read");
        assert_eq!(go(What::Changelog), Ok("CHANGELOG.md".into()));
        assert_eq!(std::fs::read_to_string(root.join("CHANGELOG.md")).unwrap(), "# Changelog\n\n## 1.1.0 - 2025-01-02\n\n- new\n");
        for w in [What::Commit, What::Tag, What::Build, What::Publish, What::Push] {
            assert!(matches!(go(w), Err(Failure::Failed(_))), "{w:?}");
        }
        assert_eq!(work.files(), ["pyproject.toml", "CHANGELOG.md"]);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(load(&root, None).is_err());
    }
}
