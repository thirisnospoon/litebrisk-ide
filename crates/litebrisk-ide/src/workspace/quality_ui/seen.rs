//! Types from real runs in Inspect Code › Typed Code: Collect Types from a Run starts the
//! selected configuration under `run::seen_types`; what it saw is offered as annotations, each
//! with the number of calls behind it, with a preview and Add Annotations.

use super::{Goal, Quality, Report, Row, Source};
use crate::ui_kit;
use crate::workspace::before_launch_ui::Then;
use crate::workspace::refactor_ui::plural;
use crate::workspace::report_list::Line;
use crate::workspace::{BottomTool, Workspace};
use gpui::prelude::*;
use gpui::{AnyElement, Context, Window};
use i18n::{mark, tr, trf};
use quality::seen::{self, Offer, Seen};
use quality::Project;
use run::{RunConfig, RunKind};
use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Default)]
pub(super) struct Offers {
    list: Vec<Offer>,
    /// Those that are not as they start.
    flipped: HashSet<(String, String)>,
}

/// The run whose types are waited for.
pub(in crate::workspace) struct Watched {
    /// The configuration's name, which is the name of its Run tab.
    name: String,
    /// It has not ended once: then having no types is an error. A Rerun may be without them.
    first: bool,
}

/// One call may be an odd one, and a framework's decorator may read the annotations: those
/// are for the user to choose.
fn starts_on(o: &Offer) -> bool {
    o.calls > 1 && o.decorator.is_none()
}

impl Offers {
    pub(super) fn flipped(&self) -> HashSet<(String, String)> {
        self.flipped.clone()
    }

    pub(super) fn toggle(&mut self, i: usize) {
        let Some(o) = self.list.get(i) else { return };
        let key = (o.file.clone(), o.name.clone());
        if !self.flipped.remove(&key) {
            self.flipped.insert(key);
        }
    }

    pub(super) fn get(&self, i: usize) -> Option<&Offer> {
        self.list.get(i)
    }

    fn on(&self, o: &Offer) -> bool {
        starts_on(o) != self.flipped.contains(&(o.file.clone(), o.name.clone()))
    }

    /// The names of the chosen functions of a file.
    fn chosen(&self, file: &str) -> BTreeSet<String> {
        self.list.iter().filter(|o| o.file == file && self.on(o)).map(|o| o.name.clone()).collect()
    }

    fn files(&self) -> Vec<String> {
        let all: BTreeSet<&String> = self.list.iter().filter(|o| self.on(o)).map(|o| &o.file).collect();
        all.into_iter().cloned().collect()
    }

    #[cfg(feature = "smoke")]
    pub(super) fn shown(&self) -> Vec<(String, u64, bool)> {
        self.list.iter().map(|o| (format!("{}{}", o.name, o.signature), o.calls, self.on(o))).collect()
    }
}

pub(super) fn find(s: &Source, p: &Project, minor: u32, flipped: HashSet<(String, String)>) -> Offers {
    Offers { list: seen::offers(&Seen::load(&s.root), p, |rel| s.text(rel), minor), flipped }
}

pub(super) fn rows(q: &Quality, out: &mut Vec<(Line, Row)>) {
    let offers = &q.typed.offers;
    if offers.list.is_empty() {
        return;
    }
    let title = tr("Annotations from the types runs saw");
    let open = q.open(Report::Typed, title, true);
    out.push((Line { open: Some(open), heading: true, text: title.into(), note: offers.list.len().to_string().into(), ..Default::default() }, Row::Group));
    for (i, o) in offers.list.iter().enumerate().filter(|_| open) {
        let mut note = plural(o.calls as usize, mark("seen in 1 call only"), mark("seen in {n} calls"));
        if let Some(d) = &o.decorator {
            note = format!("{note}  ·  {}", trf("@{name} may read the annotations", &[("name", d)]));
        }
        let text = format!("{}:{}  {}{}", o.file, o.line + 1, o.name, o.signature);
        out.push((Line { depth: 1, checked: Some(offers.on(o)), text: text.into(), note: note.into(), buttons: vec![tr("Preview")], ..Default::default() }, Row::Seen(i)));
    }
}

