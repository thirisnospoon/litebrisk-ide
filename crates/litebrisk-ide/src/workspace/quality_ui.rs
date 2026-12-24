//! Code › Inspect Code…: the reports on the whole project next to its problems — unused code,
//! how much is typed, complex functions, files changed and repaired often, import cycles, a
//! newer Python, what to mend before deployment. Each is worked out in the background when its
//! tab is first opened or ↻ is clicked, from the files and the unsaved text of open editors, by
//! the `quality` crate; the findings are rows of a [`ReportList`].

mod complexity;
mod cycles;
mod hot_spots;
mod seen;
mod deploy;
mod typed;
mod unused;
pub(super) mod update;
mod upgrade;

use super::lsp_ui::NavPos;
use super::problems_ui::ProblemsTab;
use super::report_list::{Line, ReportEvent, ReportList};
use super::{BottomTool, Workspace};
use super::refactor_ui::plural;
use crate::diff_view::DiffView;
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Entity, FocusHandle, Subscription, Window};
use i18n::{mark, tr, trf};
use quality::Project;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Report {
    Unused,
    Typed,
    Complexity,
    HotSpots,
    Cycles,
    Upgrade,
    /// What a newer version of a package breaks; its tab is there once it was asked for.
    Update,
    Deploy,
}

pub(super) use seen::Watched;

impl Report {
    /// The reports on the project alone.
    pub(super) const ALL: [Report; 7] = [Report::Unused, Report::Typed, Report::Complexity, Report::HotSpots, Report::Cycles, Report::Upgrade, Report::Deploy];

    pub(super) fn title(self) -> &'static str {
        match self {
            Report::Unused => mark("Unused Code"),
            Report::Typed => mark("Typed Code"),
            Report::Complexity => mark("Complexity"),
            Report::HotSpots => mark("Hot Spots"),
            Report::Cycles => mark("Import Cycles"),
            Report::Upgrade => mark("Newer Python"),
            Report::Update => mark("What Changes"),
            Report::Deploy => mark("Deployment"),
        }
    }

    pub(super) fn id(self) -> &'static str {
        match self {
            Report::Unused => "pr-unused",
            Report::Typed => "pr-typed",
            Report::Complexity => "pr-complexity",
            Report::HotSpots => "pr-hotspots",
            Report::Cycles => "pr-cycles",
            Report::Upgrade => "pr-upgrade",
            Report::Update => "pr-update",
            Report::Deploy => "pr-deploy",
        }
    }
}

/// What a row of the list stands for.
#[derive(Clone)]
enum Row {
    /// Only a group.
    Group,
    /// A group inside another, by its key.
    Fold(String),
    /// Only words.
    Note,
    /// A function with types from a run, by index.
    Seen(usize),
    /// An import of a cycle: the cycle and its step.
    Import(usize, usize),
    /// By index into [`unused::Found::items`].
    Unused(usize),
    ForgetUsed,
    /// A folder or file of the typed tree.
    Path(String),
    /// A function: the file and its index there.
    Func(String, usize),
    Score(usize),
    /// A file by index into [`hot_spots::Found::files`].
    Hot(usize),
    Place { rel: String, line: usize, col: usize },
    /// Rewrites of one kind, by index into [`upgrade::Found::groups`].
    Rewrites(usize),
    /// A file the chosen rewrites change.
    Rewritten(String),
    /// A web page.
    Link(String),
    /// By index into the findings of [`deploy::Found`].
    Deploy(usize),
}

enum State {
    Running(Arc<AtomicBool>),
    Ready,
    Failed(String),
}

#[derive(Default)]
pub(super) struct Quality {
    list: Option<Entity<ReportList>>,
    /// The report the list's rows are of, and what each one is.
    shown: Option<Report>,
    rows: Vec<Row>,
    states: HashMap<Report, State>,
    /// Rows that are not as they start: folded, or unfolded.
    toggled: HashSet<(Report, String)>,
    /// A deletion asked for from the list, until its file changes.
    watch: Option<Watch>,
    unused: unused::Found,
    typed: typed::Found,
    complexity: complexity::Found,
    hot: hot_spots::Found,
    cycles: Vec<quality::cycles::Cycle>,
    upgrade: upgrade::Found,
    update: update::Found,
    deploy: deploy::Found,
}

