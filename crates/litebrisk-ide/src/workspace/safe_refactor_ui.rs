//! Rename, Find Usages and the writing of changes over the project's Python files, with
//! `refactor` finding the places in the background. What is not certain is shown in the Find
//! window with boxes to tick; all files change together or none does, as one undo step.

use lint::Pos;
use super::problems_ui::Intent;
use super::refactor_ui::{byte_of, plural, pos_of};
use super::{PopupItem, PopupKind, Target, Workspace};
use crate::editor::Editor;
use futures::future::{BoxFuture, FutureExt};
use gpui::prelude::FluentBuilder;
use gpui::{div, px, AnyElement, Context, Entity, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window};
use i18n::{mark, tr, trf};
use index::TrigramIndex;
use refactor::{Change, Conflict, Finder, Found, Project, Role, Types, Use, Why};
use std::collections::HashSet;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Lines of notes above a preview; the rest is counted.
const NOTES: usize = 4;

/// A search over the project that runs now.
struct Job {
    label: String,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
pub(super) struct SafeRefactor {
    job: Option<Job>,
    /// A newer job drops the answer of an older one.
    gen: u64,
    /// The rename the question is about.
    ask: Option<RenameAsk>,
    signature: Option<SignatureAsk>,
    pub(super) plan: Option<Plan>,
}

/// A rename of the name at a byte of a file.
#[derive(Clone)]
pub(super) struct RenameAsk {
    pub path: PathBuf,
    pub at: usize,
    pub old: String,
    pub new: String,
    /// Shown first, even when everything is certain.
    pub preview: bool,
}

/// A refactoring in the Refactoring Preview, waiting for Do Refactor.
pub(super) enum Plan {
    /// The boxes are in the Find window, in the order of `uses`.
    Rename { project: Arc<Project>, uses: Vec<Use>, old: String, new: String },
    /// The list shows what stays as it is.
    Changes(Planned),
}

/// Changes that are worked out.
pub(super) struct Planned {
    /// What Undo calls it; `None`: Undo cannot take it back.
    pub undo: Option<String>,
    pub changes: Vec<Change>,
    /// A new file with its text.
    pub created: Option<(PathBuf, String)>,
    /// Said when it is done.
    pub done: String,
}

/// A signature that a question is about.
struct SignatureAsk {
    path: PathBuf,
    at: usize,
    name: String,
    new: syntax::signature::NewSignature,
    /// The list the user has replaced by `new` already.
    before: Option<String>,
}

/// What a job needs from the window's state, taken at once on the UI thread.
pub(super) struct Scope {
    root: PathBuf,
    open: Vec<(PathBuf, String)>,
    index: Option<Arc<TrigramIndex>>,
    pub(super) types: Option<Arc<lsp::Server>>,
}

impl Scope {
    /// Reads the project's files as they are now. In the background.
    fn project(&self, cancel: Arc<AtomicBool>) -> Project {
        // The disk as it is: a file another program made a moment ago must not be missed.
        let list = Arc::new(project::FileList::scan(&self.root));
        let rel = |p: &Path| p.strip_prefix(&self.root).ok().map(|r| r.to_string_lossy().replace('\\', "/"));
        let roots: Vec<String> = project::Structure::load(&self.root).import_roots(&self.root).iter().filter_map(|p| rel(p)).collect();
        // A file made since the last look at the disk is open at least.
        let mut files = list.files.clone();
        let new: Vec<String> = self.open.iter().filter_map(|(p, _)| rel(p)).filter(|f| !files.contains(f)).collect();
        files.extend(new);
        // The index with what other programs changed meanwhile read again: a file it does not
        // know the text of must not be missed.
        let index = self.index.as_ref().map(|old| TrigramIndex::build(&list, Some(old)));
        let narrow = index.map(|idx| -> refactor::Narrow {
            Box::new(move |word| {
                let opts = search::Options { query: word.to_string(), case_sensitive: true, ..Default::default() };
                let found = idx.candidates(&index::plan(&opts), |_| false)?;
                Some(found.into_iter().map(|f| idx.path(f).to_string()).collect())
            })
        });
        Project::new(&self.root, &files, &roots, self.open.clone(), narrow, cancel)
    }
}

type Work<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// A line of a preview or a list of usages.
pub(super) struct Place {
    pub path: PathBuf,
    pub line: usize,
    pub cols: std::ops::Range<usize>,
    /// The line's text.
    pub text: String,
    pub why: Option<Why>,
    /// Says more than `why`.
    pub note: Option<String>,
    /// `None`: a list without boxes.
    pub ticked: Option<bool>,
}

pub(super) fn why_text(why: Why) -> &'static str {
    match why {
        Why::NoType => tr("the type is not known"),
        Why::OtherTypes => tr("can be something else too"),
        Why::Shape => tr("fits by its members only"),
        Why::String => tr("a string"),
        Why::Lookup => tr("a library can look it up by its name"),
        Why::Text => tr("a comment or documentation"),
        Why::Through => tr("through something else"),
    }
}

