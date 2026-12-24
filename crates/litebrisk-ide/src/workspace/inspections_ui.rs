//! The own inspections in the editor, the project check and the commit check: running
//! `syntax::inspections` in the background, the words of their findings and fixes, and what
//! Alt+Enter offers on a finding of any checker: Disable inspection, Suppress for file.
//! Which ones run, and how loud, is chosen in Settings › Editor › Inspections ([`dialog`]).

mod dialog;

use super::django_ui::{lacks_stubs, unknown_fields, UNKNOWN_FIELD};
use super::problems_ui::Intent;
use super::{PopupItem, Target, Workspace};
use crate::editor::{DiagSource, Editor};
use gpui::{Context, Entity, Window};
use i18n::{tr, trf};
use lint::rules::Profile;
use lint::{Diagnostic, Edit, Fix, Pos, Severity};
use quality::inspections::{stdlib, Inspector};
use quality::project::is_test_path;
use scaffold::requirements::Missing;
use scaffold::undeclared::{stamp, Dependencies, Stamp};
use settings::InspectionLevel;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use syntax::inspections::{silenced, Finding, FixKind, Problem};
use syntax::{parse_full, Lang, Tree};

const UNDECLARED: &str = "undeclared-dependency";

#[derive(Default)]
pub struct Inspections {
    /// Made anew when the interpreter or the source folders change.
    checker: Option<Arc<Checker>>,
    dialog: Option<dialog::Dialog>,
}

fn severity(level: InspectionLevel) -> Option<Severity> {
    match level {
        InspectionLevel::Off => None,
        InspectionLevel::Weak => Some(Severity::Weak),
        InspectionLevel::Warning => Some(Severity::Warning),
        InspectionLevel::Error => Some(Severity::Error),
    }
}

/// What the settings say about inspections.
pub(super) fn profile() -> Profile {
    Profile(settings::current().inspections.iter().map(|(code, l)| (code.clone(), severity(*l))).collect())
}

/// Runs the own inspections on files of the project; used from background threads.
pub(super) struct Checker {
    root: PathBuf,
    python: Option<PathBuf>,
    sources: Vec<PathBuf>,
    /// The code of others: nobody's to correct here.
    libraries: Vec<PathBuf>,
    inspector: Inspector,
    dependencies: Mutex<Option<(Stamp, Option<Arc<Dependencies>>)>>,
    /// Django's models, when the project has them and they are as saved.
    models: Mutex<Option<Arc<web::Index>>>,
    /// Django is installed without its stubs, as last seen.
    lacks_stubs: AtomicBool,
}

impl Checker {
    fn new(root: PathBuf, python: Option<PathBuf>, sources: Vec<PathBuf>) -> Checker {
        let mut libraries = python.as_deref().map(run::env::installed::site_packages).unwrap_or_default();
        libraries.extend(python.as_deref().and_then(stdlib));
        let mut roots = vec![root.clone(), root.join("src")];
        roots.extend(sources.iter().chain(&libraries).cloned());
        Checker { inspector: Inspector::new(&root, roots), root, python, sources, libraries, dependencies: Mutex::new(None), models: Mutex::new(None), lacks_stubs: AtomicBool::new(false) }
    }

    /// Whether Django's stubs are missing, and whether that is news. Blocks.
    pub(super) fn look_for_stubs(&self) -> bool {
        let lacks = lacks_stubs(&self.libraries);
        self.lacks_stubs.swap(lacks, Ordering::Relaxed) != lacks
    }