impl Drop for Quality {
    fn drop(&mut self) {
        for s in self.states.values() {
            if let State::Running(cancel) = s {
                cancel.store(true, Ordering::Relaxed);
            }
        }
    }
}

impl Quality {
    /// Whether the row `key` is open; `start`: how it is before anyone touches it.
    fn open(&self, r: Report, key: &str, start: bool) -> bool {
        start != self.toggled.contains(&(r, key.to_string()))
    }

    fn running(&self, r: Report) -> bool {
        matches!(self.states.get(&r), Some(State::Running(_)))
    }
}

/// The project as a report reads it: the files on disk, with the unsaved text of open ones.
pub(super) struct Source {
    pub root: PathBuf,
    pub files: Vec<String>,
    pub texts: HashMap<String, String>,
    pub cancel: Arc<AtomicBool>,
}

impl Source {
    pub fn project(&self) -> Result<Project, String> {
        Project::read(&self.root, &self.files, &self.texts, &self.cancel).ok_or_else(|| tr("Cancelled").to_string())
    }

    pub fn text(&self, rel: &str) -> Option<String> {
        self.texts.get(rel).cloned().or_else(|| std::fs::read_to_string(self.root.join(rel)).ok())
    }
}

/// `name` and its columns in the file as it is now; where it was when it is gone.
fn place_of(text: &str, name: &str, line: usize, col: usize) -> (usize, usize) {
    let Some(facts) = quality::facts::Facts::read(text) else { return (line, col) };
    // Of several with one name the nearest.
    let found = (0..facts.defs.len()).filter(|&i| facts.qualified(i) == name).min_by_key(|&i| facts.defs[i].line.abs_diff(line));
    found.map_or((line, col), |i| (facts.defs[i].line, facts.defs[i].col))
}

/// What `rewrite_files` does with the new texts.
enum Goal {
    /// Shows the first as a diff.
    Preview,
    /// Writes them, in their editors when open; the message begins with the text.
    Write(Option<String>),
}