fn places(p: &Project, uses: &[Use], boxes: Option<&dyn Fn(&Use) -> bool>) -> Vec<Place> {
    uses.iter()
        .filter_map(|u| {
            let m = p.module(u.file)?;
            let (a, b) = (m.pos(u.range.start), m.pos(u.range.end));
            let line = m.text.split('\n').nth(a.line).unwrap_or("").to_string();
            Some(Place { path: p.path(u.file), line: a.line, cols: a.col..b.col.max(a.col), text: line, why: u.why, note: None, ticked: boxes.map(|f| f(u)) })
        })
        .collect()
}

/// What the first step of a rename found out.
enum Asked {
    /// Bases or libraries have the name too.
    Question(refactor::Relatives),
    Found(Box<Ready>),
    Gone,
}

/// The places a changed signature leaves as they are with the changes, or the overridden
/// methods to ask about.
type SignatureFound = Result<(refactor::SignatureChange, Vec<Place>), Vec<String>>;

struct Ready {
    project: Arc<Project>,
    uses: Vec<Use>,
    places: Vec<Place>,
    notes: Vec<String>,
}

impl Workspace {
    /// The texts of open Python files, with ty told about each, and of open templates.
    pub(super) fn refactor_scope(&mut self, cx: &mut Context<Self>) -> Scope {
        let open: Vec<(PathBuf, u64, String)> = self
            .editors()
            .filter_map(|e| {
                let e = e.read(cx);
                let path = e.path.clone().filter(|p| is_code(p) && e.is_python() || refactor::is_template(&p.to_string_lossy().replace('\\', "/")))?;
                Some((path, e.buffer.version(), e.text_string()))
            })
            .collect();
        for (p, v, t) in open.iter().filter(|o| is_code(&o.0)) {
            self.ty_sync(p, *v, t);
        }
        Scope {
            root: self.root.clone(),
            open: open.into_iter().map(|(p, _, t)| (p, t)).collect(),
            index: self.built_index(),
            types: self.lsp.ty().filter(|_| self.ty_is_ready()),
        }
    }