    /// The declared and installed packages, read again only after a change.
    fn dependencies(&self) -> Option<Arc<Dependencies>> {
        let python = self.python.as_deref()?;
        let now = stamp(&self.root, python);
        let mut kept = self.dependencies.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, d)) = kept.as_ref().filter(|(at, _)| *at == now) {
            return d.clone();
        }
        let read = Dependencies::read(&self.root, &self.sources, python).map(Arc::new);
        *kept = Some((now, read.clone()));
        read
    }

    /// The findings in `text`, the text of `file`. Blocks.
    pub(super) fn check(&self, file: &Path, tree: &Tree, text: &str, profile: &Profile) -> Vec<Diagnostic> {
        if self.libraries.iter().any(|d| file.starts_with(d)) {
            return Vec::new();
        }
        let lines = Lines::of(text);
        let mut out: Vec<Diagnostic> = self.inspector.check(file, tree, text).into_iter().map(|f| diagnostic(f, file, &lines)).collect();
        if profile.is_on(UNDECLARED) && !file.extension().is_some_and(|e| e == "pyi") {
            let tests = is_test_path(&file.strip_prefix(&self.root).unwrap_or(file).to_string_lossy().replace('\\', "/"));
            let found = self.dependencies().map(|d| d.check(file, tests, tree, text, index::imports::is_stdlib)).unwrap_or_default();
            for (range, m) in found {
                if silenced(text, UNDECLARED, range.clone()) {
                    continue;
                }
                let start = lines.pos(range.start);
                out.push(Diagnostic {
                    file: file.to_path_buf(),
                    code: UNDECLARED.into(),
                    message: not_listed(&m),
                    severity: Severity::Weak,
                    start,
                    end: lines.pos(range.end),
                    fix: None,
                    noqa_line: Some(start.line),
                });
            }
        }
        let models = self.models.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(idx) = models {
            self.look_for_stubs();
            if profile.is_on(UNKNOWN_FIELD) {
                out.extend(unknown_fields(&idx, file, tree, text, |b| lines.pos(b)));
            }
        }
        profile.apply(out)
    }

    /// The same for the Python files among `files` (relative to the project) as saved.
    pub(super) fn check_files(&self, files: &[String], profile: &Profile, cancel: &AtomicBool) -> Vec<Diagnostic> {
        let of_file = |rel: &str, text: &str| {
            let text = text.replace("\r\n", "\n");
            Some(self.check(&self.root.join(rel), &parse_full(Lang::Python, &text, None)?, &text, profile))
        };
        quality::project::each_python(&self.root, files, &Default::default(), cancel, of_file).unwrap_or_default().into_iter().flatten().collect()
    }
}

fn not_listed(m: &Missing) -> String {
    let file = m.target.file_name().unwrap_or_default().to_string_lossy().into_owned();
    trf("Package '{package}' is imported but not listed in {file}", &[("package", &m.name), ("file", &file)])
}

/// Positions in a text by its byte offsets.
struct Lines<'a> {
    text: &'a str,
    starts: Vec<usize>,
}

impl Lines<'_> {
    fn of(text: &str) -> Lines<'_> {
        Lines { text, starts: std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect() }
    }

    fn pos(&self, byte: usize) -> Pos {
        let line = self.starts.partition_point(|s| *s <= byte) - 1;
        Pos { line, col: self.text[self.starts[line]..byte].chars().count() }
    }
}

fn diagnostic(f: Finding, file: &Path, lines: &Lines) -> Diagnostic {
    let edit = |(range, content): (Range<usize>, String)| Edit { start: lines.pos(range.start), end: lines.pos(range.end), content };
    let code = f.problem.code();
    Diagnostic {
        file: file.to_path_buf(),
        code: code.into(),
        message: message(&f.problem),
        severity: lint::rules::inspection(code).and_then(|i| i.level).unwrap_or(Severity::Warning),
        start: lines.pos(f.range.start),
        end: lines.pos(f.range.end),
        fix: f.fix.map(|(kind, edits)| Fix { message: fix_label(&kind), safe: true, edits: edits.into_iter().map(edit).collect() }),
        noqa_line: Some(f.row),
    }
}

fn message(p: &Problem) -> String {
    let n = |k: &usize| k.to_string();
    match p {
        Problem::NoSelf(name) => trf("The method takes no parameter: '{name}' is missing", &[("name", name)]),
        Problem::NoneResult(call) => trf("'{call}' changes the object and returns None", &[("call", call)]),
        Problem::SuperInit { base, attribute } => trf("'{base}.__init__' is not called, so '{attribute}' is never set", &[("base", base), ("attribute", attribute)]),
        Problem::OutsideInit { attribute, method } => {
            trf("'{attribute}' does not exist until '{method}' is called: '__init__' does not set it", &[("attribute", attribute), ("method", method)])
        }
        Problem::Abstract(methods) => trf("The class cannot be created: {methods} still abstract", &[("methods", &methods.join(", "))]),
        Problem::ExceptOrder { handled, earlier } => trf("Never runs: 'except {earlier}' above already catches {handled}", &[("earlier", earlier), ("handled", handled)]),
        Problem::Unhashable(kind) => trf("A {type} cannot be hashed: this raises TypeError", &[("type", kind)]),
        Problem::LoopVariable(name) => trf("The inner loop overwrites '{name}', which the outer loop reads afterwards", &[("name", name)]),
        Problem::RegexFlag(flag) => trf("'{flag}' is taken for a position in the text: flags belong in re.compile()", &[("flag", flag)]),
        Problem::Fixture(name) => trf("'{name}' is the fixture's function here: only a parameter gets its value", &[("name", name)]),
        Problem::ParametrizeName(name) => trf("The test has no parameter '{name}'", &[("name", name)]),
        Problem::ParametrizeRow { names, values } => trf("{values} values for {names} names", &[("values", &n(values)), ("names", &n(names))]),
        Problem::PatchArguments { patches, parameters } => {
            trf("The patches pass {patches} mocks, but the function takes {parameters}", &[("patches", &n(patches)), ("parameters", &n(parameters))])
        }
    }
}