impl Workspace {
    /// Reads the project in the background, `work` makes something of it, `done` takes that.
    /// `cancel` stops it: `done` is not called then.
    pub(super) fn with_source<T: Send + 'static>(
        &mut self,
        cancel: Arc<AtomicBool>,
        work: impl FnOnce(&Source) -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T, String>, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root = self.root.clone();
        let texts: HashMap<String, String> = self
            .editors()
            .filter_map(|e| {
                let e = e.read(cx);
                let path = e.path.as_ref().filter(|p| e.buffer.is_dirty() && p.starts_with(&root))?;
                Some((run::relativize(&root, path), e.text_string()))
            })
            .collect();
        let stop = cancel.clone();
        let task = cx.background_executor().spawn(async move {
            let files = project::FileList::scan(&root).files;
            work(&Source { root, files, texts, cancel: stop })
        });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !cancel.load(Ordering::Relaxed) {
                    done(this, res, window, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Opens Inspect Code at one of its reports.
    pub(super) fn open_report(&mut self, r: Report, window: &mut Window, cx: &mut Context<Self>) {
        self.bottom = Some(BottomTool::Problems);
        self.set_problems_tab(ProblemsTab::Report(r), window, cx);
    }

    /// The tab was opened: works the report out the first time.
    pub(super) fn show_report(&mut self, r: Report, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.problems.focus.clone();
        self.report_list(&focus, window, cx);
        if self.quality.states.contains_key(&r) {
            self.quality_rows(r, cx);
        } else {
            self.run_report(r, window, cx);
        }
    }

    pub(super) fn run_report(&mut self, r: Report, window: &mut Window, cx: &mut Context<Self>) {
        let cancel = Arc::new(AtomicBool::new(false));
        if let Some(State::Running(old)) = self.quality.states.insert(r, State::Running(cancel.clone())) {
            old.store(true, Ordering::Relaxed);
        }
        match r {
            Report::Unused => self.report(r, cancel, unused::find, |q| &mut q.unused, window, cx),
            Report::Typed => {
                let (minor, flipped) = (self.python_minor(cx), self.quality.typed.offers.flipped());
                self.report(r, cancel, move |s| typed::find(s, minor, flipped), |q| &mut q.typed, window, cx);
            }
            Report::Cycles => self.report(r, cancel, cycles::find, |q| &mut q.cycles, window, cx),
            Report::Complexity => {
                let sort = self.quality.complexity.sort;
                self.report(r, cancel, move |s| complexity::find(s, sort), |q| &mut q.complexity, window, cx);
            }
            Report::HotSpots => {
                let repo = self.git(cx).map(|g| g.repo.clone());
                let (days, against) = (self.quality.hot.days, self.quality.hot.against);
                let find = move |s: &Source| {
                    let texts = s.texts.iter().map(|(rel, t)| (s.root.join(rel), t.clone())).collect();
                    hot_spots::find(repo, &texts, days, against, &s.cancel)
                };
                self.report(r, cancel, find, |q| &mut q.hot, window, cx);
            }
            Report::Upgrade => {
                let (ruff, before) = (self.ruff(cx), self.quality.upgrade.choice());
                self.report(r, cancel, move |s| upgrade::find(s, ruff, before), |q| &mut q.upgrade, window, cx);
            }
            Report::Update => {
                let Some(wanted) = self.quality.update.wanted.clone() else { return };
                let python = self.update_python(cx);
                self.report(r, cancel, move |s| update::find(s, python.as_deref(), wanted, &Default::default()), |q| &mut q.update, window, cx);
            }
            Report::Deploy => {
                let python = self.deploy_python(cx);
                self.report(r, cancel, move |s| deploy::find(s, python), |q| &mut q.deploy, window, cx);
            }
        }
        cx.notify();
    }

    fn report<T: Send + 'static>(
        &mut self,
        r: Report,
        cancel: Arc<AtomicBool>,
        work: impl FnOnce(&Source) -> Result<T, String> + Send + 'static,
        slot: fn(&mut Quality) -> &mut T,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let done = move |this: &mut Self, res: Result<T, String>, _: &mut Window, cx: &mut Context<Self>| {
            let state = match res {
                Ok(found) => {
                    *slot(&mut this.quality) = found;
                    State::Ready
                }
                Err(e) => State::Failed(e),
            };
            this.quality.states.insert(r, state);
            if this.problems.tab == ProblemsTab::Report(r) {
                this.quality.shown = None;
                this.quality_rows(r, cx);
            }
        };
        self.with_source(cancel, work, done, window, cx);
    }

    fn cancel_report(&mut self, r: Report, cx: &mut Context<Self>) {
        if let Some(State::Running(cancel)) = self.quality.states.insert(r, State::Failed(tr("Cancelled").into())) {
            cancel.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    /// The rows of the report, after its findings, its folds or its choices changed.
    fn quality_rows(&mut self, r: Report, cx: &mut Context<Self>) {
        let q = &self.quality;
        let rows: Vec<(Line, Row)> = match r {
            Report::Unused => unused::rows(q),
            Report::Typed => typed::rows(q),
            Report::Complexity => complexity::rows(q),
            Report::HotSpots => hot_spots::rows(q),
            Report::Cycles => cycles::rows(q),
            Report::Upgrade => upgrade::rows(q),
            Report::Update => update::rows(q),
            Report::Deploy => deploy::rows(q),
        };
        let (lines, rows): (Vec<Line>, Vec<Row>) = rows.into_iter().unzip();
        let Some(list) = self.quality.list.clone() else { return };
        self.quality.rows = rows;
        let same = self.quality.shown.replace(r) == Some(r);
        list.update(cx, |l, cx| if same { l.update_lines(lines, cx) } else { l.show(lines, cx) });
        cx.notify();
    }

    /// The list, made on first use.
    pub(super) fn report_list(&mut self, focus: &FocusHandle, window: &mut Window, cx: &mut Context<Self>) -> Entity<ReportList> {
        if let Some(l) = &self.quality.list {
            return l.clone();
        }
        let list = cx.new(|_| ReportList::new(focus.clone(), 84.));
        cx.subscribe_in(&list, window, |this, _, ev, window, cx| this.report_event(ev, window, cx)).detach();
        self.quality.list = Some(list.clone());
        list
    }

    pub(super) fn report_key(&mut self, k: &gpui::Keystroke, cx: &mut Context<Self>) -> bool {
        self.quality.list.clone().is_some_and(|l| l.update(cx, |l, cx| l.key(k, cx)))
    }

    fn report_event(&mut self, ev: &ReportEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.quality.shown else { return };
        let row = |i: &usize| self.quality.rows.get(*i).cloned();
        match ev {
            ReportEvent::FocusEditor => self.focus_editor(window, cx),
            ReportEvent::Fold(i) => {
                let Some(key) = row(i).and_then(|row| self.fold_key(&row, *i, cx)) else { return };
                let key = (r, key);
                if !self.quality.toggled.remove(&key) {
                    self.quality.toggled.insert(key);
                }
                self.quality_rows(r, cx);
            }
            ReportEvent::Check(i) => {
                match row(i) {
                    Some(Row::Rewrites(g)) => self.quality.upgrade.toggle(g),
                    Some(Row::Seen(o)) => self.quality.typed.offers.toggle(o),
                    _ => return,
                }
                self.quality_rows(r, cx);
            }
            ReportEvent::Open(i) => match row(i) {
                Some(Row::Unused(u)) => {
                    let Some(u) = self.quality.unused.items.get(u).cloned() else { return };
                    self.open_finding(&u.rel, &u.name, u.line, u.col, window, cx);
                }
                Some(Row::Func(rel, f)) => {
                    let Some(f) = self.quality.typed.report.functions.get(&rel).and_then(|v| v.get(f)).cloned() else { return };
                    self.open_finding(&rel, &f.name, f.line, f.col, window, cx);
                }
                Some(Row::Seen(o)) => {
                    let Some(o) = self.quality.typed.offers.get(o).cloned() else { return };
                    self.open_finding(&o.file, &o.name, o.line, o.col, window, cx);
                }
                Some(Row::Import(c, s)) => {
                    let Some((path, line)) = self.cycle_step(c, s).map(|s| (self.root.join(&s.from), s.lines.first().map_or(0, |l| l.0))) else { return };
                    self.navigate_to(NavPos { path, line, col: 0 }, window, cx);
                }
                Some(Row::Score(s)) => {
                    let Some((rel, s)) = self.quality.complexity.scores.get(s).cloned() else { return };
                    self.open_finding(&rel, &s.name, s.line, s.col, window, cx);
                }
                Some(Row::Hot(h)) => {
                    let Some(path) = self.quality.hot.files.get(h).map(|h| h.path.clone()) else { return };
                    self.open_file(&path, window, cx);
                }
                Some(Row::Deploy(i)) => self.open_deploy_finding(i, window, cx),
                Some(Row::Place { rel, line, col }) => self.navigate_to(NavPos { path: self.root.join(rel), line, col }, window, cx),
                Some(Row::Link(url)) => cx.open_url(&url),
                Some(Row::Path(rel) | Row::Rewritten(rel)) if self.root.join(&rel).is_file() => self.open_file(&self.root.join(rel), window, cx),
                _ => {}
            },
            ReportEvent::Press(i, button) => match row(i) {
                Some(Row::Unused(u)) if *button == 0 => self.delete_unused(u, window, cx),
                Some(Row::Unused(u)) => self.mark_used(u, cx),
                Some(Row::ForgetUsed) => self.forget_used(window, cx),
                Some(Row::Hot(h)) => {
                    let Some(path) = self.quality.hot.files.get(h).map(|h| h.path.clone()) else { return };
                    if *button == 0 { self.show_history(&path, None, cx) } else { self.who_knows(&path, None, cx) }
                }
                Some(Row::Func(rel, f)) => self.infer_types(rel, f, window, cx),
                Some(Row::Seen(o)) => self.annotate_seen(Some(o), window, cx),
                Some(Row::Import(c, s)) => self.move_import(c, s, *button == 0, window, cx),
                Some(Row::Rewritten(rel)) => self.preview_upgrade(rel, window, cx),
                Some(Row::Link(url)) => cx.open_url(&url),
                Some(Row::Deploy(i)) => self.fix_deploy_finding(i, window, cx),
                _ => {}
            },
        }
        cx.notify();
    }

    fn fold_key(&self, row: &Row, i: usize, cx: &gpui::App) -> Option<String> {
        Some(match row {
            Row::Path(rel) => rel.clone(),
            Row::Fold(key) => key.clone(),
            Row::Score(s) => complexity::key(self.quality.complexity.scores.get(*s)?),
            Row::Rewrites(g) => self.quality.upgrade.groups.get(*g)?.key(),
            // A group is known by its title.
            Row::Group => self.quality.list.as_ref()?.read(cx).heading(i)?,
            _ => return None,
        })
    }

    /// The file as it is, and whether that is an open editor's text.
    fn raw_text(&self, path: &Path, cx: &gpui::App) -> Option<(String, bool)> {
        match self.editors().find(|e| e.read(cx).path.as_deref() == Some(path)) {
            Some(e) => Some((e.read(cx).text_string(), true)),
            None => Some((std::fs::read_to_string(path).ok()?, false)),
        }
    }

    /// `change` of the text of each file (by its path in the project, with a test for the
    /// project's own modules), worked out in the background. The report is worked out again
    /// after it is written.
    fn rewrite_files(
        &mut self,
        files: Vec<String>,
        r: Report,
        goal: Goal,
        change: impl Fn(&str, &str, &dyn Fn(&str) -> bool) -> Option<String> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open: HashMap<PathBuf, String> = self.editors().filter_map(|e| Some((e.read(cx).path.clone()?, e.read(cx).text_string()))).collect();
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move {
            let own = |top: &str| super::problems_ui::is_first_party(&root, top);
            let mut out = Vec::new();
            let mut left = Vec::new();
            for rel in files {
                let path = root.join(&rel);
                let is_open = open.contains_key(&path);
                let text = open.get(&path).cloned().or_else(|| std::fs::read_to_string(&path).ok());
                match text.and_then(|t| Some((change(&rel, &t, &own)?, t))) {
                    Some((new, t)) => out.push((path, t, new, is_open)),
                    None => left.push(rel),
                }
            }
            (out, left)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (out, left) = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if matches!(goal, Goal::Preview) {
                    let Some((path, before, after, _)) = out.into_iter().next() else {
                        return this.show_toast(tr("The file changed meanwhile; look again").into(), true, cx);
                    };
                    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    let view = cx.new(|cx| DiffView::new(format!("{name} ({})", tr("Preview")), Some(path), tr("Now").into(), &before, tr("After").into(), &after, cx));
                    return this.open_diff(view, window, cx);
                }
                let wanted = out.len() + left.len();
                let done = this.apply_ruff_outputs(out, cx);
                let mut msg = plural(done, mark("{n} file changed"), mark("{n} files changed"));
                if done < wanted {
                    msg = format!("{msg}. {}", plural(wanted - done, mark("{n} file changed meanwhile and was left alone"), mark("{n} files changed meanwhile and were left alone")));
                }
                if let Goal::Write(Some(said)) = goal {
                    msg = format!("{said}. {msg}");
                }
                this.show_toast(msg, done < wanted, cx);
                this.run_report(r, window, cx);
            });
        })
        .detach();
    }