    /// Runs `work` over the project in the background, with `label` and Cancel in the status
    /// bar; `done` gets the answer unless it was cancelled or another job was started.
    pub(super) fn refactor_job<T: Send + 'static>(
        &mut self,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce(Arc<Project>, Option<Arc<lsp::Server>>) -> Work<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.refactor_job_with(None, label, window, cx, work, done);
    }

    /// The same with another text in the place of an open file's.
    fn refactor_job_with<T: Send + 'static>(
        &mut self,
        replaced: Option<(PathBuf, String)>,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce(Arc<Project>, Option<Arc<lsp::Server>>) -> Work<T> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let mut scope = self.refactor_scope(cx);
        if let Some((path, text)) = replaced {
            scope.open.retain(|o| o.0 != path);
            scope.open.push((path, text));
        }
        let job = &mut self.refactor.safe;
        if let Some(old) = job.job.take() {
            old.cancel.store(true, Ordering::Relaxed);
        }
        job.gen += 1;
        let gen = job.gen;
        let cancel = Arc::new(AtomicBool::new(false));
        job.job = Some(Job { label, cancel: cancel.clone() });
        let stopped = cancel.clone();
        let task = cx.background_executor().spawn(async move {
            let project = Arc::new(scope.project(cancel));
            work(project, scope.types).await
        });
        cx.spawn_in(window, async move |this, cx| {
            let answer = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.refactor.safe.gen != gen {
                    return;
                }
                this.refactor.safe.job = None;
                if !stopped.load(Ordering::Relaxed) {
                    done(this, answer, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// "Looking for 'name'…" and Cancel, for the status bar.
    pub(super) fn render_refactor_progress(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let job = self.refactor.safe.job.as_ref()?;
        let cancelled = job.cancel.load(Ordering::Relaxed);
        let cancel = div()
            .id("sb-refactor-cancel")
            .px(px(6.))
            .rounded(px(4.))
            .cursor_pointer()
            .text_color(crate::theme::Theme::accent())
            .hover(|s| s.bg(crate::theme::Theme::hover_row()))
            .child(tr("Cancel"))
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(j) = this.refactor.safe.job.take() {
                    j.cancel.store(true, Ordering::Relaxed);
                    this.status = tr("Cancelled").into();
                }
                cx.notify();
            }));
        Some(div().flex().items_center().gap(px(6.)).px(px(6.)).child(job.label.clone()).when(!cancelled, |d| d.child(cancel)).into_any_element())
    }

    #[cfg(feature = "smoke")]
    pub(super) fn refactor_running(&self) -> bool {
        self.refactor.safe.job.is_some()
    }

    // --- Rename -------------------------------------------------------------------------

    /// Shift+F6 in a Python file of the project: false when it is not one.
    pub(super) fn python_rename(&mut self, ed: &Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((path, text, at)) = self.project_spot(ed, None, cx) else { return false };
        let tree = ed.read(cx).tree_copy().or_else(|| super::refactor_ui::parse(&text));
        if tree.is_some_and(|t| refactor::in_place(&t, &text, at)) {
            self.local_rename(ed.clone(), cx);
            return true;
        }
        let pos = pos_of(&text, at);
        let file = path.clone();
        self.refactor_job(
            tr("Rename: looking at the name…").into(),
            window,
            cx,
            move |project, types| {
                Box::pin(async move {
                    let types = types.as_ref().map(|t| t as &dyn Types);
                    let f = project.file(&file)?;
                    let target = Finder { project: &project, types }.target(f, at).await?;
                    // A module is renamed with its file, a package with its folder.
                    let module = match &target {
                        refactor::Target::Module { path } => {
                            let base = project.root().join(path);
                            let file = ["py", "pyi"].iter().map(|e| base.with_extension(e)).find(|p| p.is_file());
                            file.or_else(|| base.is_dir().then_some(base))
                        }
                        _ => None,
                    };
                    Some((target, module))
                })
            },
            move |this, found, _, cx| {
                let Some((target, module)) = found else {
                    this.status = tr("Cannot rename this element").into();
                    return;
                };
                if let refactor::Target::Library(name) = &target {
                    this.status = trf("'{name}' is defined in a library: it cannot be renamed here", &[("name", name)]);
                    return;
                }
                this.nav.rename_module = module;
                this.nav.rename = Some((path, pos, target.name().to_string()));
                this.refactor.rename_at = Some(at);
                this.open_popup(PopupKind::Rename);
                if let Some(pp) = this.popup.as_mut() {
                    pp.query = target.name().to_string();
                }
                this.refresh_popup();
                cx.notify();
            },
        );
        true
    }

    /// The Rename popup's answer for a name of the project: look for everything that changes,
    /// ask about what is overridden, then change it or show it.
    pub(super) fn safe_rename(&mut self, ask: RenameAsk, window: &mut Window, cx: &mut Context<Self>) {
        self.look_for_rename(ask, None, window, cx);
    }

    /// The question's answer: `whole` with what is overridden.
    pub(super) fn answer_rename(&mut self, whole: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ask) = self.refactor.safe.ask.take() {
            self.look_for_rename(ask, Some(whole), window, cx);
        }
    }

    fn look_for_rename(&mut self, ask: RenameAsk, whole: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.nav.rename_text;
        let q = ask.clone();
        self.refactor_job(
            trf("Rename: looking for '{name}'…", &[("name", &ask.old)]),
            window,
            cx,
            move |project, types| {
                Box::pin(async move {
                    let finder = Finder { project: &project, types: types.as_ref().map(|t| t as &dyn Types) };
                    let Some(file) = project.file(&q.path) else { return Asked::Gone };
                    let Some(target) = finder.target(file, q.at).await.filter(|t| t.name() == q.old) else { return Asked::Gone };
                    let relatives = finder.relatives(&target).await;
                    if whole.is_none() && !(relatives.others.is_empty() && relatives.libraries.is_empty()) {
                        return Asked::Question(relatives);
                    }
                    let mut found = finder.find(&target, whole.unwrap_or(true)).await;
                    if text {
                        found.uses.extend(words_in_text(&project, &q.old));
                        found.uses = refactor::tidy(std::mem::take(&mut found.uses));
                    }
                    let conflicts = refactor::conflicts(&project, &target, &found, &q.new);
                    let notes = notes(&project, &q.new, &conflicts, &relatives, &found);
                    let ticked = |u: &Use| u.why.is_none() || text && u.why == Some(Why::Text);
                    let places = places(&project, &found.uses, Some(&ticked));
                    Asked::Found(Box::new(Ready { uses: found.uses, places, notes, project: project.clone() }))
                })
            },
            move |this, answer, window, cx| match answer {
                Asked::Gone => this.status = tr("Rename: the file changed; try again").into(),
                Asked::Question(r) => this.ask_about_bases(ask, r),
                Asked::Found(ready) => {
                    let Ready { project, uses, places, notes } = *ready;
                    let unsure = uses.iter().any(|u| u.why.is_some_and(|w| w != Why::Text));
                    let plan = Plan::Rename { project, uses, old: ask.old.clone(), new: ask.new.clone() };
                    if ask.preview || unsure || !notes.is_empty() {
                        let title = trf("Refactoring Preview: rename '{old}' to '{new}'", &[("old", &ask.old), ("new", &ask.new)]);
                        if !ask.preview {
                            this.status = tr("Not everything is certain: look through the list, then Do Refactor").into();
                        }
                        this.show_places(title, places, notes, window, cx);
                        this.refactor.safe.plan = Some(plan);
                    } else {
                        this.refactor.safe.plan = Some(plan);
                        this.do_plan(places.iter().map(|p| p.ticked == Some(true)).collect(), window, cx);
                    }
                }
            },
        );
    }

    /// "Rename the base too?", as a list like the other refactorings' questions.
    fn ask_about_bases(&mut self, ask: RenameAsk, r: refactor::Relatives) {
        let item = |label: String, detail: String, whole: bool| PopupItem { label, detail, hint: String::new(), target: Target::Intention(Box::new(Intent::AnswerRename(whole))) };
        let mut items = Vec::new();
        if r.others.is_empty() {
            items.push(item(tr("Rename anyway").into(), trf("{library} calls it by the old name", &[("library", &names(&r.libraries))]), true));
        } else {
            let detail = if r.libraries.is_empty() { tr("so that it still overrides them").into() } else { trf("{library} calls it by the old name", &[("library", &names(&r.libraries))]) };
            items.push(item(trf("Rename all: {names}", &[("names", &names(&r.others))]), detail, true));
            items.push(item(tr("Rename only here").into(), tr("and what overrides it").into(), false));
        }
        let title = if r.libraries.is_empty() { tr("Rename: the name is defined in a base, too") } else { tr("Rename: the name is a library's, too") };
        self.problems.intents = items;
        self.problems.intents_title = Some(title);
        self.refactor.safe.ask = Some(ask);
        self.open_popup(PopupKind::Intentions);
    }

    /// Makes the changes of the plan at the ticked places.
    pub(super) fn do_plan(&mut self, ticked: Vec<bool>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plan) = self.refactor.safe.plan.take() else { return };
        let (project, uses, old, new) = match plan {
            Plan::Rename { project, uses, old, new } => (project, uses, old, new),
            Plan::Changes(planned) => return self.make_changes(planned, window, cx),
        };
        let uses: Vec<Use> = uses.into_iter().zip(ticked).filter(|(_, t)| *t).map(|(u, _)| u).collect();
        if uses.is_empty() {
            self.status = tr("Nothing to rename").into();
            return;
        }
        let count = uses.len();
        let label = trf("Rename '{old}' to '{new}'", &[("old", &old), ("new", &new)]);
        let (o, n) = (old.clone(), new.clone());
        let task = cx.background_executor().spawn(async move { refactor::changes(&project, &refactor::edits(&uses, &o, &n)) });
        cx.spawn_in(window, async move |this, cx| {
            let changes = task.await;
            let _ = this.update_in(cx, |this, window, cx| match changes {
                Ok(changes) => {
                    let files = changes.len();
                    let done = trf(
                        "Renamed '{old}' to '{new}': {count} occurrence(s) in {n} file(s)",
                        &[("old", &old), ("new", &new), ("count", &count.to_string()), ("n", &files.to_string())],
                    );
                    this.make_changes(Planned { undo: Some(label), changes, created: None, done }, window, cx);
                }
                Err(path) => {
                    let name = path.display().to_string();
                    this.show_toast(trf("Rename: {path} would not be valid Python afterwards; nothing was changed", &[("path", &name)]), true, cx);
                }
            });
        })
        .detach();
    }

    /// Shows what a refactoring cannot change before it is done; without such places it is done
    /// at once.
    pub(super) fn propose(&mut self, title: String, left: Vec<Place>, notes: Vec<String>, plan: Plan, window: &mut Window, cx: &mut Context<Self>) {
        let ask = !left.is_empty();
        if ask {
            self.show_places(title, left, notes, window, cx);
            self.status = tr("Not everything is certain: look through the list, then Do Refactor").into();
        }
        self.refactor.safe.plan = Some(plan);
        if !ask {
            self.do_plan(Vec::new(), window, cx);
        }
    }

    // --- Change Signature ---------------------------------------------------------------

    /// Changes the parameters of the function whose name is at `at`, with its overrides,
    /// overloads and calls.
    pub(super) fn safe_signature(&mut self, path: PathBuf, at: usize, name: String, new: syntax::signature::NewSignature, window: &mut Window, cx: &mut Context<Self>) {
        self.look_for_calls(SignatureAsk { path, at, name, new, before: None }, None, window, cx);
    }

    pub(super) fn answer_signature(&mut self, whole: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ask) = self.refactor.safe.signature.take() {
            self.look_for_calls(ask, Some(whole), window, cx);
        }
    }

    fn look_for_calls(&mut self, ask: SignatureAsk, whole: Option<bool>, window: &mut Window, cx: &mut Context<Self>) {
        let (path, at, new) = (ask.path.clone(), ask.at, ask.new.clone());
        // Edited by hand: the search goes over the file as it was, with the types of today.
        let by_hand = match &ask.before {
            None => None,
            Some(old) => match self.file_text(&path, cx).and_then(|t| Shift::new(&path, t, at, old)) {
                Some(s) => Some(s),
                None => {
                    self.status = tr("Change Signature: the file changed; start again").into();
                    return;
                }
            },
        };
        let replaced = by_hand.as_ref().map(|s| (path.clone(), s.old.clone()));
        self.refactor_job_with(
            replaced,
            trf("Changing the signature of '{name}'…", &[("name", &ask.name)]),
            window,
            cx,
            move |project, types| {
                Box::pin(async move {
                    let shifted = by_hand.as_ref().zip(types.as_ref()).map(|(shift, types)| Shifted { shift: shift.clone(), types: types.clone() });
                    let types = shifted.as_ref().map(|s| s as &dyn Types).or(types.as_ref().map(|t| t as &dyn Types));
                    let finder = Finder { project: &project, types };
                    let gone = || tr("Change Signature: the file changed; start again").to_string();
                    let file = project.file(&path).ok_or_else(gone)?;
                    let f = refactor::FuncId { file, at };
                    let (group, related) = finder.signature_group(f, whole.unwrap_or(true)).ok_or_else(gone)?;
                    if whole.is_none() && !related.is_empty() {
                        return Ok(Err(related));
                    }
                    let mut change = finder.change_signature(f, &group, &new, by_hand.is_some()).await?;
                    let mut left = left_places(&project, &change.left);
                    if let Some(s) = &by_hand {
                        for l in left.iter_mut().filter(|l| l.path == path) {
                            l.line = s.now(Pos { line: l.line, col: 0 }).line;
                        }
                        for c in change.changes.iter_mut().filter(|c| c.path == path) {
                            c.before = s.text.clone();
                        }
                        change.changes.retain(|c| c.before != c.after);
                    }
                    Ok(Ok((change, left)))
                })
            },
            move |this, answer: Result<SignatureFound, String>, window, cx| {
                let (change, left) = match answer {
                    Err(e) => {
                        this.status = trf("Change Signature: {e}", &[("e", &e)]);
                        return;
                    }
                    Ok(Err(related)) => {
                        let item = |label: String, whole| PopupItem {
                            label,
                            detail: String::new(),
                            hint: String::new(),
                            target: Target::Intention(Box::new(Intent::AnswerSignature(whole))),
                        };
                        this.problems.intents =
                            vec![item(trf("Change all: {names}", &[("names", &names(&related))]), true), item(tr("Change only here and what overrides it").into(), false)];
                        this.problems.intents_title = Some(tr("Change Signature: the method overrides another"));
                        this.refactor.safe.signature = Some(ask);
                        this.open_popup(PopupKind::Intentions);
                        return;
                    }
                    Ok(Ok(found)) => found,
                };
                let calls = plural(change.calls, mark("{n} call"), mark("{n} calls"));
                let mut done = trf("Changed the signature of '{name}': {calls} updated", &[("name", &ask.name), ("calls", &calls)]);
                if change.functions > 1 {
                    done.push_str(&trf(", {n} definitions", &[("n", &change.functions.to_string())]));
                }
                if ask.before.is_some() {
                    if let Some(ed) = this.editors().find(|e| e.read(cx).path.as_deref() == Some(ask.path.as_path())).cloned() {
                        ed.update(cx, |e, cx| e.signature_settled(cx));
                    }
                }
                let title = trf("Refactoring Preview: these places stay as they are when the signature of '{name}' changes", &[("name", &ask.name)]);
                let label = trf("Change Signature of '{name}'", &[("name", &ask.name)]);
                this.propose(title, left, Vec::new(), Plan::Changes(Planned { undo: Some(label), changes: change.changes, created: None, done }), window, cx);
            },
        );
    }

    // --- Update calls ----------------------------------------------------------------------

    /// A list of parameters was edited: whether anything in the project uses the function
    /// decides if its calls are offered for an update.
    pub(super) fn signature_edited(&mut self, ed: Entity<Editor>, cx: &mut Context<Self>) {
        let Some(name) = ed.read(cx).edited_function().map(str::to_string) else { return };
        let scope = self.refactor_scope(cx);
        let word = name.clone();
        let task = cx.background_executor().spawn(async move {
            let p = scope.project(Arc::default());
            // Once is its definition.
            p.scan(&[&word], |m| vec![index::usages::count(&m.text, &[&word]).iter().map(|h| h.bare + h.attr).sum::<usize>()]).into_iter().sum::<usize>() > 0
        });
        cx.spawn(async move |_, cx| {
            let used = task.await;
            let _ = ed.update(cx, |e, cx| e.set_function_used(&name, used, cx));
        })
        .detach();
    }

    pub(super) fn update_calls_item(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Option<PopupItem> {
        let e = ed.read(cx);
        let s = e.edited_signature()?;
        let rope = e.buffer.rope();
        let line = rope.char_to_line(rope.byte_to_char(s.at));
        let tree = e.tree_copy()?;
        let end = syntax::signature::definition_at(&tree, &e.text_string(), s.at)?.params_range?.end;
        let here = (line..=rope.char_to_line(rope.byte_to_char(end))).contains(&e.caret_line_col().0);
        here.then(|| PopupItem {
            label: trf("Update calls of '{name}' to the new signature", &[("name", &s.name)]),
            detail: String::new(),
            hint: String::new(),
            target: Target::Intention(Box::new(Intent::UpdateCalls)),
        })
    }

    /// Update calls: the signature stands, the calls and overrides follow.
    pub(super) fn update_calls(&mut self, ed: &Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        let e = ed.read(cx);
        let (Some(path), Some(s)) = (e.path.clone(), e.edited_signature()) else { return };
        if let Err(e) = refactor::check_parameters(&s.new.text) {
            self.status = trf("Change Signature: {e}", &[("e", &e)]);
            return;
        }
        self.look_for_calls(SignatureAsk { path, at: s.at, name: s.name, new: s.new, before: Some(s.before) }, None, window, cx);
    }

    // --- Writing ------------------------------------------------------------------------

    /// Writes changed texts: files in editors as one undo step each, the others on the disk in
    /// the background. All of them or none, and Undo takes all back at once.
    pub(super) fn make_changes(&mut self, planned: Planned, window: &mut Window, cx: &mut Context<Self>) {
        let Planned { undo: label, changes, created, done } = planned;
        if changes.is_empty() && created.is_none() {
            self.status = done;
            return;
        }
        let editor = |this: &Self, p: &Path, cx: &gpui::App| this.editors().find(|e| e.read(cx).path.as_deref() == Some(p)).cloned();
        let (open, closed): (Vec<Change>, Vec<Change>) = changes.into_iter().partition(|c| editor(self, &c.path, cx).is_some());
        let stale = move |this: &Self, cx: &gpui::App| {
            let changed = |c: &&Change| editor(this, &c.path, cx).is_none_or(|e| e.read(cx).text_string() != c.before);
            open.iter().find(changed).map(|c| c.path.clone()).map_or(Ok(open.clone()), Err)
        };
        let meanwhile = |p: &Path| trf("{path} changed meanwhile: nothing was changed, try again", &[("path", &p.display().to_string())]);
        if let Err(p) = stale(self, cx) {
            self.show_toast(meanwhile(&p), true, cx);
            return;
        }
        let new = created.clone();
        let task = cx.background_executor().spawn(async move {
            let folders = match &new {
                Some((p, t)) => create(p, t).map_err(|e| refactor::WriteError::Failed { path: p.clone(), error: e.to_string(), kept: Vec::new() })?,
                None => Vec::new(),
            };
            let written = refactor::write(&closed, |p, t| history::record(p, t, history::Label::BeforeRefactor));
            if let (Err(_), Some((p, _))) = (&written, &new) {
                take_back(p, &folders);
            }
            written.map(|w| (w, folders))
        });
        let new_file = created.clone();
        cx.spawn_in(window, async move |this, cx| {
            let written = task.await;
            let back = this.update_in(cx, |this, _, cx| {
                let (written, folders) = match written {
                    Ok(w) => w,
                    Err(e) => {
                        let text = match e {
                            refactor::WriteError::Changed(files) => files.first().map(|p| meanwhile(p)).unwrap_or_default(),
                            refactor::WriteError::Failed { path, error, kept } => {
                                let mut s = trf("Could not write {path}: {error}", &[("path", &path.display().to_string()), ("error", &error)]);
                                s.push_str(&if kept.is_empty() {
                                    tr("; the other files are as they were").to_string()
                                } else {
                                    let names: Vec<String> = kept.iter().map(|p| p.display().to_string()).collect();
                                    trf("; changed already: {files}", &[("files", &names.join(", "))])
                                });
                                s
                            }
                        };
                        this.show_toast(text, true, cx);
                        return None;
                    }
                };
                let open = match stale(this, cx) {
                    Ok(open) => open,
                    // Typed into while the others were written: those go back.
                    Err(p) => {
                        this.show_toast(meanwhile(&p), true, cx);
                        return Some((written, folders));
                    }
                };
                let mut undo: Vec<_> = written.iter().map(|w| (w.path.clone(), Some(w.before.clone()), w.after.clone(), false)).collect();
                for c in open {
                    history::record(&c.path, &c.before, history::Label::BeforeRefactor);
                    if let Some(ed) = this.editors().find(|e| e.read(cx).path.as_deref() == Some(c.path.as_path())).cloned() {
                        ed.update(cx, |e, cx| e.replace_all_text(&c.after, cx));
                        undo.push((c.path, Some(c.before), c.after, true));
                    }
                }
                let paths: Vec<PathBuf> = written.into_iter().map(|w| w.path).collect();
                this.files_written(&paths, cx);
                if let Some((path, text)) = created.clone() {
                    // New folders are reported to ty too (a namespace package is a folder).
                    let new: Vec<PathBuf> = folders.into_iter().chain([path.clone()]).collect();
                    this.ty_files_rescanned(&new, &[]);
                    this.reload_tree_near(path.parent().unwrap_or(&path));
                    this.reindex_files(cx);
                    undo.push((path, None, text, false));
                }
                this.nav.last_refactor = label.map(|l| (l, undo));
                this.status = done;
                this.refresh_git(cx);
                cx.notify();
                None
            });
            if let Ok(Some((written, folders))) = back {
                let undo = cx.background_executor().spawn(async move {
                    if let Some((p, _)) = &new_file {
                        take_back(p, &folders);
                    }
                    for w in written {
                        // The toast has said that nothing was changed; Local History has the text.
                        let _ = platform::fs::write_atomic(&w.path, w.before.as_bytes());
                    }
                });
                undo.await;
            }
        })
        .detach();
    }

    /// Files changed on the disk by Litebrisk IDE itself: ty and the indexes read them again.
    fn files_written(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        if let Some(ty) = self.lsp.ty() {
            ty.files_changed(paths);
        }
        self.text_files_saved(paths, cx);
    }

    // --- Find Usages --------------------------------------------------------------------

    /// Alt+F7 in a Python file of the project; false when it is not one.
    pub(super) fn python_usages(&mut self, ed: &Entity<Editor>, at: Option<Pos>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((path, text, byte)) = self.project_spot(ed, at, cx) else { return false };
        let pos = pos_of(&text, byte);
        let name = word_at(&text, byte);
        if name.is_empty() {
            return false;
        }
        let ed = ed.clone();
        self.refactor_job(
            trf("Looking for usages of '{name}'…", &[("name", &name)]),
            window,
            cx,
            move |project, types| {
                Box::pin(async move {
                    let finder = Finder { project: &project, types: types.as_ref().map(|t| t as &dyn Types) };
                    let file = project.file(&path)?;
                    let target = finder.target(file, byte).await?;
                    if matches!(target, refactor::Target::Library(_) | refactor::Target::Module { .. }) {
                        return None;
                    }
                    let mut uses = finder.find(&target, true).await.uses;
                    let definitions: HashSet<(usize, usize)> = uses.iter().filter(|u| u.role == Role::Definition).map(|u| (u.file, u.range.start)).collect();
                    uses.retain(|u| u.role != Role::Definition && u.why != Some(Why::Text));
                    // What only the types lead to: an attribute under another name's object.
                    for l in match &types {
                        Some(t) => Types::references(t, &path, pos).await.unwrap_or_default(),
                        None => Vec::new(),
                    } {
                        let Some((f, m)) = project.file(&l.path).and_then(|f| Some((f, project.module(f)?))) else { continue };
                        let (Some(a), Some(b)) = (m.byte(l.start), m.byte(l.end)) else { continue };
                        if !definitions.contains(&(f, a)) {
                            uses.push(Use::sure(f, a..b, Role::Use));
                        }
                    }
                    let uses = refactor::tidy(uses);
                    Some((target.name().to_string(), places(&project, &uses, None)))
                })
            },
            move |this, found, window, cx| {
                let Some((name, places)) = found else { return this.server_usages(ed, at, window, cx) };
                let sure = places.iter().filter(|p| p.why.is_none()).count();
                let n = this.show_places(trf("Usages of '{name}'", &[("name", &name)]), places, Vec::new(), window, cx);
                this.status = match n {
                    0 => trf("No usages of '{name}' found", &[("name", &name)]),
                    n if n > sure => {
                        let maybe = plural(n - sure, mark("{n} possible"), mark("{n} possible"));
                        trf("{n} usage(s) of '{name}', {maybe}", &[("n", &sure.min(n).to_string()), ("name", &name), ("maybe", &maybe)])
                    }
                    n => trf("{n} usage(s) of '{name}'", &[("n", &n.to_string()), ("name", &name)]),
                };
            },
        );
        true
    }

    /// The editor's file, text and caret when it is Python code of the project.
    fn project_spot(&self, ed: &Entity<Editor>, at: Option<Pos>, cx: &gpui::App) -> Option<(PathBuf, String, usize)> {
        let e = ed.read(cx);
        let path = e.path.clone().filter(|p| is_code(p) && e.is_python() && p.starts_with(&self.root))?;
        let text = e.text_string();
        let byte = match at {
            Some(p) => byte_of(&text, p)?,
            None => e.buffer.rope().char_to_byte(e.buffer.primary().head),
        };
        Some((path, text, byte))
    }
}