fn fix_label(kind: &FixKind) -> String {
    match kind {
        FixKind::AddParameter(name) => trf("Add parameter '{name}'", &[("name", name)]),
        FixKind::SplitCall => tr("Put the call on a line of its own").into(),
        FixKind::CallSuper => tr("Call '__init__' of the base class").into(),
        FixKind::Declare(name) => trf("Set '{name}' to None in '__init__'", &[("name", name)]),
        FixKind::MoveUp => tr("Move above the broader 'except'").into(),
        FixKind::Tuple => tr("Convert to a tuple").into(),
        FixKind::FrozenSet => tr("Convert to a frozenset").into(),
    }
}

/// The name of an inspection as shown.
fn title(code: &str) -> String {
    lint::rules::inspection(code).map_or(code.to_string(), |i| tr(i.name).to_string())
}

fn item(label: String, detail: String, intent: Intent) -> PopupItem {
    PopupItem { label, detail, hint: String::new(), target: Target::Intention(Box::new(intent)) }
}

impl Workspace {
    /// The own inspections with the project's present interpreter and source folders.
    pub(super) fn checker(&mut self, cx: &mut Context<Self>) -> Arc<Checker> {
        let python = self.interpreter(cx).map(|i| i.path);
        let sources = project::Structure::load(&self.root).import_roots(&self.root);
        let kept = self.inspections.checker.clone().filter(|c| c.root == self.root && c.python == python && c.sources == sources);
        let c = kept.unwrap_or_else(|| Arc::new(Checker::new(self.root.clone(), python, sources)));
        *c.models.lock().unwrap_or_else(|e| e.into_inner()) = self.web.index.clone().filter(|i| !self.web.stale && !i.django.is_empty());
        self.inspections.checker = Some(c.clone());
        c
    }

    pub(super) fn lacks_django_stubs(&self) -> bool {
        self.inspections.checker.as_ref().is_some_and(|c| c.lacks_stubs.load(Ordering::Relaxed))
    }

    /// The own inspections again in every open file.
    pub(super) fn own_check_all(&mut self, cx: &mut Context<Self>) {
        for ed in self.editors().cloned().collect::<Vec<_>>() {
            let (version, text) = (ed.read(cx).buffer.version(), ed.read(cx).text_string());
            self.own_check(ed, version, &text, cx);
        }
    }