impl Workspace {
    /// The minor version of the project's Python 3.
    pub(super) fn python_minor(&self, cx: &gpui::App) -> u32 {
        const NEW: u32 = 12;
        self.interpreter(cx).and_then(|i| i.version.split('.').nth(1).and_then(|m| m.parse().ok())).unwrap_or(NEW)
    }

    pub(super) fn seen_controls(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let offers = &self.quality.typed.offers;
        let mut out = vec![ui_kit::button("types-collect", tr("Collect Types from a Run"), true, false).on_click(cx.listener(|this, _, w, cx| this.collect_types(w, cx))).into_any_element()];
        if !offers.list.is_empty() {
            let any = !offers.files().is_empty();
            let add = cx.listener(|this, _, w, cx| this.annotate_seen(None, w, cx));
            out.push(ui_kit::button("types-forget", tr("Forget Types"), true, false).on_click(cx.listener(|this, _, w, cx| this.forget_types(w, cx))).into_any_element());
            out.push(ui_kit::button("types-add", tr("Add Annotations"), any, true).when(any, |b| b.on_click(add)).into_any_element());
        }
        out
    }

    /// Runs the selected configuration, else the current file, and writes down the types.
    pub(in crate::workspace) fn collect_types(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reload_runs(cx);
        let Some(cfg) = self.runs.file.selected_config().cloned().or_else(|| self.context_config(window, cx)) else {
            self.show_toast(tr("Nothing to run: select a configuration, or open a Python file or a test").into(), true, cx);
            return;
        };
        self.collect_types_of(cfg, window, cx);
    }

    pub(in crate::workspace) fn collect_types_of(&mut self, cfg: RunConfig, window: &mut Window, cx: &mut Context<Self>) {
        if !self.require_trust(cx) {
            return;
        }
        if cfg.kind == RunKind::Compound {
            return self.show_toast(trf("'{name}' is a Compound: collect types from its configurations one at a time", &[("name", &cfg.name)]), true, cx);
        }
        if self.remote_blocks(&cfg, tr("Collecting types"), cx) {
            return;
        }
        if self.ssh_for(&cfg, cx).is_some() {
            return self.show_toast(tr("Types are collected with a local interpreter only").into(), true, cx);
        }
        let Some(python) = self.config_python(&cfg, cx) else {
            return self.show_toast(tr("No Python interpreter configured: create a .venv or install Python").into(), true, cx);
        };
        if self.before_launch(&cfg, Then::Types, window, cx) {
            return;
        }
        self.save_all(cx);
        if !self.env_files_ok(&cfg, cx) {
            return;
        }
        let mut cmd = run::build(&self.root, &cfg, &python);
        if let Err(e) = run::seen_types::wrap(&mut cmd, &cfg, &self.root) {
            return self.show_toast(trf("Cannot collect types: {e}", &[("e", &e.to_string())]), true, cx);
        }
        let name = cfg.name.clone();
        self.types_run = Some(Watched { name: name.clone(), first: true });
        self.run_command(cfg, cmd, window, cx);
        self.status = trf("Collecting types from '{name}'", &[("name", &name)]);
    }