/// Writes a new file with the folders it needs; the folders that were made, outer ones first.
fn create(path: &Path, text: &str) -> std::io::Result<Vec<PathBuf>> {
    use std::io::Write;
    let mut folders: Vec<PathBuf> = path.ancestors().skip(1).take_while(|d| !d.exists()).map(Path::to_path_buf).collect();
    folders.reverse();
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::OpenOptions::new().write(true).create_new(true).open(path)?.write_all(text.as_bytes())?;
    Ok(folders)
}

fn take_back(path: &Path, folders: &[PathBuf]) {
    let _ = std::fs::remove_file(path);
    for d in folders.iter().rev() {
        let _ = std::fs::remove_dir(d);
    }
}

/// Places that a refactoring leaves as they are, with the reason.
pub(super) fn left_places(p: &Project, left: &[refactor::Left]) -> Vec<Place> {
    left.iter()
        .filter_map(|l| {
            let m = p.module(p.file(&l.path)?)?;
            let (a, b) = (m.pos(l.at.start), m.pos(l.at.end));
            let text = m.text.split('\n').nth(a.line).unwrap_or("").to_string();
            let end = if a.line == b.line { b.col } else { text.chars().count() };
            Some(Place { path: l.path.clone(), line: a.line, cols: a.col..end, text, why: Some(Why::Through), note: Some(l.why.clone()), ticked: None })
        })
        .collect()
}