    /// Part of the as-you-type check: the own inspections.
    pub(super) fn own_check(&mut self, ed: Entity<Editor>, version: u64, text: &str, cx: &mut Context<Self>) {
        let e = ed.read(cx);
        if !e.is_python() || e.is_big() {
            return;
        }
        let (Some(file), tree, text) = (e.path.clone(), e.tree_copy(), text.to_string()) else { return };
        let checker = self.checker(cx);
        let task = cx.background_executor().spawn(async move {
            let Some(tree) = tree.or_else(|| parse_full(Lang::Python, &text, None)) else { return Vec::new() };
            checker.check(&file, &tree, &text, &profile())
        });
        cx.spawn(async move |_, cx| {
            let found = task.await;
            let _ = ed.update(cx, |e, cx| {
                if e.set_diagnostics(DiagSource::Own, version, found) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Alt+Enter on own findings: what is more than an edit of the file.
    pub(super) fn inspection_items(&self, probs: &[Diagnostic]) -> Vec<PopupItem> {
        let mut out = Vec::new();
        if probs.iter().any(|d| d.code == "abstract-methods") {
            out.push(item(tr("Implement Methods…").into(), String::new(), Intent::Overrides(true)));
        }
        for m in probs.iter().filter(|d| d.code == UNDECLARED).filter_map(|d| self.undeclared(d)) {
            let file = m.target.file_name().unwrap_or_default().to_string_lossy().into_owned();
            out.push(item(trf("Add '{package}' to {file}", &[("package", &m.name), ("file", &file)]), m.version.clone().unwrap_or_default(), Intent::AddRequirement(m)));
        }
        out
    }

    /// The package a finding is about, by the packages last read.
    fn undeclared(&self, d: &Diagnostic) -> Option<Missing> {
        let kept = self.inspections.checker.as_ref()?.dependencies.lock().unwrap_or_else(|e| e.into_inner());
        let (_, deps) = kept.as_ref()?;
        let rel = d.file.strip_prefix(&self.root).unwrap_or(&d.file).to_string_lossy().replace('\\', "/");
        // A finding has only its words, and those are the user's language.
        let found = deps.as_ref()?.installed(is_test_path(&rel)).find(|m| not_listed(m) == d.message);
        found
    }

    /// The end of the Alt+Enter list: silence one finding, all of the file, or the inspection.
    pub(super) fn silence_items(&self, probs: &[Diagnostic]) -> Vec<PopupItem> {
        let mut out: Vec<PopupItem> = Vec::new();
        for d in probs.iter().filter(|d| d.noqa_line.is_some()) {
            let comment = match d.code.as_str() {
                c if lint::rules::is_own_code(c) => "# litebrisk: ignore",
                c if lint::is_ty_code(c) => "# ty: ignore",
                _ => "# noqa",
            };
            let code = [("code", d.code.as_str())];
            let line = trf("Suppress '{code}' for line", &code);
            if out.iter().any(|i| i.label == line) {
                continue;
            }
            out.push(item(line, comment.into(), Intent::Suppress(d.clone())));
            out.push(item(trf("Suppress '{code}' for file", &code), String::new(), Intent::SuppressInFile(d.code.clone())));
            out.push(item(trf("Disable inspection '{code}'", &code), tr("in all projects").into(), Intent::DisableInspection(d.code.clone())));
        }
        out
    }

    pub(super) fn suppress_in_file(&mut self, ed: &Entity<Editor>, code: &str, cx: &mut Context<Self>) {
        let text = ed.read(cx).text_string();
        ed.update(cx, |e, cx| e.apply_byte_edits(vec![lint::suppressed_in_file(&text, code)], cx));
    }

    pub(super) fn disable_inspection(&mut self, code: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut s = settings::current();
        s.inspections.insert(code.to_string(), InspectionLevel::Off);
        self.set_inspections(s.inspections, window, cx);
        self.status = trf("'{name}' is off: Settings › Editor › Inspections turns it on again", &[("name", &title(code))]);
    }

    /// Saves the levels and checks the open files again.
    fn set_inspections(&mut self, levels: std::collections::BTreeMap<String, InspectionLevel>, window: &mut Window, cx: &mut Context<Self>) {
        let mut s = settings::current();
        if s.inspections == levels {
            return;
        }
        let of_ty = |l: &std::collections::BTreeMap<String, InspectionLevel>| lint::rules::TY_EXTRA.iter().map(|c| l.get(*c) == Some(&InspectionLevel::Off)).collect::<Vec<_>>();
        let restart = of_ty(&s.inspections) != of_ty(&levels);
        s.inspections = levels;
        // The Settings dialog under this one writes its own copy when it closes.
        if let Some(d) = self.settings_dialog.as_mut() {
            d.keep_inspections(&s.inspections);
        }
        self.keep_settings(&s, window);
        // The server is told its rules when it starts.
        if restart {
            self.restart_ty(cx);
        }
        self.relint_all(cx);
        if self.problems_of_project() {
            self.check_project(cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lint::rules::INSPECTIONS;

    #[test]
    fn every_finding_is_an_inspection_with_words() {
        let s = || "x".to_string();
        let all = [
            Problem::NoSelf("self"),
            Problem::NoneResult(s()),
            Problem::SuperInit { base: s(), attribute: s() },
            Problem::OutsideInit { attribute: s(), method: s() },
            Problem::Abstract(vec![s()]),
            Problem::ExceptOrder { handled: s(), earlier: s() },
            Problem::Unhashable("list"),
            Problem::LoopVariable(s()),
            Problem::RegexFlag(s()),
            Problem::Fixture(s()),
            Problem::ParametrizeName(s()),
            Problem::ParametrizeRow { names: 2, values: 3 },
            Problem::PatchArguments { patches: 2, parameters: 1 },
        ];
        for p in &all {
            assert!(lint::rules::is_own_code(p.code()), "{}", p.code());
            assert!(!message(p).contains(['{', '}']), "{}", message(p));
        }
        // And each own inspection is one of them, or one that is not in the syntax crate.
        let own = INSPECTIONS.iter().filter(|i| i.tool == lint::rules::Tool::Own);
        assert!(own.into_iter().all(|i| [UNDECLARED, UNKNOWN_FIELD].contains(&i.code) || all.iter().any(|p| p.code() == i.code)));
    }

    #[test]
    fn positions() {
        let l = Lines::of("жук\n\nab");
        assert_eq!([0, 6, 7, 8, 10].map(|b| l.pos(b)).map(|p| (p.line, p.col)), [(0, 0), (0, 3), (1, 0), (2, 0), (2, 2)]);
    }
}