    /// The definition `name` of a file, found again in its text as it is now.
    fn open_finding(&mut self, rel: &str, name: &str, line: usize, col: usize, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<Editor>> {
        let path = self.root.join(rel);
        let Some(text) = self.file_text(&path, cx) else {
            self.show_toast(trf("Cannot open {file}", &[("file", rel)]), true, cx);
            return None;
        };
        let (line, col) = place_of(&text, name, line, col);
        self.navigate_to(NavPos { path: path.clone(), line, col }, window, cx);
        self.active_editor().filter(|e| e.read(cx).path.as_ref() == Some(&path)).cloned()
    }

    /// The row between the tabs and the findings: what was found, and the report's controls.
    pub(super) fn render_report(&mut self, r: Report, cx: &mut Context<Self>) -> AnyElement {
        let q = &self.quality;
        let (summary, controls) = match (r, q.states.get(&r)) {
            // Its version is chosen before anything is found.
            (Report::Upgrade, _) => (upgrade::summary(q), self.upgrade_controls(cx)),
            (Report::Update, _) => (update::summary(q), self.update_controls(cx)),
            (_, Some(State::Ready)) => match r {
                Report::Unused => (unused::summary(q), Vec::new()),
                Report::Typed => (typed::summary(q), self.seen_controls(cx)),
                Report::Cycles => (cycles::summary(q), Vec::new()),
                Report::HotSpots => (hot_spots::summary(q), self.hot_controls(cx)),
                Report::Deploy => (deploy::summary(q), Vec::new()),
                _ => (complexity::summary(q), self.complexity_controls(cx)),
            },
            _ => (String::new(), Vec::new()),
        };
        let bar = div()
            .flex_none()
            .min_h(ui_px(30.))
            .px(px(12.))
            .py(px(2.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .text_size(ui_px(12.))
            .child(div().flex_1().min_w(ui_px(160.)).one_line().text_color(Theme::text_muted()).child(summary))
            .children(controls);
        let body = match self.quality.states.get(&r) {
            Some(State::Ready) if !self.quality.rows.is_empty() => {
                div().flex_1().min_h_0().children(self.quality.list.clone()).into_any_element()
            }
            Some(State::Ready) if r == Report::Cycles => ui_kit::empty_state("circle-check", tr("No Python files import each other in a circle").to_string()).into_any_element(),
            Some(State::Ready) => ui_kit::empty_state("circle-check", tr("Nothing found").to_string()).into_any_element(),
            Some(State::Failed(e)) => ui_kit::empty_state("triangle-alert", e.clone()).into_any_element(),
            Some(State::Running(_)) | None => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .child(super::packages_ui::spinner("report-spin"))
                .child(div().text_color(Theme::text_muted()).child(tr("Reading the project…")))
                .child(ui_kit::button("report-cancel", tr("Cancel"), true, false).on_click(cx.listener(move |this, _, _, cx| this.cancel_report(r, cx))))
                .into_any_element(),
        };
        div().flex_1().min_h_0().flex().flex_col().child(bar).child(body).into_any_element()
    }

    #[cfg(feature = "smoke")]
    pub(super) fn seen_shown(&self) -> Vec<(String, u64, bool)> {
        self.quality.typed.offers.shown()
    }

    #[cfg(feature = "smoke")]
    pub(super) fn add_seen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.annotate_seen(None, window, cx);
    }

    /// Move Import on the first import of `file` in the first circle.
    #[cfg(feature = "smoke")]
    pub(super) fn move_first_import(&mut self, file: &str, window: &mut Window, cx: &mut Context<Self>) {
        let step = self.quality.cycles.first().and_then(|c| c.steps.iter().position(|s| s.from == file));
        if let Some(s) = step {
            self.move_import(0, s, false, window, cx);
        }
    }

    #[cfg(feature = "smoke")]
    pub(super) fn report_lines<'a>(&self, cx: &'a gpui::App) -> &'a [Line] {
        self.quality.list.as_ref().map_or(&[], |l| l.read(cx).lines())
    }

    /// Why report `r` has nothing to show.
    #[cfg(feature = "smoke")]
    pub(super) fn report_error(&self, r: Report) -> Option<&str> {
        match self.quality.states.get(&r) {
            Some(State::Failed(e)) => Some(e),
            _ => None,
        }
    }

    pub(super) fn report_running(&self, r: Report) -> bool {
        self.quality.running(r)
    }
}

/// Sees the first change of an editor: what was asked to go from it may be gone.
struct Watch {
    version: u64,
    _sub: Subscription,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_definition_is_found_where_it_is_now() {
        let text = "import os\n\n\nclass A:\n    def go(self):\n        pass\n\n\ndef go():\n    pass\n";
        assert_eq!(place_of(text, "A.go", 1, 0), (4, 8));
        assert_eq!(place_of(text, "go", 0, 0), (8, 4));
        assert_eq!(place_of(text, "gone", 3, 2), (3, 2));
        assert_eq!(place_of("def x(:\n", "go", 7, 1), (7, 1));
    }
}