/// A file whose parameter list was edited by hand: the text with the old list, and where its
/// places are in the text of today.
#[derive(Clone)]
struct Shift {
    path: PathBuf,
    text: String,
    old: String,
    old_end: Pos,
    new_end: Pos,
}

impl Shift {
    fn new(path: &Path, text: String, at: usize, old_list: &str) -> Option<Shift> {
        let tree = super::refactor_ui::parse(&text)?;
        let d = syntax::signature::definition_at(&tree, &text, at).filter(|d| d.name_range.start == at)?;
        let r = d.params_range?;
        let mut old = text.clone();
        old.replace_range(r.clone(), old_list);
        let (old_end, new_end) = (pos_of(&old, r.start + old_list.len()), pos_of(&text, r.end));
        Some(Shift { path: path.to_path_buf(), text, old, old_end, new_end })
    }

    /// A place behind `from`, as far behind `to`; one before it stays.
    fn moved(p: Pos, from: Pos, to: Pos) -> Pos {
        if p < from {
            p
        } else if p.line == from.line {
            Pos { line: to.line, col: p.col - from.col + to.col }
        } else {
            Pos { line: p.line - from.line + to.line, col: p.col }
        }
    }

    fn now(&self, p: Pos) -> Pos {
        Self::moved(p, self.old_end, self.new_end)
    }