    /// A Run tab finished: if its types were collected, they are read.
    pub(in crate::workspace) fn types_finished(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(w) = self.types_run.as_mut().filter(|w| w.name == name) else { return };
        let first = std::mem::take(&mut w.first);
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move {
            let out = run::seen_types::out_file(&root);
            out.is_file().then(|| Seen::collect(&root, &out))
        });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match res {
                    None if !first => return,
                    None => return this.show_toast(tr("The run left no types: it was stopped, or it did not end by itself").into(), true, cx),
                    Some(Err(e)) => return this.show_toast(trf("Cannot read the types of the run: {e}", &[("e", &e)]), true, cx),
                    Some(Ok(added)) if added.functions == 0 => return this.show_toast(tr("The run called no function of the project").into(), true, cx),
                    Some(Ok(added)) => {
                        let mut text = plural(added.functions, mark("Types of 1 function collected"), mark("Types of {n} functions collected"));
                        if added.stopped {
                            text = format!("{text}. {}", tr("The run was long: only its beginning was looked at"));
                        }
                        this.show_toast(text, false, cx);
                    }
                }
                this.bottom = Some(BottomTool::Problems);
                this.open_report(Report::Typed, window, cx);
                this.run_report(Report::Typed, window, cx);
            });
        })
        .detach();
    }

    fn forget_types(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = Seen::forget(&self.root) {
            return self.show_toast(trf("Cannot forget the types: {e}", &[("e", &e.to_string())]), true, cx);
        }
        self.run_report(Report::Typed, window, cx);
    }

    /// Adds the annotations of the chosen functions; `preview`: shows what that does to the
    /// file of one of them.
    pub(super) fn annotate_seen(&mut self, preview: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let offers = &self.quality.typed.offers;
        let mut only = None;
        let files = match preview.map(|i| offers.get(i)) {
            None => offers.files(),
            Some(Some(o)) => {
                // What is previewed is there even when it is not chosen.
                only = Some(o.name.clone());
                vec![o.file.clone()]
            }
            Some(None) => return,
        };
        let chosen: HashMap<String, BTreeSet<String>> = files.iter().map(|f| (f.clone(), offers.chosen(f).into_iter().chain(only.clone()).collect())).collect();
        let goal = if preview.is_some() { Goal::Preview } else { Goal::Write(None) };
        self.annotate_from_runs(chosen, goal, window, cx);
    }

    /// Infer and Add Annotations of a function a run called: from what it saw there. False when
    /// no run did.
    pub(super) fn infer_from_runs(&mut self, rel: &str, name: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(o) = self.quality.typed.offers.list.iter().find(|o| o.file == rel && o.name == name) else { return false };
        let calls = plural(o.calls as usize, mark("Types of '{name}' as seen in 1 call only: check them"), mark("Types of '{name}' as seen in {n} calls")).replace("{name}", name);
        let chosen = HashMap::from([(rel.to_string(), BTreeSet::from([name.to_string()]))]);
        self.annotate_from_runs(chosen, Goal::Write(Some(calls)), window, cx);
        true
    }

    fn annotate_from_runs(&mut self, chosen: HashMap<String, BTreeSet<String>>, goal: Goal, window: &mut Window, cx: &mut Context<Self>) {
        let files = chosen.keys().cloned().collect();
        let (root, minor) = (self.root.clone(), self.python_minor(cx));
        let types = std::sync::OnceLock::new();
        let work = move |rel: &str, text: &str, project: &dyn Fn(&str) -> bool| {
            let types = types.get_or_init(|| Seen::load(&root));
            seen::annotate(types, rel, text, chosen.get(rel)?, minor, project)
        };
        self.rewrite_files(files, Report::Typed, goal, work, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_call_and_a_decorator_are_for_the_user_to_choose() {
        let offer = |name: &str, calls, decorator: Option<&str>| Offer { file: "a.py".into(), name: name.into(), line: 0, col: 4, calls, signature: "(a: int)".into(), decorator: decorator.map(String::from) };
        let mut o = Offers { list: vec![offer("many", 5, None), offer("once", 1, None), offer("view", 9, Some("app.get"))], flipped: HashSet::new() };
        assert_eq!(o.chosen("a.py"), BTreeSet::from(["many".to_string()]));
        o.toggle(1);
        o.toggle(0);
        assert_eq!(o.chosen("a.py"), BTreeSet::from(["once".to_string()]));
        o.toggle(1);
        assert!(o.files().is_empty());
        let mut q = Quality::default();
        q.typed.offers = o;
        let mut out = Vec::new();
        rows(&q, &mut out);
        assert_eq!(out[2].0.note.as_ref(), "seen in 1 call only");
        assert_eq!(out[3].0.note.as_ref(), "seen in 9 calls  ·  @app.get may read the annotations");
    }
}