    fn was(&self, p: Pos) -> Pos {
        Self::moved(p, self.new_end, self.old_end)
    }
}

/// ty knows the text of today, the search goes over the one before the edit.
struct Shifted {
    shift: Shift,
    types: Arc<lsp::Server>,
}

impl Shifted {
    fn ask(&self, path: &Path, at: Pos) -> Pos {
        if path == self.shift.path {
            self.shift.now(at)
        } else {
            at
        }
    }

    fn answer(&self, locations: BoxFuture<'static, Option<Vec<lsp::Location>>>) -> BoxFuture<'static, Option<Vec<lsp::Location>>> {
        let shift = self.shift.clone();
        async move {
            let mut found = locations.await?;
            for l in found.iter_mut().filter(|l| l.path == shift.path) {
                (l.start, l.end) = (shift.was(l.start), shift.was(l.end));
            }
            Some(found)
        }
        .boxed()
    }
}

impl Types for Shifted {
    fn definition(&self, path: &Path, at: Pos) -> BoxFuture<'static, Option<Vec<lsp::Location>>> {
        self.answer(Types::definition(&self.types, path, self.ask(path, at)))
    }

    fn references(&self, path: &Path, at: Pos) -> BoxFuture<'static, Option<Vec<lsp::Location>>> {
        self.answer(Types::references(&self.types, path, self.ask(path, at)))
    }

    fn ancestry(&self, path: &Path, at: Pos) -> BoxFuture<'static, Option<Vec<lsp::HierItem>>> {
        let shift = self.shift.clone();
        let answer = Types::ancestry(&self.types, path, self.ask(path, at));
        async move {
            let mut found = answer.await?;
            for h in found.iter_mut().filter(|h| h.path == shift.path) {
                h.at = shift.was(h.at);
            }
            Some(found)
        }
        .boxed()
    }
}

/// The first few names, for a line of a question.
fn names(v: &[String]) -> String {
    let more = v.len().saturating_sub(3);
    let shown = v.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
    if more == 0 {
        shown
    } else {
        trf("{names} and {n} more", &[("names", &shown), ("n", &more.to_string())])
    }
}

fn is_code(p: &Path) -> bool {
    matches!(p.extension().and_then(|e| e.to_str()), Some("py" | "pyi"))
}

/// The identifier around a byte.
pub(super) fn word_at(text: &str, at: usize) -> String {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    let start = text[..at].char_indices().rev().take_while(|(_, c)| part(*c)).last().map_or(at, |(i, _)| i);
    text[start..].chars().take_while(|c| part(*c)).collect()
}

/// The name as a word in any comment or string: only when the box in the popup is ticked.
fn words_in_text(p: &Project, name: &str) -> Vec<Use> {
    p.scan(&[name], |m| syntax::text_occurrences(&m.tree, &m.text, name).into_iter().map(|r| Use::maybe(m.file, r, Role::Text, Why::Text)).collect())
}

/// What the preview says above the list.
fn notes(p: &Project, new: &str, conflicts: &[Conflict], r: &refactor::Relatives, found: &Found) -> Vec<String> {
    let mut out = Vec::new();
    let place = |c: &Conflict| {
        let (file, at) = c.place();
        let line = p.module(file).map_or(0, |m| m.pos(at).line + 1);
        format!("{}:{line}", p.rel(file))
    };
    for c in conflicts {
        let at = place(c);
        out.push(match c {
            Conflict::InClass { class, .. } => trf("{class} already has '{name}' ({place})", &[("class", class), ("name", new), ("place", &at)]),
            Conflict::InModule { .. } => trf("The module already has '{name}' ({place})", &[("name", new), ("place", &at)]),
            Conflict::InFunction { .. } => trf("The function already has '{name}' ({place})", &[("name", new), ("place", &at)]),
            Conflict::Hidden { .. } => trf("'{name}' means something else at {place}", &[("name", new), ("place", &at)]),
        });
    }
    let more = out.len().saturating_sub(NOTES);
    if more > 0 {
        out.truncate(NOTES);
        out.push(trf("…and {n} more", &[("n", &more.to_string())]));
    }
    if !r.libraries.is_empty() {
        out.push(trf("{library} of a library calls it by the old name", &[("library", &r.libraries.join(", "))]));
    }
    if !r.unknown.is_empty() {
        out.push(trf("Nothing is known about {bases}: it may have the name too", &[("bases", &r.unknown.join(", "))]));
    }
    if found.open_calls > 0 {
        out.push(trf("{calls} pass **mapping, which can have the old name in it", &[("calls", &plural(found.open_calls, mark("{n} call"), mark("{n} calls")))]));
    }
    let unread = p.unread();
    if !unread.is_empty() {
        let names: HashSet<String> = unread.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).collect();
        let mut names: Vec<String> = names.into_iter().collect();
        names.sort();
        out.push(trf("Not looked into (not UTF-8 text, or too large): {files}", &[("files", &names.join(", "))]));
    }
    out
}
