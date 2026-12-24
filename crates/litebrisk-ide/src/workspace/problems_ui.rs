//! Inspections: ruff checks of open Python files as you type, the Problems tool window
//! (Alt+6), F2 / Shift+F2 and Alt+Enter quick fixes.

use super::quality_ui::Report;
use super::{BottomTool, PopupItem, PopupKind, Target, Workspace};
use crate::editor::{DiagSource, Editor, EditorEvent};
use crate::theme::ui_px;
use crate::theme::{mono_font, Theme};
use gpui::prelude::*;
use gpui::{div, px, uniform_list, ClickEvent, Context, Entity, EntityId, FocusHandle, Focusable, UniformListScrollHandle, Window};
use i18n::{mark, tr, trf};
use lint::{Diagnostic, Severity};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Pause after the last keystroke before re-checking.
pub(super) const LINT_DELAY: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ProblemsTab {
    File,
    Project,
    /// A report on the whole project (quality_ui.rs).
    Report(Report),
    /// What Locate Duplicates found.
    Duplicates,
    Vulnerable,
}

/// Alt+Enter choices.
#[derive(Clone)]
pub(super) enum Intent {
    /// Edit › Convert Selection: run this on every selection.
    Convert(crate::editor::convert::Conversion),
    /// JSON, YAML, TOML or XML into another of them.
    ConvertFormat(datatree::Format, datatree::Format),
    Fix(Diagnostic),
    FixAllOfCode(String),
    FixAll,
    Suppress(Diagnostic),
    /// Ctrl+J: insert this live template.
    Template(&'static str),
    /// Ctrl+Alt+T: surround with `SURROUNDERS[i]`.
    Surround(usize),
    /// Generate / Override: insert this member into the class at the caret.
    Member(String),
    /// Generate: schemas, routes and tests for the model at the caret.
    CreateEntity,
    /// Generate: open Override Methods (`false`) or Implement Methods (`true`).
    Overrides(bool),
    /// Ctrl+Shift+Delete: unwrap or remove the enclosing statement.
    Unwrap(syntax::Unwrap),
    /// Ctrl+Alt+C: extract the selection into a module constant; `true`: every occurrence.
    ExtractConstant(bool),
    /// Extract Variable / Constant: this expression (chars), then extract (`true`: constant).
    PickExpression(std::ops::Range<usize>, bool),
    /// Byte-range edits of the active editor's text (Inline), one undo step.
    Edits(Vec<(std::ops::Range<usize>, String)>),
    /// Show Value Beside the Line, in this editor.
    ShowValue(Entity<Editor>),
    /// Show Chain Steps.
    ShowChain(Entity<Editor>),
    /// Live results in a file that is not a scratch: the answer to the question.
    LiveResults(bool),
    /// The Rename popup's Preview with this new name.
    RenamePreview(String),
    /// The Rename popup's "Search in comments and strings" (the name typed so far).
    RenameText(String),
    /// Rename of an override: with what it overrides (`true`), or only here.
    AnswerRename(bool),
    /// Ctrl+Alt+V: extract the selection into a variable; `true`: every occurrence.
    ExtractVariable(bool),
    /// `true`: with the same code elsewhere in the file.
    ExtractMethod(bool),
    /// Bring the calls after a signature that was edited by hand.
    UpdateCalls,
    /// A language server quick fix (ty: import a name, qualify it): title and edits.
    Lsp(String, Vec<lsp::FileEdits>),
    /// Notes about newer versions of dependencies, from now on.
    ShowVersions,
    /// What a newer version of a package breaks in this project.
    WhatChanges(super::quality_ui::update::Wanted),
    /// Biome's safe fixes for the whole file.
    BiomeFixAll,
    /// Go to Test's Create New Test…: for the function or class at the caret.
    CreateTest,
    /// A typo's Save to dictionary (the word, lowercased).
    SaveWord(String),
    /// Show these usages in the Find window under this title.
    ShowUsages(String, Vec<super::refactor_ui::Usage>),
    /// Change Signature with this parameter list.
    ChangeSignature(String),
    /// Change Signature of an override: with what it overrides (`true`), or only here.
    AnswerSignature(bool),
    /// Move the function or class to this module (a project path).
    MoveTo(String),
    /// A class refactoring with the popup's text and, for Pull Members Up, the base's index.
    ClassRefactor(super::class_refactor_ui::ClassOp, String, usize),
    /// Run the query of the Python string at the caret.
    RunSql,
    /// Create Patch to this file (in the project); empty: to the clipboard.
    SavePatch(String),
    /// Apply Patch from this file, or the clipboard.
    ApplyPatchFrom(Option<String>),
    /// Introduce Parameter (`false`) or Field (`true`) for this expression (chars).
    PickIntroduce(std::ops::Range<usize>, bool),
    CheckRegex,
    /// Install these packages (requirement specs) into the project interpreter.
    Install(Vec<String>),
    /// Run Tests for Changes…: a row of its list.
    Tests(super::test_choice_ui::Pick),
    /// Inspect Code at one of its reports.
    Report(Report),
    /// Compare the speed of the two selections or functions.
    CompareSpeed,
    /// Keep the selected code in the strip above the editor.
    PinFragment,
    /// Explain the dense code at the caret.
    ExplainCode,
    /// The arguments of the script as a form.
    ScriptForm,
    /// Write or update the documentation string of what is named at this byte.
    Docstring(usize),
    /// Whether schemas may be loaded from this site.
    SchemaHost(String, bool),
    Vulnerable(super::vulns_ui::VulnAction),
    /// Make an Enum of the values at this byte.
    MakeEnum(usize),
    /// Declare an imported package.
    AddRequirement(scaffold::requirements::Missing),
    /// Silence this code in the whole file.
    SuppressInFile(String),
    /// Turn an inspection off in the settings.
    DisableInspection(String),
}

/// ty's action titles reworded: "import collections.defaultdict" ->
/// "Import 'collections.defaultdict'".
fn lsp_title(t: &str) -> String {
    if let Some(rest) = t.strip_prefix("import ") {
        return trf("Import '{name}'", &[("name", rest)]);
    }
    if let Some(rest) = t.strip_prefix("qualify ") {
        return trf("Qualify as '{name}'", &[("name", rest)]);
    }
    let mut c = t.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// The return type in ty's hover of a function: `def f(a) -> list[int]` → `list[int]`.
pub(super) fn return_type(hover: &str) -> Option<String> {
    let code = hover.split("```").find(|b| b.contains("def "))?;
    let sig = &code[code.find("def ")?..];
    let t = sig[sig.rfind("->")? + 2..].trim().trim_end_matches(':').trim();
    (!t.is_empty() && !t.contains('\n')).then(|| t.to_string())
}

/// Type Info: the type in ty's hover of a name: `def f(a: int) -> str` → `(a: int) -> str`,
/// `class C` → `type[C]`, a variable → its type.
pub(super) fn type_of_hover(hover: &str) -> Option<String> {
    let code = hover.split("```").nth(1)?;
    // The fence's language (`python`, `typescript`) on its first line.
    let code = match code.split_once('\n') {
        Some((lang, rest)) if lang.chars().all(|c| c.is_ascii_alphanumeric()) => rest,
        _ => code,
    }
    .trim();
    let one = code.split_whitespace().collect::<Vec<_>>().join(" ").replace("( ", "(").replace(", )", ")").replace(" )", ")");
    // TypeScript: `const u: User`, `let n: number`, `(parameter) x: string`.
    let one =
        ["const ", "let ", "var ", "(parameter) ", "(property) ", "(local var) "].iter().find_map(|k| one.strip_prefix(k)).map_or(one.clone(), str::to_string);
    if let Some(rest) = one.strip_prefix("def ").or_else(|| one.strip_prefix("async def ")) {
        return Some(rest[rest.find('(')?..].to_string());
    }
    if let Some(rest) = one.strip_prefix("class ") {
        let name = rest.split(['(', ':']).next()?.trim();
        return Some(format!("type[{name}]"));
    }
    let t = match one.split_once(": ") {
        Some((name, t)) if name.chars().all(|c| c.is_alphanumeric() || c == '_') => t,
        _ => &one,
    };
    (!t.is_empty()).then(|| t.to_string())
}

/// The type a hint would write: ty's inlay hint after a variable, or the return type in its
/// hover of a function. None when ty does not know it.
pub(super) fn hint_type(ty: &lsp::Ty, path: &std::path::Path, target: &syntax::HintTarget, e: &Editor) -> futures::future::BoxFuture<'static, Option<String>> {
    use futures::FutureExt;
    use syntax::Returned;
    // ty also writes types Python has no syntax for: `(x: int) -> str`, `<class 'A'>`.
    let valid = |t: &str| syntax::parse_full(syntax::Lang::Python, &format!("x: {t}\n"), None).is_some_and(|tree| !tree.root_node().has_error());
    let known = move |t: String| Some(t).filter(|t| !t.is_empty() && !t.contains("Unknown") && !t.contains("@Todo") && valid(t));
    match target {
        syntax::HintTarget::Variable { insert, .. } => {
            let p = e.byte_pos(*insert);
            ty.inlay_hints(path, p.line..p.line + 1)
                .map(move |r| r.ok()?.into_iter().find(|i| !i.parameter && i.pos == p).and_then(|i| known(i.label.trim_start_matches(':').trim().to_string())))
                .boxed()
        }
        syntax::HintTarget::Return { at, returns, .. } => {
            // ty's inferred return type, else the union of what the `return`s give.
            let sig = ty.hover(path, e.byte_pos(*at));
            let asks: Vec<_> = returns
                .iter()
                .map(|r| match r {
                    Returned::Ask(_, b) => {
                        // `return Name(…)`: the hover is of the class, the value is one of it.
                        let rope = e.buffer.rope();
                        let called = rope.get_byte_slice(b + 1..).is_some_and(|s| s.chars().find(|c| *c != ' ') == Some('('));
                        Some((called, ty.hover(path, e.byte_pos(*b))))
                    }
                    _ => None,
                })
                .collect();
            let returns = returns.clone();
            async move {
                if let Some(t) = sig.await.ok().flatten().and_then(|h| return_type(&h)).filter(|t| !t.contains("Unknown")) {
                    return known(t);
                }
                let mut types: Vec<String> = Vec::new();
                for (r, ask) in returns.iter().zip(asks) {
                    let t = match r {
                        Returned::Known(t) => t.clone(),
                        Returned::Ask(..) => {
                            let (called, hover) = ask?;
                            let hover = hover.await.ok()??;
                            match class_name(&hover) {
                                Some(name) if called => name,
                                Some(_) => return None,
                                None => value_type(&hover)?,
                            }
                        }
                        Returned::Unknown => return None,
                    };
                    if !types.contains(&t) {
                        types.push(t);
                    }
                }
                // Optional types as `X | None`.
                types.sort_by_key(|t| t == "None");
                known(types.join(" | "))
            }
            .boxed()
        }
    }
}

/// The class ty's hover is of: `class str(object: object = "")`, `class list[_T]`.
fn class_name(hover: &str) -> Option<String> {
    let code = hover.split("```").nth(1)?.trim_start_matches("python").trim();
    let name = code.strip_prefix("class ")?.split(|c: char| !(c.is_alphanumeric() || c == '_')).next()?;
    Some(name.to_string()).filter(|n| !n.is_empty())
}

/// The type in ty's hover of a value: a variable's type, or a called function's return type.
pub(super) fn value_type(hover: &str) -> Option<String> {
    let code = hover.split("```").nth(1)?.trim_start_matches("python").trim();
    if code.contains("def ") {
        return return_type(hover);
    }
    let line = code.lines().next()?.trim();
    let t = match line.split_once(": ") {
        Some((name, t)) if name.chars().all(|c| c.is_alphanumeric() || c == '_') => t,
        _ => line,
    };
    (!t.is_empty() && !t.contains("Unknown")).then(|| t.to_string())
}

pub(super) struct Problems {
    pub tab: ProblemsTab,
    /// The tabs do not all fit on a small screen.
    tabs: gpui::ScrollHandle,
    /// The tab the strip was last scrolled to, and how wide the window and the strip were.
    tab_seen: std::cell::Cell<Option<(ProblemsTab, gpui::Pixels, gpui::Pixels)>>,
    pub focus: FocusHandle,
    pub selected: usize,
    pub scroll: UniformListScrollHandle,
    /// Last whole-project check; `None` until the Project tab is first opened. Set through
    /// `set_project`, which also groups it into `project_rows`.
    pub project: Option<Result<Vec<Diagnostic>, String>>,
    /// The Project tab's rows (file headers and problems, as indices into `project`), built
    /// once per check instead of on every frame and every key.
    project_rows: std::rc::Rc<Vec<Row>>,
    pub project_running: bool,
    /// What the Project tab checks: a folder or file chosen for Inspect Code, else the whole
    /// project.
    pub scope: Option<PathBuf>,
    /// Why ruff could not run (not installed, bad config).
    pub error: Option<String>,
    /// Per editor, the latest check `schedule_lint` started; answers of older ones are dropped.
    lint_gen: HashMap<EntityId, u64>,
    pub(super) intents: Vec<PopupItem>,
    /// Popup title when the list is not Alt+Enter's (Surround With, Insert Live Template).
    pub(super) intents_title: Option<&'static str>,
    /// Actions on Save found no ruff and said so (once per window).
    save_actions_warned: bool,
    /// Project tab: files whose problems are folded under their header.
    folded: HashSet<PathBuf>,
}

/// Tabs before those of the reports.
const FIXED_TABS: usize = 3;

impl Problems {
    /// The latest check started for the editor `id` (see `schedule_lint`).
    pub(super) fn lint_gen(&self, id: EntityId) -> Option<u64> {
        self.lint_gen.get(&id).copied()
    }

    pub fn new(cx: &mut gpui::App) -> Self {
        Problems {
            tab: ProblemsTab::File,
            tabs: gpui::ScrollHandle::new(),
            tab_seen: Default::default(),
            focus: cx.focus_handle(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            project: None,
            project_rows: Default::default(),
            project_running: false,
            scope: None,
            error: None,
            lint_gen: HashMap::new(),
            intents: Vec::new(),
            intents_title: None,
            save_actions_warned: false,
            folded: HashSet::new(),
        }
    }

    pub fn set_project(&mut self, res: Option<Result<Vec<Diagnostic>, String>>) {
        self.project = res;
        self.rebuild_project_rows();
    }

    pub(super) fn rebuild_project_rows(&mut self) {
        let mut rows = Vec::new();
        let weak = settings::weak_problems();
        if let Some(Ok(all)) = &self.project {
            let mut i = 0;
            while i < all.len() {
                let n = all[i..].iter().take_while(|d| d.file == all[i].file).count();
                let mut count = Count::of(&all[i..i + n]);
                if !weak {
                    count.weak = 0;
                }
                if count != Count::default() {
                    rows.push(Row::File(i, count));
                    if !self.folded.contains(&all[i].file) {
                        rows.extend((i..i + n).filter(|&k| weak || all[k].severity != Severity::Weak).map(Row::Problem));
                    }
                }
                i += n;
            }
        }
        self.project_rows = std::rc::Rc::new(rows);
    }

    /// Fold or unfold the file of the Project tab's row `i` (a header or one of its
    /// problems); the selection moves to the header.
    fn toggle_fold(&mut self, i: usize) {
        let Some(Ok(all)) = &self.project else { return };
        let first = match self.project_rows.get(i) {
            Some(Row::File(first, _)) => *first,
            Some(Row::Problem(di)) => *di,
            None => return,
        };
        let Some(file) = all.get(first).map(|d| d.file.clone()) else { return };
        if !self.folded.remove(&file) {
            self.folded.insert(file.clone());
        }
        self.rebuild_project_rows();
        let Some(Ok(all)) = &self.project else { return };
        self.selected = self.project_rows.iter().position(|r| matches!(r, Row::File(f, _) if all[*f].file == file)).unwrap_or(0);
    }

    /// Whether the Project tab's header row for `file` is folded.
    fn is_folded(&self, file: &std::path::Path) -> bool {
        self.folded.contains(file)
    }
}

/// How many problems a file has, and how many weak warnings are listed besides them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Count {
    problems: usize,
    weak: usize,
}

impl Count {
    fn of(diags: &[Diagnostic]) -> Count {
        let weak = diags.iter().filter(|d| d.severity == Severity::Weak).count();
        Count { problems: diags.len() - weak, weak }
    }

    /// "3 problems", "1 problem, 2 weak warnings".
    fn label(self) -> String {
        let n = |k: usize, one: &str, many: &str| if k == 1 { tr(one).to_string() } else { trf(many, &[("n", &k.to_string())]) };
        let mut parts = Vec::new();
        if self.problems > 0 {
            parts.push(n(self.problems, mark("1 problem"), mark("{n} problems")));
        }
        if self.weak > 0 {
            parts.push(n(self.weak, mark("1 weak warning"), mark("{n} weak warnings")));
        }
        parts.join(", ")
    }
}

/// A row of the Problems list, by index into the tab's diagnostics (the active editor's, or
/// the project check's): a file header (its first problem, problem count), or a problem.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    File(usize, Count),
    Problem(usize),
}

fn icon(s: Severity) -> (&'static str, gpui::Hsla) {
    match s {
        Severity::Error => ("✗", Theme::error()),
        Severity::Warning => ("⚠", Theme::hues().amber),
        Severity::Weak => ("⚠", Theme::text_muted()),
        Severity::Unused => ("⚠", Theme::text_muted()),
        Severity::Typo => ("✎", Theme::typo()),
    }
}

/// Whether the top module `top` lies in the project.
pub(super) fn is_first_party(root: &Path, top: &str) -> bool {
    [root.to_path_buf(), root.join("src")].iter().any(|d| d.join(top).is_dir() || d.join(format!("{top}.py")).is_file())
}

impl Workspace {
    /// ruff next to the project interpreter, else next to any other Python found, else on PATH.
    /// The ruff to run. The lookup stats a few files per known interpreter and every `PATH`
    /// entry, and lint asks for it on each pause in typing, so the answer is kept for a few
    /// seconds per set of interpreters (a `pip install ruff` is still picked up soon).
    pub(super) fn ruff(&self, cx: &gpui::App) -> Option<PathBuf> {
        type Key = (PathBuf, Option<PathBuf>, usize, Option<usize>);
        thread_local! {
            static CACHE: std::cell::RefCell<Option<(Key, std::time::Instant, Option<PathBuf>)>> = const { std::cell::RefCell::new(None) };
        }
        const KEEP: Duration = Duration::from_secs(10);
        let project = self.interpreter(cx).map(|i| i.path);
        let key: Key = (self.root.clone(), project.clone(), self.env.read(cx).venvs.len(), self.env.read(cx).all.as_ref().map(Vec::len));
        if let Some(hit) = CACHE.with_borrow(|c| c.as_ref().filter(|(k, at, _)| *k == key && at.elapsed() < KEEP).map(|(_, _, r)| r.clone())) {
            return hit;
        }
        let others = self.env.read(cx).venvs.iter().chain(self.env.read(cx).all.iter().flatten()).map(|i| i.path.clone());
        let found = project.into_iter().chain(others).find_map(|p| lint::find_ruff(Some(&p))).or_else(|| lint::find_ruff(None));
        CACHE.set(Some((key, std::time::Instant::now(), found.clone())));
        found
    }

    /// Interpreter discovery finished: check again files that waited for ruff.
    pub(super) fn relint_all(&mut self, cx: &mut Context<Self>) {
        let eds: Vec<_> = self.editors().cloned().collect();
        for ed in eds {
            ed.update(cx, |e, _| e.lint_sent = u64::MAX);
            self.schedule_lint(ed, Duration::ZERO, cx);
        }
        self.check_notebooks(cx);
    }

    /// Watch a newly opened editor: check it now and again after each pause in typing.
    pub(super) fn watch_editor(&mut self, ed: &Entity<Editor>, window: &mut Window, cx: &mut Context<Self>) {
        self.push_test_results(ed, cx);
        self.push_test_failures(ed, cx);
        self.push_coverage(ed, cx);
        self.push_profile_hints(ed, cx);
        self.push_sql_hints(ed, cx);
        self.push_route_lines(ed, cx);
        self.offer_live(ed, cx);
        cx.observe(ed, |this: &mut Self, ed, cx| {
            let v = ed.read(cx).buffer.version();
            let checked = ed.read(cx).is_python()
                || ed.read(cx).path.as_deref().is_some_and(|p| {
                    super::ts_ui::is_ts_path(p)
                        || this.biome_wanted(p)
                        || this.web_lsp_wanted(p)
                        || super::spell_ui::spell_wanted(p)
                        || super::env_usages_ui::env_wanted(p)
                        || run::env::versions::has_dependencies(p)
                        || super::config_ui::is_config_file(p)
                });
            if ed.read(cx).lint_sent != v && checked {
                this.schedule_lint(ed.clone(), LINT_DELAY, cx);
            }
            this.live_edited(&ed, cx);
            this.structure_follow_caret(&ed, cx);
            this.track_place(&ed, cx);
        })
        .detach();
        cx.subscribe_in(ed, window, |this: &mut Self, ed, ev: &EditorEvent, window, cx| match ev {
            EditorEvent::ShowProblems => {
                this.problems.tab = ProblemsTab::File;
                this.bottom = Some(BottomTool::Problems);
                window.focus(&this.problems.focus.clone());
                cx.notify();
            }
            EditorEvent::SaveAsAdministrator => this.save_as_administrator(ed.clone(), cx),
            EditorEvent::ChooseEncoding => this.open_encoding(window, cx),
            EditorEvent::ShowContextActions => this.show_intentions(window, cx),
            EditorEvent::ContextMenu(at) => this.open_editor_menu(ed.clone(), *at, cx),
            EditorEvent::BreakpointsChanged => this.breakpoints_changed(ed.clone(), cx),
            EditorEvent::EditBreakpoint(line) => this.edit_breakpoint(ed.clone(), *line, cx),
            EditorEvent::SetNextStatement(line) => this.set_next_statement(ed.clone(), *line, cx),
            EditorEvent::TableMenu(handle, at) => this.open_table_menu(ed.clone(), *handle, *at, cx),
            EditorEvent::GutterMenu(at) => this.open_gutter_menu(ed.clone(), *at, cx),
            EditorEvent::RunMark(line, at) => this.run_mark_menu(ed.clone(), *line, *at, window, cx),
            EditorEvent::ShowCommit(hash) => this.show_annotation_commit(ed.clone(), hash.clone(), window, cx),
            EditorEvent::ShowRequest(row, id) => this.show_request(*row, *id, cx),
            EditorEvent::ShowVcsDiff => {
                if let Some(c) = this.editor_file_change(ed, cx) {
                    this.show_change_diff(&c, window, cx);
                }
            }
            EditorEvent::Vim => this.vim_events(window, cx),
            EditorEvent::UsagesWanted => this.code_vision_wanted(ed.clone(), cx),
            EditorEvent::RerunTest(id) => this.rerun_failed_test(id, window, cx),
            EditorEvent::BlameWanted => this.line_blame_wanted(ed.clone(), cx),
            EditorEvent::PickColor(colors, at) => this.pick_color(ed.clone(), colors, *at, window, cx),
            EditorEvent::SignatureEdited => this.signature_edited(ed.clone(), cx),
            EditorEvent::UpdateCalls => this.update_calls(ed, window, cx),
            EditorEvent::DocstringOpened => this.docstring_opened(ed.clone(), cx),
            EditorEvent::ShowUsagesAtCaret => this.dispatch(keymap::Action::FindUsages, window, cx),
            ev => this.lsp_editor_event(ed.clone(), ev, window, cx),
        })
        .detach();
        self.schedule_lint(ed.clone(), Duration::ZERO, cx);
    }

    pub(super) fn schedule_lint(&mut self, ed: Entity<Editor>, delay: Duration, cx: &mut Context<Self>) {
        if self.light {
            return;
        }
        // Forget closed editors so the map does not grow with every tab ever opened.
        let open: std::collections::HashSet<_> = self.editors().map(|e| e.entity_id()).collect();
        self.problems.lint_gen.retain(|id, _| open.contains(id) || *id == ed.entity_id());
        let gen = self.problems.lint_gen.entry(ed.entity_id()).or_default();
        *gen += 1;
        let my = *gen;
        let delay = super::power_ui::lint_delay(delay);
        let root = self.root.clone();
        let ruff = self.ruff(cx);
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                bg.timer(delay).await;
            }
            // Superseded by a newer keystroke?
            let Ok(Some((version, text, path))) = this.update(cx, |this, cx| {
                if this.problems.lint_gen.get(&ed.entity_id()) != Some(&my) {
                    return None;
                }
                let path = ed.read(cx).path.clone()?;
                let (v, t) = ed.update(cx, |e, _| e.take_lint_request())?;
                this.spell_check(ed.clone(), v, &t, cx);
                this.complexity_check(ed.clone(), v, cx);
                this.requirements_check(ed.clone(), v, &t, cx);
                this.versions_check(ed.clone(), v, &t, cx);
                this.env_check(ed.clone(), v, &t, cx);
                this.docstring_check(ed.clone(), v, &t, cx);
                this.own_check(ed.clone(), v, &t, cx);
                this.config_check(ed.clone(), v, &t, cx);
                this.vulns_check(ed.clone(), v, &t, cx);
                if ed.read(cx).is_python() || super::ts_ui::is_ts_path(&path) {
                    this.ty_check(ed.clone(), path.clone(), v, &t, cx);
                }
                if this.web_lsp_wanted(&path) {
                    this.web_lsp_check(ed.clone(), path.clone(), v, &t, cx);
                }
                if this.biome_wanted(&path) {
                    this.biome_check(ed.clone(), path.clone(), v, &t, cx);
                } else {
                    // Biome turned off in Settings: its old problems go.
                    ed.update(cx, |e, _| e.set_diagnostics(DiagSource::Biome, v, Vec::new()));
                }
                // ruff is for Python only.
                if !ed.read(cx).is_python() {
                    return None;
                }
                Some((v, t, path))
            }) else {
                return;
            };
            let Some(ruff) = ruff else {
                let _ = this.update(cx, |this, cx| {
                    // Still looking for interpreters: discovery re-checks when it is done.
                    if this.env.read(cx).all.is_none() {
                        ed.update(cx, |e, _| e.lint_sent = u64::MAX);
                        return;
                    }
                    this.problems.error = Some(tr("ruff not found: install it in the project interpreter (pip install ruff)").into());
                    cx.notify();
                });
                return;
            };
            let profile = super::inspections_ui::profile();
            let res = bg.spawn(async move { lint::check_text(&ruff, &root, &path, &text, &profile) }).await;
            let _ = this.update(cx, |this, cx| {
                // A later check of the same text (a config changed meanwhile) may have
                // finished first: an older answer must not replace it.
                if this.problems.lint_gen.get(&ed.entity_id()) != Some(&my) {
                    return;
                }
                match res {
                    Ok(diags) => {
                        this.problems.error = None;
                        ed.update(cx, |e, cx| {
                            if e.set_diagnostics(DiagSource::Ruff, version, diags) {
                                cx.notify();
                            }
                        });
                    }
                    Err(e) => this.problems.error = Some(format!("ruff: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Re-check the project (or the Inspect Code scope) in the background for the Project
    /// tab: ruff's inspections and ty's type checks, both one-shot processes run side by side.
    pub(super) fn check_project(&mut self, cx: &mut Context<Self>) {
        if self.problems.project_running {
            return;
        }
        let ruff = self.ruff(cx);
        let ty = self.ty_tool(cx);
        if ruff.is_none() && ty.is_none() {
            if self.env.read(cx).all.is_none() {
                self.problems.set_project(None);
                return;
            }
            self.problems.set_project(Some(Err(tr("ruff not found: install it in the project interpreter (pip install ruff)").into())));
            return;
        }
        self.problems.project_running = true;
        let root = self.root.clone();
        let scope = self.problems.scope.clone().unwrap_or_else(|| PathBuf::from("."));
        let marks = project::Structure::load(&root);
        let (mut extra, exclude) = (marks.import_roots(&root), marks.excluded.clone());
        // An SSH interpreter: the host's packages as last copied for code insight.
        let (python, ty_args) = match self.env.read(cx).ssh() {
            Some(r) => {
                extra.extend(run::ssh_libs::cached(&r));
                let v: Vec<&str> = r.version.split('.').take(2).collect();
                let mut a = vec!["--python-platform".to_string(), "linux".into()];
                if v.len() == 2 {
                    a.extend(["--python-version".to_string(), v.join(".")]);
                }
                (None, a)
            }
            None => (self.interpreter(cx).map(|i| i.path), Vec::new()),
        };
        let bg = cx.background_executor().clone();
        let profile = std::sync::Arc::new(super::inspections_ui::profile());
        let checker = self.checker(cx);
        let django = self.django_without_stubs();
        let task = cx.background_executor().spawn(async move {
            let own = {
                let (root, scope, profile, excluded) = (root.clone(), scope.clone(), profile.clone(), exclude.clone());
                bg.spawn(async move {
                    let mut files = project::FileList::scan(&root).files;
                    let inside = |rel: &str, dir: &str| rel == dir || rel.strip_prefix(dir).is_some_and(|r| r.starts_with('/'));
                    files.retain(|f| root.join(f).starts_with(root.join(&scope)) && !excluded.iter().any(|d| inside(f, d)));
                    checker.check_files(&files, &profile, &Default::default())
                })
            };
            let types = ty.map(|ty| {
                let (root, scope, profile) = (root.clone(), scope.clone(), profile.clone());
                bg.spawn(async move {
                    let options = lint::rules::TyOptions::of(&ty, &root, &profile);
                    let mut args = options.args();
                    args.extend(ty_args);
                    lint::check_types_project(&ty, &root, &scope, python.as_deref(), &extra, &exclude, &args).map(|found| {
                        let found = options.shown_in_files(found, settings::type_ignores());
                        profile.apply(match django {
                            Some(idx) => super::django_ui::without_stubs(found, &idx),
                            None => found,
                        })
                    })
                })
            });
            let lint = ruff.map(|ruff| lint::check_project(&ruff, &root, &scope, &profile));
            let types = match types {
                Some(t) => Some(t.await),
                None => None,
            };
            let own = own.await;
            let mut all = match (lint, types) {
                (Some(Err(e)), _) | (None, Some(Err(e))) => return Err(e),
                (Some(Ok(l)), Some(Ok(t))) => lint::merge_project(l, t),
                // ty failing alone leaves ruff's results.
                (Some(Ok(l)), _) => l,
                (None, Some(Ok(t))) => lint::merge_project(Vec::new(), t),
                (None, None) => Vec::new(),
            };
            all.extend(own);
            all.sort_by(|a, b| (&a.file, a.start, a.severity).cmp(&(&b.file, b.start, b.severity)));
            Ok(all)
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                this.problems.project_running = false;
                this.problems.set_project(Some(res));
                cx.notify();
            });
        })
        .detach();
    }

    /// Inspect Code: the folder or file selected in the focused Project tree, else the whole
    /// project, checked into the Problems window's Project tab.
    pub(super) fn inspect_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let scope = if self.tree_focus.is_focused(window) { self.selected_path().map(|(_, p, _)| p) } else { None };
        self.inspect_code_in(scope, window, cx);
    }

    /// Inspect Code over `scope` (a folder or file; `None` or the root is the whole project).
    pub(super) fn inspect_code_in(&mut self, scope: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let scope = scope.filter(|p| *p != self.root);
        if self.problems.project_running {
            self.status = tr("Inspect Code: a check is already running").into();
            cx.notify();
            return;
        }
        self.problems.scope = scope;
        self.problems.selected = 0;
        self.problems.set_project(None);
        self.problems.tab = ProblemsTab::Project;
        self.bottom = Some(BottomTool::Problems);
        window.focus(&self.problems.focus.clone());
        self.check_project(cx);
        cx.notify();
    }

    pub(super) fn problems_focused(&self, window: &Window) -> bool {
        self.problems.focus.is_focused(window)
    }

    /// Alt+6: show and focus; hide when it already has focus.
    pub(super) fn toggle_problems(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bottom == Some(BottomTool::Problems) && self.problems_focused(window) {
            self.bottom = None;
            self.focus_editor(window, cx);
            return;
        }
        self.bottom = Some(BottomTool::Problems);
        window.focus(&self.problems.focus.clone());
        if self.problems.tab == ProblemsTab::Project && self.problems.project.is_none() {
            self.check_project(cx);
        }
    }

    /// The Project tab has been filled.
    pub(super) fn problems_of_project(&self) -> bool {
        self.problems.project.is_some()
    }

    fn file_count(&self, cx: &gpui::App) -> Count {
        self.active_editor().map_or(Count::default(), |e| Count::of(&e.read(cx).diagnostics))
    }

    /// Shows or hides weak warnings in the lists.
    fn toggle_weak_problems(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut s = settings::current();
        s.weak_problems = !s.weak_problems;
        self.keep_settings(&s, window);
        self.problems.rebuild_project_rows();
        self.problems.selected = 0;
        cx.notify();
    }

    /// The current tab's rows: indices only, nothing cloned.
    fn rows(&self, cx: &gpui::App) -> std::rc::Rc<Vec<Row>> {
        match self.problems.tab {
            ProblemsTab::File => {
                let weak = settings::weak_problems();
                let shown = |d: &Diagnostic| weak || d.severity != Severity::Weak;
                let found = self.active_editor().map(|e| &e.read(cx).diagnostics[..]).unwrap_or_default();
                std::rc::Rc::new((0..found.len()).filter(|&i| shown(&found[i])).map(Row::Problem).collect())
            }
            ProblemsTab::Project => self.problems.project_rows.clone(),
            // Its rows are the report list's.
            ProblemsTab::Report(_) => Default::default(),
            ProblemsTab::Duplicates => Default::default(),
            // Drawn by vulns_ui.
            ProblemsTab::Vulnerable => Default::default(),
        }
    }

    /// The diagnostic a row's index points at, in the current tab.
    fn problem_at(&self, i: usize, cx: &gpui::App) -> Option<Diagnostic> {
        match self.problems.tab {
            ProblemsTab::File => self.active_editor().and_then(|e| e.read(cx).diagnostics.get(i).cloned()),
            ProblemsTab::Project => match &self.problems.project {
                Some(Ok(all)) => all.get(i).cloned(),
                _ => None,
            },
            ProblemsTab::Report(_) => None,
            ProblemsTab::Duplicates => None,
            ProblemsTab::Vulnerable => None,
        }
    }

    /// Open a problem's file with the caret on it.
    pub(super) fn open_problem(&mut self, d: &Diagnostic, window: &mut Window, cx: &mut Context<Self>) {
        let same = self.active_editor().is_some_and(|e| e.read(cx).path.as_deref() == Some(d.file.as_path()));
        if !same {
            self.open_file(&d.file.clone(), window, cx);
        }
        if let Some(ed) = self.active_editor().cloned() {
            ed.update(cx, |e, cx| e.select_on_line(d.start.line, d.start.col..d.start.col, cx));
            let f = ed.read(cx).focus_handle(cx);
            window.focus(&f);
        }
    }

    pub(super) fn problems_key(&mut self, k: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if matches!(self.problems.tab, ProblemsTab::Report(_)) {
            return self.report_key(k, cx);
        }
        if self.problems.tab == ProblemsTab::Duplicates {
            return self.duplicates_key(&k.key, cx);
        }
        if self.problems.tab == ProblemsTab::Vulnerable {
            return self.vulns_key(&k.key, window, cx);
        }
        let rows = self.rows(cx);
        let n = rows.len();
        match k.key.as_str() {
            "up" => self.problems.selected = self.problems.selected.saturating_sub(1),
            "down" => self.problems.selected = (self.problems.selected + 1).min(n.saturating_sub(1)),
            "home" => self.problems.selected = 0,
            "end" => self.problems.selected = n.saturating_sub(1),
            "enter" | "f4" => {
                match rows.get(self.problems.selected) {
                    Some(&Row::Problem(di)) => {
                        if let Some(d) = self.problem_at(di, cx) {
                            self.open_problem(&d, window, cx);
                        }
                    }
                    Some(Row::File(..)) => self.problems.toggle_fold(self.problems.selected),
                    None => {}
                }
                cx.notify();
                return true;
            }

            // A header folds with Left and unfolds with Right; Left on a problem folds its file.
            "left" | "right" if self.problems.tab == ProblemsTab::Project => {
                let folded = match rows.get(self.problems.selected) {
                    Some(&Row::File(first, _)) => self.problem_at(first, cx).is_some_and(|d| self.problems.is_folded(&d.file)),
                    Some(Row::Problem(_)) => false,
                    None => return true,
                };
                if folded == (k.key == "right") {
                    self.problems.toggle_fold(self.problems.selected);
                }
            }
            "escape" => {
                self.focus_editor(window, cx);
                return true;
            }
            _ => return false,
        }
        self.problems.scroll.scroll_to_item(self.problems.selected, gpui::ScrollStrategy::Center);
        cx.notify();
        true
    }

    pub(super) fn set_problems_tab(&mut self, tab: ProblemsTab, window: &mut Window, cx: &mut Context<Self>) {
        self.problems.tab = tab;
        self.problems.selected = 0;
        window.focus(&self.problems.focus.clone());
        match tab {
            ProblemsTab::Project if self.problems.project.is_none() => self.check_project(cx),
            ProblemsTab::Report(r) => self.show_report(r, window, cx),
            _ => {}
        }
        if tab == ProblemsTab::Vulnerable {
            self.vulns_shown(cx);
        }
        cx.notify();
    }

    pub(super) fn render_problems(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let rows = self.rows(cx);
        let n = rows.len();
        let file_name = self.active_editor().and_then(|e| e.read(cx).path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()));
        let file_count = self.file_count(cx);
        let project_count = match &self.problems.project {
            Some(Ok(v)) => Some(Count::of(v)),
            _ => None,
        };
        let weak_count = match self.problems.tab {
            ProblemsTab::File => file_count.weak,
            ProblemsTab::Project => project_count.unwrap_or_default().weak,
            _ => 0,
        };
        let project_count = project_count.map(|c| c.problems);
        let tab = self.problems.tab;
        let tab_button = |id: &'static str, label: String, t: ProblemsTab, cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex_none()
                .whitespace_nowrap()
                .px(px(8.))
                .py(px(3.))
                .rounded(px(5.))
                .cursor_pointer()
                .text_color(if tab == t { Theme::text() } else { Theme::text_muted() })
                .when(tab == t, |d| d.bg(Theme::selection_row()))
                .when(!(tab == t), |d| d.hover(|s| s.bg(Theme::hover_row())))
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| this.set_problems_tab(t, window, cx)))
        };
        let file_label = match &file_name {
            Some(f) => format!("{}  {}", trf("File: {name}", &[("name", f)]), file_count.problems),
            None => tr("File").into(),
        };
        let scope_name = self.problems.scope.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        let project_label = match (project_count, scope_name) {
            (Some(c), Some(s)) => format!("{}  {c}", trf("Project: {scope}", &[("scope", &s)])),
            (Some(c), None) => format!("{}  {c}", tr("Project")),
            (None, Some(s)) => trf("Project: {scope}", &[("scope", &s)]),
            (None, None) => tr("Project").into(),
        };
        let vulns_label = match self.vulns.count() {
            Some(n) => format!("{}  {n}", tr("Vulnerable Dependencies")),
            None => tr("Vulnerable Dependencies").into(),
        };
        // What an update breaks was asked for just now: it comes before the reports that a narrow
        // window cuts off.
        let reports: Vec<Report> = self.has_update_report().then_some(Report::Update).into_iter().chain(Report::ALL).collect();
        // The chosen tab stays in view when the window gets narrower. The strip's width is that of
        // the last frame (none before the first), so one more frame follows a change.
        let seen = Some((tab, window.viewport_size().width, self.problems.tabs.bounds().size.width));
        if self.problems.tab_seen.replace(seen) != seen {
            let at = match tab {
                ProblemsTab::File => Some(0),
                ProblemsTab::Project => Some(1),
                ProblemsTab::Vulnerable => Some(2),
                ProblemsTab::Report(r) => reports.iter().position(|x| *x == r).map(|i| FIXED_TABS + i),
                ProblemsTab::Duplicates => None,
            };
            if let Some(i) = at {
                self.problems.tabs.scroll_to_item(i);
            }
            cx.on_next_frame(window, |_, _, cx| cx.notify());
        }
        let header = crate::ui_kit::tool_header()
            .gap(px(2.))
            .child(crate::ui_kit::tool_title(tr("Problems")))
            .child(
                div()
                    .id("pr-tabs")
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .overflow_x_scroll()
                    .track_scroll(&self.problems.tabs)
                    .child(tab_button("pr-file", file_label, ProblemsTab::File, cx))
                    .child(tab_button("pr-project", project_label, ProblemsTab::Project, cx))
                    .child(tab_button("pr-vulns", vulns_label, ProblemsTab::Vulnerable, cx))
                    // Inspect Code's reports, out of the way of the open file's problems.
                    .when(!matches!(tab, ProblemsTab::File | ProblemsTab::Vulnerable), |d| {
                        d.children(reports.into_iter().map(|r| tab_button(r.id(), tr(r.title()).into(), ProblemsTab::Report(r), cx)).collect::<Vec<_>>())
                    }),
            )
            .when(tab == ProblemsTab::Vulnerable, |d| d.child(self.vulns_header(cx)))
            .when(matches!(tab, ProblemsTab::Project | ProblemsTab::Report(_)), |d| {
                let running = match tab {
                    ProblemsTab::Report(r) => self.report_running(r),
                    _ => self.problems.project_running,
                };
                d.child(
                    div()
                        .id("pr-refresh")
                        .flex_none()
                        .px(px(8.))
                        .py(px(2.))
                        .rounded(px(5.))
                        .cursor_pointer()
                        .text_color(Theme::text_muted())
                        .hover(|s| s.bg(Theme::hover_row()))
                        .child(if running {
                            div().child(tr("Checking…")).into_any_element()
                        } else {
                            crate::icons::glyph("↻", 14., Theme::text_muted())
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            match tab {
                                ProblemsTab::Report(r) => this.run_report(r, window, cx),
                                _ => this.check_project(cx),
                            }
                            cx.notify();
                        })),
                )
            })
            .when(weak_count > 0, |d| {
                let shown = settings::weak_problems();
                let label = if weak_count == 1 { tr("1 weak warning").to_string() } else { trf("{n} weak warnings", &[("n", &weak_count.to_string())]) };
                d.child(
                    div()
                        .id("pr-weak")
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(5.))
                        .cursor_pointer()
                        .text_color(if shown { Theme::text_muted() } else { Theme::text_dim() })
                        .hover(|s| s.bg(Theme::hover_row()))
                        .child(crate::icons::ui_icon("eye", 13., if shown { Theme::accent() } else { Theme::text_dim() }))
                        .child(label)
                        .tooltip(move |_, cx| cx.new(|_| crate::workspace::Tip(if shown { tr("Hide weak warnings") } else { tr("Show weak warnings") }.into())).into())
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_weak_problems(window, cx))),
                )
            })
            .when(self.duplicates.is_some(), |d| d.child(tab_button("pr-duplicates", tr("Duplicates").into(), ProblemsTab::Duplicates, cx)))
            .when(tab == ProblemsTab::Duplicates, |d| d.children(self.render_duplicates_state(cx)));
        if let (ProblemsTab::Duplicates, Some(list)) = (tab, &self.duplicates) {
            return div()
                .id("problems-root")
                .track_focus(&self.problems.focus)
                .key_context("ProblemsView")
                .size_full()
                .flex()
                .flex_col()
                .child(header)
                .child(div().flex_1().min_h_0().child(list.clone()))
                .into_any_element();
        }
        if let ProblemsTab::Report(r) = tab {
            let body = self.render_report(r, cx);
            return div().id("problems-root").track_focus(&self.problems.focus).key_context("ProblemsView").size_full().flex().flex_col().child(header).child(body).into_any_element();
        }
        let empty = match (tab, &self.problems.error, &self.problems.project) {
            (_, Some(e), _) if tab == ProblemsTab::File => Some(e.clone()),
            (ProblemsTab::Project, _, Some(Err(e))) => Some(e.clone()),
            (ProblemsTab::Project, _, None) => Some(tr("Checking the project…").into()),
            (ProblemsTab::File, _, _) if file_name.is_none() => Some(tr("No file is open").into()),
            _ if n == 0 => Some(tr("No problems found").into()),
            _ => None,
        };
        let focus = self.problems.focus.clone();
        let body: gpui::AnyElement = match empty {
            _ if tab == ProblemsTab::Vulnerable => self.render_vulns(cx),
            Some(msg) => {
                let icon = if n == 0 && msg == tr("No problems found") { "circle-check" } else { "triangle-alert" };
                crate::ui_kit::empty_state(icon, msg).into_any_element()
            }
            None => uniform_list(
                "problems",
                n,
                cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                    let rows = this.rows(cx);
                    let focused = this.problems.focus.is_focused(window);
                    let root = this.root.clone();
                    // Only the visible rows' diagnostics are cloned.
                    let visible: Vec<(usize, Row, Diagnostic)> = range
                        .filter_map(|i| {
                            let r = *rows.get(i)?;
                            let di = match r {
                                Row::File(first, _) => first,
                                Row::Problem(di) => di,
                            };
                            Some((i, r, this.problem_at(di, cx)?))
                        })
                        .collect();
                    visible
                        .into_iter()
                        .map(|(i, r, d)| {
                            let selected = this.problems.selected == i;
                            let base = div()
                                .id(("problem", i))
                                .h(ui_px(22.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(ui_px(13.))
                                .w_full()
                                .when(selected, |d| d.bg(if focused { Theme::selection_row() } else { Theme::hover_row() }))
                                .when(!selected, |d| d.hover(|s| s.bg(Theme::hover_row())))
                                .cursor_pointer();
                            match r {
                                Row::File(_, count) => {
                                    let rel = run::relativize(&root, &d.file);
                                    let (name, dir) = match rel.rsplit_once('/') {
                                        Some((d, n)) => (n.to_string(), d.to_string()),
                                        None => (rel.clone(), String::new()),
                                    };
                                    let open = !this.problems.is_folded(&d.file);
                                    base.pl(px(10.))
                                        .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                                            this.problems.selected = i;
                                            window.focus(&this.problems.focus.clone());
                                            if e.click_count() >= 2 {
                                                this.problems.toggle_fold(i);
                                            }
                                            cx.notify();
                                        }))
                                        .child(div().id(("problem-fold", i)).child(crate::icons::tree_arrow(true, open, Theme::text_muted())).on_click(
                                            cx.listener(move |this, e: &ClickEvent, window, cx| {
                                                cx.stop_propagation();
                                                if e.click_count() == 1 {
                                                    window.focus(&this.problems.focus.clone());
                                                    this.problems.toggle_fold(i);
                                                    cx.notify();
                                                }
                                            }),
                                        ))
                                        .child(name)
                                        .child(div().text_color(Theme::text_dim()).text_size(ui_px(12.)).child(dir))
                                        .child(
                                            div()
                                                .text_color(Theme::text_muted())
                                                .text_size(ui_px(12.))
                                                .child(count.label()),
                                        )
                                }
                                Row::Problem(_) => {
                                    let (g, c) = icon(d.severity);
                                    let d2 = d.clone();
                                    base.pl(px(if this.problems.tab == ProblemsTab::Project { 32. } else { 12. }))
                                        .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                                            this.problems.selected = i;
                                            window.focus(&this.problems.focus.clone());
                                            if e.click_count() >= 2 {
                                                this.open_problem(&d2, window, cx);
                                            }
                                            cx.notify();
                                        }))
                                        .child(div().w(px(14.)).flex().items_center().child(crate::icons::glyph(g, 14., c)))
                                        .child(div().text_color(Theme::text()).overflow_hidden().whitespace_nowrap().child(d.headline()))
                                        .child(
                                            div()
                                                .text_color(Theme::text_dim())
                                                .font_family(mono_font())
                                                .text_size(ui_px(12.))
                                                .child(format!(":{}", d.start.line + 1)),
                                        )
                                }
                            }
                        })
                        .collect()
                }),
            )
            .track_scroll(self.problems.scroll.clone())
            .flex_1()
            .into_any_element(),
        };
        div().id("problems-root").track_focus(&focus).key_context("ProblemsView").size_full().flex().flex_col().child(header).child(body).into_any_element()
    }

    // --- Alt+Enter, F2 ------------------------------------------------------------

    pub(super) fn show_intentions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut typos = self.focused_editor(window, cx).map(|ed| self.typo_items(&ed, cx)).unwrap_or_default();
        if let Some(ed) = self.focused_editor(window, cx) {
            typos.splice(0..0, self.requirement_items(&ed, cx).into_iter().chain(self.version_items(&ed, cx)).chain(self.schema_choices(&ed, cx)).chain(self.vuln_items(&ed, cx)));
        }
        // On a selection: Convert Selection (Base64, URL, JSON, escapes, hashes) at the end.
        let mut conv = self.focused_editor(window, cx).map(|ed| self.convert_items(&ed, cx)).unwrap_or_default();
        if let Some(p) = self.focused_editor(window, cx).and_then(|ed| ed.read(cx).path.clone()) {
            conv.extend(super::big_ui::json_items(&p));
        }
        // Python has more items of its own below, this one among them.
        if let Some(ed) = self.focused_editor(window, cx).filter(|e| !e.read(cx).is_python()) {
            conv.extend(self.pin_item(&ed, cx));
        }
        if (!typos.is_empty() || !conv.is_empty()) && !self.focused_editor(window, cx).is_some_and(|e| e.read(cx).is_python()) {
            return self.open_intentions(&[], Vec::new(), typos, conv);
        }
        if let Some(ed) = self.focused_editor(window, cx).filter(|e| e.read(cx).path.as_deref().is_some_and(|p| self.biome_wanted(p))) {
            return self.show_biome_intentions(ed, window, cx);
        }
        let Some(ed) = self.focused_editor(window, cx).filter(|e| e.read(cx).is_python()) else {
            self.status = tr("No context actions available here").into();
            return;
        };
        let probs = {
            let e = ed.read(cx);
            let mut p = e.problems_at_caret();
            // ruff and ty often flag the same spot (F821 and unresolved-reference): offer both.
            let same: Vec<Diagnostic> =
                e.diagnostics.iter().filter(|d| !p.contains(d) && p.iter().any(|q| d.start <= q.end && q.start <= d.end)).cloned().collect();
            p.extend(same);
            p.retain(|d| d.severity != lint::Severity::Typo);
            p
        };
        let (mut front, mut back, hint) = self.syntax_intentions(&ed, &probs, cx);
        if self.regex_here(&ed, cx) {
            back.insert(0, PopupItem { label: tr("Check RegExp").into(), detail: String::new(), hint: String::new(), target: Target::Intention(Box::new(Intent::CheckRegex)) });
        }
        back.extend(conv);
        back.extend(self.value_item(&ed, cx));
        back.extend(self.chain_item(&ed, cx));
        back.extend(self.speed_item(&ed, cx));
        back.extend(self.explain_item(&ed, cx));
        back.extend(self.pin_item(&ed, cx));
        back.extend(self.script_form_item(&ed, cx));
        // Old syntax here: the rest of the project likely has it too.
        if probs.iter().any(|d| d.code.starts_with("UP")) {
            let target = Target::Intention(Box::new(Intent::Report(Report::Upgrade)));
            back.push(PopupItem { label: tr("Upgrade the project to a newer Python…").into(), detail: String::new(), hint: String::new(), target });
        }
        back.extend(self.docstring_items(&ed, cx));
        back.extend(self.enum_items(&ed, cx));
        // Create class comes before Create function.
        let created = self.create_items(&ed, &probs, cx);
        let create_fn = tr("Create function '{name}'").split("{name}").next().unwrap_or_default();
        let at = front.iter().position(|i| i.label.starts_with(create_fn)).unwrap_or(front.len());
        front.splice(at..at, created);
        front.splice(0..0, self.inspection_items(&probs));
        front.extend(self.stubs_item(&ed, cx));
        front.splice(0..0, typos);
        front.splice(0..0, self.update_calls_item(&ed, cx));
        front.splice(0..0, self.sql_items(&ed, cx));
        let hint = hint.and_then(|h| self.ty_at_caret(&ed, cx).map(|(ty, path, _)| (h, ty, path)));
        if probs.is_empty() && front.is_empty() && back.is_empty() && hint.is_none() {
            self.status = tr("No context actions available here").into();
            return;
        }
        // ty's quick fixes answer ty's own diagnostics. Litebrisk IDE hides ty's unresolved-reference
        // when ruff reports the same name as F821, so ask ty about that one under ty's code.
        let mut ty_diags: Vec<Diagnostic> = probs
            .iter()
            .filter_map(|d| match d.code.as_str() {
                c if lint::is_ty_code(c) => Some(d.clone()),
                "F821" => Some(Diagnostic { code: "unresolved-reference".into(), fix: None, ..d.clone() }),
                _ => None,
            })
            .collect();
        ty_diags.sort_by_key(|d| (d.start, d.end, d.code.clone()));
        ty_diags.dedup_by(|a, b| (a.start, a.end, &a.code) == (b.start, b.end, &b.code));
        let request = match ty_diags.is_empty() {
            true => None,
            false => self.ty_at_caret(&ed, cx).map(|(ty, path, _)| {
                let start = ty_diags.iter().map(|d| d.start).min().unwrap_or_default();
                let end = ty_diags.iter().map(|d| d.end).max().unwrap_or_default();
                (ty, path, start, end)
            }),
        };
        let hint_fut = hint.map(|(h, ty, path)| {
            let fut = hint_type(&ty, &path, &h, ed.read(cx));
            (h, fut)
        });
        if request.is_none() && hint_fut.is_none() {
            return self.open_intentions(&probs, Vec::new(), front, back);
        }
        let unresolved = ty_diags.iter().any(|d| d.code == "unresolved-reference");
        if unresolved {
            self.status = tr("Looking for imports…").into();
            cx.notify();
        }
        let bg = cx.background_executor().clone();
        // The list belongs to this place: it must not open over what the user went on to.
        let asked = (ed.read(cx).buffer.version(), ed.read(cx).buffer.primary());
        let still_there = move |window: &Window, cx: &gpui::App| {
            let e = ed.read(cx);
            (e.buffer.version(), e.buffer.primary()) == asked && e.focus_handle(cx).is_focused(window)
        };
        cx.spawn_in(window, async move |this, cx| {
            use futures::FutureExt;
            let mut back = back;
            if let Some((h, fut)) = hint_fut {
                let timeout = bg.timer(Duration::from_secs(3));
                if let futures::future::Either::Left((Some(t), _)) = futures::future::select(fut, timeout.boxed()).await {
                    let (label, edit) = match h {
                        syntax::HintTarget::Variable { name, insert, .. } => {
                            (trf("Add type hint for variable '{name}'", &[("name", &name)]), (insert..insert, format!(": {t}")))
                        }
                        syntax::HintTarget::Return { insert, .. } => {
                            (tr("Specify return type using annotation").to_string(), (insert..insert, format!(" -> {t}")))
                        }
                    };
                    back.insert(0, PopupItem { label, detail: t, hint: String::new(), target: Target::Intention(Box::new(Intent::Edits(vec![edit]))) });
                }
            }
            let Some((ty, path, start, end)) = request else {
                let _ = this.update_in(cx, |this, window, cx| {
                    if still_there(window, cx) {
                        this.open_intentions(&probs, Vec::new(), front, back);
                        cx.notify();
                    }
                });
                return;
            };
            let mut actions: Vec<lsp::CodeAction> = Vec::new();
            let mut retry_until: Option<std::time::Instant> = None;
            loop {
                // Right after startup ty may still be indexing the environment and answer an
                // unknown name with nothing but "Ignore": keep asking for a few seconds, so
                // the list does not open with only Suppress while the import is on its way.
                if let Some(until) = retry_until {
                    let found = actions.iter().any(|a| !a.title.starts_with("Ignore '"));
                    if !unresolved || found || std::time::Instant::now() >= until {
                        break;
                    }
                    bg.timer(Duration::from_millis(400)).await;
                }
                retry_until.get_or_insert_with(|| std::time::Instant::now() + Duration::from_secs(3));
                // Usually milliseconds, but the first import search after startup walks the whole
                // environment (seconds with big site-packages); never hang on a stuck server.
                let fut = ty.code_actions(&path, start, end, &ty_diags);
                let timeout = bg.timer(Duration::from_secs(5));
                actions = match futures::future::select(fut.boxed(), timeout.boxed()).await {
                    futures::future::Either::Left((Ok(a), _)) => a,
                    _ => Vec::new(),
                };
            }
            let _ = this.update_in(cx, |this, window, cx| {
                if still_there(window, cx) {
                    this.open_intentions(&probs, actions, front, back);
                    cx.notify();
                } else if unresolved {
                    this.status.clear();
                }
            });
        })
        .detach();
    }

    /// Alt+Enter items from the syntax tree and the project index: fixes for an unknown name
    /// (import from the index, Create function) and intentions; plus where a type hint can go.
    fn syntax_intentions(
        &mut self,
        ed: &Entity<Editor>,
        probs: &[Diagnostic],
        cx: &mut Context<Self>,
    ) -> (Vec<PopupItem>, Vec<PopupItem>, Option<syntax::HintTarget>) {
        let item = |label: String, detail: String, edits: Vec<(std::ops::Range<usize>, String)>| PopupItem {
            label,
            detail,
            hint: String::new(),
            target: Target::Intention(Box::new(Intent::Edits(edits))),
        };
        let (intents, create, hint) = ed.update(cx, |e, _| e.intentions_at_caret());
        let unknown: Option<String> = probs.iter().find(|d| d.code == "F821" || d.code == "unresolved-reference").map(|d| {
            let e = ed.read(cx);
            let line = e.buffer.line(d.start.line);
            line.chars().skip(d.start.col).take(d.end.col.saturating_sub(d.start.col)).collect()
        });
        let mut front = Vec::new();
        if let Some(name) = unknown.filter(|n| !n.is_empty()) {
            // Imports of the name from the project's modules and the installed packages, the
            // project's first (ty may not offer them yet).
            self.ensure_symbols(cx);
            let this_file = ed.read(cx).path.clone();
            let (project, packages) = self.import_modules(&name, this_file.as_deref());
            for (m, origin) in index::imports::rank(&project, &packages).into_iter().take(8) {
                let from = match origin {
                    index::imports::Origin::Project => tr("project").to_string(),
                    index::imports::Origin::Package => m.split('.').next().unwrap_or(&m).to_string(),
                };
                let text = ed.read(cx).text_string();
                let edit = index::imports::place(&text, &format!("from {m} import {name}"), &|top| self.first_party(top));
                front.push(item(trf("Import '{name}'", &[("name", &format!("{m}.{name}"))]), from, vec![edit]));
            }
            if let Some((n, edit)) = create.filter(|(n, _)| *n == name) {
                front.push(item(trf("Create function '{name}'", &[("name", &n)]), String::new(), vec![edit]));
            }
        }
        let back = intents.into_iter().map(|i| item(i.label, String::new(), i.edits)).collect();
        (front, back, hint)
    }

    /// The Alt+Enter list: the quick fixes for the problem (ty's, imports from
    /// the project index and Create function in `front`), ruff's, then the intentions (`back`),
    /// then suppressions.
    pub(super) fn open_intentions(&mut self, probs: &[Diagnostic], mut actions: Vec<lsp::CodeAction>, front: Vec<PopupItem>, back: Vec<PopupItem>) {
        let mut items = Vec::new();
        let item =
            |label: String, detail: String, intent: Intent| PopupItem { label, detail, hint: String::new(), target: Target::Intention(Box::new(intent)) };
        // Litebrisk IDE adds its own "Suppress for line"; ty's "Ignore ... for this line" is the same.
        actions.retain(|a| !a.title.starts_with("Ignore '"));
        // ty also finds the stub copies other tools vendor (`mypy.typeshed.stdlib.collections`):
        // not importable at run time.
        actions.retain(|a| !(a.title.starts_with("import ") && a.title.contains(".typeshed.")));
        actions.sort_by_key(|a| !a.preferred);
        for a in actions {
            items.push(item(lsp_title(&a.title), "ty".into(), Intent::Lsp(a.title.clone(), a.edits)));
        }
        for f in front {
            if !items.iter().any(|i| i.label == f.label) {
                items.push(f);
            }
        }
        for d in probs {
            if let Some(f) = &d.fix {
                if lint::rules::is_own_code(&d.code) {
                    items.push(item(f.message.clone(), String::new(), Intent::Fix(d.clone())));
                    continue;
                }
                items.push(item(
                    format!("Ruff: {}", f.message),
                    if f.safe { d.code.clone() } else { format!("{} · {}", d.code, tr("unsafe fix")) },
                    Intent::Fix(d.clone()),
                ));
            }
        }
        let mut codes: Vec<&str> = probs.iter().filter(|d| d.fix.is_some()).map(|d| d.code.as_str()).collect();
        codes.dedup();
        for c in codes {
            let label = if lint::rules::is_own_code(c) { tr("Fix all '{code}' problems in file") } else { tr("Ruff: fix all '{code}' problems in file") };
            items.push(item(label.replace("{code}", c), String::new(), Intent::FixAllOfCode(c.to_string())));
        }
        if probs.iter().any(|d| d.fix.is_some() && !lint::rules::is_own_code(&d.code)) {
            items.push(item(tr("Ruff: fix all auto-fixable problems in file").into(), String::new(), Intent::FixAll));
        }
        items.extend(back);
        items.extend(self.silence_items(probs));
        if items.is_empty() {
            self.status = tr("No context actions available here").into();
            return;
        }
        self.problems.intents = items;
        self.problems.intents_title = None;
        self.open_popup(PopupKind::Intentions);
    }

    /// Whether `top` is one of the project's own top-level packages or modules.
    pub(super) fn first_party(&self, top: &str) -> bool {
        is_first_party(&self.root, top)
    }

    /// A code action that only inserts one whole `import` / `from` line into the open file:
    /// taken out of `edits`, with that line, so it can go where `imports::place` says.
    /// An edit that adds a name to an existing `from x import` stays as it is.
    fn import_insertion(&self, ed: &Entity<Editor>, edits: &mut Vec<lsp::FileEdits>, cx: &gpui::App) -> Option<String> {
        let path = ed.read(cx).path.clone()?;
        let fi = edits.iter().position(|(f, _)| *f == path)?;
        let [e] = &edits[fi].1[..] else { return None };
        let line = e.content.trim_matches(['\r', '\n']);
        let one = e.start == e.end && !line.contains('\n') && (line.starts_with("import ") || line.starts_with("from "));
        if !one {
            return None;
        }
        let line = line.to_string();
        edits.remove(fi);
        Some(line)
    }

    pub(super) fn intention_items(&self, q: &str) -> Vec<PopupItem> {
        let ql = q.to_lowercase();
        self.problems.intents.iter().filter(|i| i.label.to_lowercase().contains(&ql)).cloned().collect()
    }

    pub(super) fn apply_intent(&mut self, intent: Intent, window: &mut Window, cx: &mut Context<Self>) {
        // Patches need no editor (Create Patch also runs from the Commit window).
        let intent = match intent {
            Intent::SavePatch(p) => return self.save_patch(p, cx),
            Intent::ApplyPatchFrom(p) => return self.apply_patch_from(p, window, cx),
            Intent::Tests(pick) => return self.pick_tests(pick, window, cx),
            Intent::Report(r) => return self.open_report(r, window, cx),
            Intent::SchemaHost(host, allow) => return self.allow_schema_host(host, allow, cx),
            Intent::Vulnerable(a) => return self.vuln_action(a, window, cx),
            // Also a notebook's cell, which is not the active editor.
            Intent::ShowValue(ed) => {
                window.focus(&ed.read(cx).focus_handle(cx));
                return self.show_value_in(ed, cx);
            }
            Intent::ShowChain(ed) => return self.show_chain_in(ed, window, cx),
            other => other,
        };
        self.focus_editor(window, cx);
        let Some(ed) = self.active_editor().cloned() else { return };
        match intent {
            Intent::RunSql => self.run_sql_string(&ed, window, cx),
            Intent::Convert(c) => self.run_conversion(c, ed.clone(), window, cx),
            Intent::ConvertFormat(from, to) => self.convert_format(from, to, ed.clone(), window, cx),
            Intent::Fix(d) => {
                if let Some(f) = &d.fix {
                    ed.update(cx, |e, cx| e.apply_fix(f, cx));
                }
            }
            Intent::Suppress(d) => ed.update(cx, |e, cx| e.suppress(&d, cx)),
            Intent::Template(key) => ed.update(cx, |e, cx| e.insert_template(key, cx)),
            Intent::Surround(i) => ed.update(cx, |e, cx| e.surround_with(i, cx)),
            Intent::ShowVersions => self.show_versions(cx),
            Intent::WhatChanges(w) => self.what_changes(w, window, cx),
            Intent::Unwrap(u) => ed.update(cx, |e, cx| e.apply_unwrap(&u, cx)),
            Intent::Member(code) => ed.update(cx, |e, cx| e.insert_member(&code, cx)),
            Intent::Overrides(implement) => self.override_methods(implement, window, cx),
            Intent::ExtractVariable(all) => {
                ed.update(cx, |e, cx| e.extract_variable(all, cx));
            }
            Intent::ExtractMethod(all) => self.extract_method(&ed, all, cx),
            Intent::UpdateCalls => self.update_calls(&ed, window, cx),
            Intent::ExtractConstant(all) => {
                ed.update(cx, |e, cx| e.extract_constant(all, cx));
            }
            Intent::PickExpression(r, constant) => {
                ed.update(cx, |e, _| e.buffer.selections = vec![text::Selection { anchor: r.start, head: r.end, goal_col: None }]);
                let a = if constant { keymap::Action::ExtractConstant } else { keymap::Action::ExtractVariable };
                self.extract_action(a, window, cx);
            }
            Intent::Edits(edits) => ed.update(cx, |e, cx| e.apply_byte_edits(edits, cx)),
            Intent::LiveResults(yes) => {
                if yes {
                    self.live_on(&ed, cx);
                }
            }
            Intent::RenamePreview(q) => self.rename_with(q, true, window, cx),
            Intent::RenameText(q) => self.toggle_rename_text(q),
            Intent::AnswerRename(whole) => self.answer_rename(whole, window, cx),
            Intent::Lsp(title, mut edits) => {
                // ty puts a new import right after the docstring; Litebrisk IDE puts it in its section.
                if let Some(line) = self.import_insertion(&ed, &mut edits, cx) {
                    let text = ed.read(cx).text_string();
                    let edit = index::imports::place(&text, &line, &|top| self.first_party(top));
                    ed.update(cx, |e, cx| e.apply_byte_edits(vec![edit], cx));
                }
                let (_, failed) = self.apply_file_edits(edits, cx);
                self.status = lsp_title(&title);
                if !failed.is_empty() {
                    self.show_toast(trf("Could not write: {files}", &[("files", &failed.join("; "))]), true, cx);
                }
            }
            Intent::BiomeFixAll => self.biome_fix_all(ed, false, cx),
            Intent::CreateTest => self.create_test(window, cx),
            Intent::SaveWord(w) => self.save_word(w, cx),
            Intent::ShowUsages(title, usages) => {
                self.show_usages(title, usages, window, cx);
            }
            Intent::ChangeSignature(q) => self.apply_signature(q, window, cx),
            Intent::AnswerSignature(whole) => self.answer_signature(whole, window, cx),
            Intent::MoveTo(q) => self.apply_move(q, window, cx),
            Intent::ClassRefactor(op, q, i) => self.apply_class_refactor(op, q, i, cx),
            Intent::CompareSpeed => self.compare_speed(window, cx),
            Intent::PinFragment => self.pin_fragment(window, cx),
            Intent::ExplainCode => self.explain_code(window, cx),
            Intent::ScriptForm => self.run_with_form(window, cx),
            Intent::CreateEntity => self.create_entity(window, cx),
            Intent::SavePatch(_)
            | Intent::ApplyPatchFrom(_)
            | Intent::ShowValue(_)
            | Intent::ShowChain(_)
            | Intent::Tests(_)
            | Intent::Report(_)
            | Intent::SchemaHost(..)
            | Intent::Vulnerable(_) => {}
            Intent::PickIntroduce(r, field) => self.introduce_at(&ed, r, field, cx),
            Intent::CheckRegex => self.open_regex(window, cx),
            Intent::Install(specs) => self.install_specs(specs, cx),
            Intent::MakeEnum(at) => self.open_enum_dialog(ed, at, window, cx),
            Intent::AddRequirement(m) => {
                if self.add_requirement(&m, cx) {
                    self.relint_all(cx);
                }
            }
            Intent::SuppressInFile(code) => self.suppress_in_file(&ed, &code, cx),
            Intent::DisableInspection(code) => self.disable_inspection(&code, window, cx),
            Intent::FixAllOfCode(code) if lint::rules::is_own_code(&code) => ed.update(cx, |e, cx| e.apply_fixes(&code, cx)),
            Intent::Docstring(at) => self.write_docstring(ed, at, false, cx),
            Intent::FixAll | Intent::FixAllOfCode(_) => {
                let only = match &intent {
                    Intent::FixAllOfCode(c) => Some(c.clone()),
                    _ => None,
                };
                let (Some(ruff), Some(path)) = (self.ruff(cx), ed.read(cx).path.clone()) else { return };
                let text = ed.read(cx).text_string();
                match lint::fix_all(&ruff, &self.root, &path, &text, only.as_deref(), &super::inspections_ui::profile()) {
                    Ok(fixed) if !fixed.is_empty() => ed.update(cx, |e, cx| e.replace_all_text(&fixed, cx)),
                    Ok(_) => {}
                    Err(e) => self.show_toast(format!("ruff: {e}"), true, cx),
                }
            }
        }
    }

    pub(super) fn goto_problem(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ed) = self.focused_editor(window, cx).or_else(|| self.active_editor().cloned()) else { return };
        self.status = ed.update(cx, |e, cx| e.goto_problem(forward, cx)).unwrap_or_else(|| tr("No problems in this file").into());
    }

    /// `LITEBRISK_IDE_SMOKE_LINT=<file.py>`: open, wait for ruff, print the problems, apply the first
    /// quick fix, wait for the re-check, open the Problems window on the project.
    #[cfg(feature = "smoke")]
    pub(super) fn lint_smoke(&mut self, file: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let t0 = std::time::Instant::now();
        self.open_file(&file, window, cx);
        let bg = cx.background_executor().clone();
        let wait_checked = |this: &gpui::WeakEntity<Self>, cx: &mut gpui::AsyncWindowContext| {
            this.update(cx, |this, cx| {
                this.active_editor().is_some_and(|e| e.read(cx).diag_version == e.read(cx).buffer.version()) || this.problems.error.is_some()
            })
            .unwrap_or(true)
        };
        cx.spawn_in(window, async move |this, cx| {
            for _ in 0..100 {
                bg.timer(Duration::from_millis(50)).await;
                if wait_checked(&this, cx) {
                    break;
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(ed) = this.active_editor().cloned() else { return };
                eprintln!("smoke-lint: checked in {:.0?}, error {:?}", t0.elapsed(), this.problems.error);
                for d in &ed.read(cx).diagnostics {
                    eprintln!("smoke-lint: {:?} {}:{} {}", d.severity, d.start.line + 1, d.start.col + 1, d.title());
                }
                let r = ed.update(cx, |e, cx| e.goto_problem(true, cx));
                eprintln!("smoke-lint: F2 -> {r:?} at {:?}", ed.read(cx).caret_line_col());
                this.show_intentions(window, cx);
                eprintln!("smoke-lint: Alt+Enter there -> {:?}", this.problems.intents.iter().map(|i| i.label.clone()).collect::<Vec<_>>());
                // Then a fixable one: caret on the first problem that has a ruff fix.
                if let Some(d) = ed.read(cx).diagnostics.iter().find(|d| d.fix.is_some()).cloned() {
                    ed.update(cx, |e, cx| e.select_on_line(d.start.line, d.start.col..d.start.col, cx));
                }
                this.show_intentions(window, cx);
                let items: Vec<String> = this.problems.intents.iter().map(|i| i.label.clone()).collect();
                eprintln!("smoke-lint: Alt+Enter -> {items:?}");
                if let Some(Target::Intention(i)) = this.problems.intents.first().map(|i| i.target.clone()) {
                    this.popup = None;
                    this.apply_intent(*i, window, cx);
                }
            });
            for _ in 0..100 {
                bg.timer(Duration::from_millis(50)).await;
                if wait_checked(&this, cx) {
                    break;
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(ed) = this.active_editor().cloned() {
                    eprintln!("smoke-lint: after fix {} problem(s), text starts {:?}", ed.read(cx).diagnostics.len(), ed.read(cx).text_string().lines().next());
                }
                this.problems.tab = ProblemsTab::Project;
                this.toggle_problems(window, cx);
            });
            for _ in 0..100 {
                bg.timer(Duration::from_millis(50)).await;
                if this.update(cx, |this, _| this.problems.project.is_some()).unwrap_or(true) {
                    break;
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                match &this.problems.project {
                    Some(Ok(v)) => {
                        let files: std::collections::BTreeSet<_> = v.iter().map(|d| d.file.clone()).collect();
                        eprintln!("smoke-lint: project {} problem(s) in {} file(s) after {:.1?}", v.len(), files.len(), t0.elapsed());
                    }
                    other => eprintln!("smoke-lint: project {:?}", other.as_ref().map(|r| r.as_ref().err())),
                }
                // The first file's header folds with Enter and unfolds with Right.
                window.focus(&this.problems.focus.clone());
                this.problems.selected = 0;
                let before = this.rows(cx).len();
                this.smoke_press("enter", window, cx);
                let folded = this.rows(cx).len();
                this.smoke_press("right", window, cx);
                eprintln!("smoke-lint: project rows {before}, folded {folded}, unfolded {}", this.rows(cx).len());
                cx.notify();
            });
        })
        .detach();
    }
}

impl Workspace {
    /// Settings › Tools › Actions on Save: Optimize imports, then Reformat code,
    /// on the modified Python files being saved (Ctrl+S and the autosave on leaving the
    /// window). ruff runs in the background: the file is saved as typed now, and the cleaned
    /// text is applied and saved when ruff answers, unless the file was edited meanwhile. A
    /// file ruff cannot parse stays as it is.
    pub(super) fn actions_on_save(&mut self, cx: &mut Context<Self>) {
        let s = settings::current();
        if !s.reformat_on_save && !s.optimize_imports_on_save {
            return;
        }
        let root = self.root.clone();
        let eds: Vec<_> = self
            .editors()
            .filter(|e| {
                let e = e.read(cx);
                let other =
                    || s.reformat_on_save && e.path.as_deref().and_then(|p| reformatter(p, &root)).is_some_and(|r| !matches!(r, Reformatter::TypeScript));
                e.buffer.is_dirty() && (e.is_python() || other()) && e.path.is_some() && e.read_error.is_none() && e.disk_conflict.is_none()
            })
            .cloned()
            .collect();
        if eds.is_empty() {
            return;
        }
        let ruff = self.ruff(cx);
        if ruff.is_none() && eds.iter().any(|e| e.read(cx).is_python()) {
            // Before interpreter discovery ends, ruff may still turn up next to a Python.
            if self.env.read(cx).all.is_some() && !self.problems.save_actions_warned {
                self.problems.save_actions_warned = true;
                self.show_toast(
                    tr("Actions on Save (Reformat code, Optimize imports) need ruff, which was not found. Install it into the project interpreter: pip install ruff").into(),
                    true,
                    cx,
                );
            }
        }
        for ed in eds {
            let (Some(path), text, version, python, unit) = ({
                let e = ed.read(cx);
                (e.path.clone(), e.text_string(), e.buffer.version(), e.is_python(), e.buffer.indent_unit.clone())
            }) else {
                continue;
            };
            let root = self.root.clone();
            let (imports, reformat) = (s.optimize_imports_on_save, s.reformat_on_save);
            // Python goes to ruff; other files to Prettier or Litebrisk IDE's formatter.
            let how = if python { None } else { reformatter(&path, &root) };
            let ruff = match (python, &ruff) {
                (true, Some(r)) => Some(r.clone()),
                (true, None) => continue,
                _ => None,
            };
            let task = cx.background_executor().spawn(async move {
                let keep = |r: Result<String, String>, cur: &str| r.ok().filter(|t| !t.is_empty() || cur.is_empty());
                let mut out = text.clone();
                if let Some(ruff) = &ruff {
                    if imports {
                        out = keep(lint::optimize_imports(ruff, &root, &path, &out), &out).unwrap_or(out);
                    }
                    if reformat {
                        out = keep(lint::format_text(ruff, &root, &path, &out, None), &out).unwrap_or(out);
                    }
                } else if let Some(r) = how.as_ref().and_then(|h| reformat_offline(h, &root, &path, &out, &unit)) {
                    out = keep(r, &out).unwrap_or(out);
                }
                (out.replace("\r\n", "\n") != text.replace("\r\n", "\n")).then_some(out)
            });
            cx.spawn(async move |_, cx| {
                let Some(out) = task.await else { return };
                let _ = ed.update(cx, |e, cx| {
                    // Typed into since: ruff's text is outdated; the next save cleans it up.
                    if e.buffer.version() != version {
                        return;
                    }
                    e.replace_all_text(&out, cx);
                    let _ = e.save();
                });
            })
            .detach();
        }
    }

    /// Ctrl+Alt+L (the selected lines, else the file), Ctrl+Alt+O and Code Cleanup (every safe
    /// ruff fix in the file, "fix all problems"), with ruff.
    /// Reformat Code / Optimize Imports with a folder or file selected in the Project tree, as
    /// every Python file under it, open ones in their editors (one undo step each),
    /// the rest on disk; ruff runs off the UI thread. False when the tree is not focused.
    fn format_tree_action(&mut self, action: keymap::Action, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use keymap::Action as A;
        if !matches!(action, A::ReformatCode | A::OptimizeImports) || !self.tree_focus.is_focused(window) {
            return false;
        }
        let Some((_, path, _)) = self.selected_path() else { return false };
        let reformat = action == A::ReformatCode;
        let title = if reformat { tr("Reformat Code") } else { tr("Optimize Imports") };
        let files: Vec<PathBuf> = if path.is_dir() {
            self.project_python_files(&path)
        } else if matches!(path.extension().and_then(|e| e.to_str()), Some("py" | "pyi")) {
            vec![path.clone()]
        } else {
            Vec::new()
        };
        if files.is_empty() {
            self.status = trf("{action}: no Python files in {path}", &[("action", title), ("path", &path.display().to_string())]);
            cx.notify();
            return true;
        }
        let Some(ruff) = self.ruff(cx) else {
            self.show_toast(tr("ruff not found: install it in the project interpreter (pip install ruff)").into(), true, cx);
            return true;
        };
        let open: HashMap<PathBuf, String> = self.editors().filter_map(|e| Some((e.read(cx).path.clone()?, e.read(cx).text_string()))).collect();
        let inputs: Vec<(PathBuf, String, bool)> = files
            .into_iter()
            .filter_map(|f| match open.get(&f) {
                Some(t) => Some((f, t.clone(), true)),
                None => std::fs::read_to_string(&f).ok().map(|t| (f, t, false)),
            })
            .collect();
        let total = inputs.len();
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move {
            inputs
                .into_iter()
                .filter_map(|(f, text, open)| {
                    let out = if reformat { lint::format_text(&ruff, &root, &f, &text, None) } else { lint::optimize_imports(&ruff, &root, &f, &text) }.ok()?;
                    (!out.is_empty() && out != text).then_some((f, text, out, open))
                })
                .collect::<Vec<_>>()
        });
        self.status = trf("{action}: {n} file(s)…", &[("action", title), ("n", &total.to_string())]);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let changed = task.await;
            let _ = this.update(cx, |this, cx| {
                let n = this.apply_ruff_outputs(changed, cx);
                let msg = match (reformat, n) {
                    (_, 0) if reformat => trf("No changes: {total} file(s) already formatted", &[("total", &total.to_string())]),
                    (_, 0) => trf("Imports are already optimized in {total} file(s)", &[("total", &total.to_string())]),
                    (true, _) => trf("Reformatted {n} of {total} file(s) (ruff)", &[("n", &n.to_string()), ("total", &total.to_string())]),
                    (false, _) => trf("Optimized imports in {n} of {total} file(s)", &[("n", &n.to_string()), ("total", &total.to_string())]),
                };
                this.status = msg.clone();
                this.show_toast(msg, false, cx);
                this.refresh_git(cx);
                cx.notify();
            });
        })
        .detach();
        true
    }

    /// ruff's outputs as (file, text it read, its output, the text came from an open editor)
    /// into the files: open ones in their editors (one undo step each), the rest on disk. A
    /// file that changed since ruff read it is skipped. Returns how many files changed.
    pub(super) fn apply_ruff_outputs(&mut self, changed: Vec<(PathBuf, String, String, bool)>, cx: &mut Context<Self>) -> usize {
        let mut on_disk = Vec::new();
        let mut n = 0;
        for (f, before, out, open) in changed {
            let ed = self.editors().find(|e| e.read(cx).path.as_deref() == Some(f.as_path())).cloned();
            // Skip a file that changed meanwhile.
            let now = match &ed {
                Some(e) if open => e.read(cx).text_string(),
                None if !open => std::fs::read_to_string(&f).unwrap_or_default(),
                _ => continue,
            };
            if now != before {
                continue;
            }
            history::record(&f, &before.replace("\r\n", "\n"), history::Label::BeforeReformat);
            match ed {
                Some(e) => e.update(cx, |e, cx| e.replace_all_text(&out, cx)),
                None if crate::editor::write_atomic(&f, out.as_bytes()).is_ok() => on_disk.push(f),
                None => continue,
            }
            n += 1;
        }
        if let (Some(ty), false) = (self.lsp.ty(), on_disk.is_empty()) {
            ty.files_changed(&on_disk);
        }
        n
    }

    pub(super) fn format_action(&mut self, action: keymap::Action, window: &mut Window, cx: &mut Context<Self>) {
        if self.format_tree_action(action, window, cx) {
            return;
        }
        let Some(ed) = self.focused_editor(window, cx).or_else(|| self.active_editor().cloned()) else { return };
        let (path, python) = {
            let e = ed.read(cx);
            (e.path.clone(), e.is_python())
        };
        if let (Some(path), false, keymap::Action::ReformatCode) = (&path, python, action) {
            self.reformat_other(ed, path.clone(), cx);
            return;
        }
        // Optimize Imports and Code Cleanup in a Biome file: Biome's import sorting, its safe fixes.
        if path.as_deref().is_some_and(|p| !python && self.biome_wanted(p)) {
            self.biome_fix_all(ed, action == keymap::Action::OptimizeImports, cx);
            return;
        }
        let Some(path) = path.filter(|_| python) else {
            self.status = tr("Optimize Imports and Code Cleanup work on Python files (ruff)").into();
            cx.notify();
            return;
        };
        let Some(ruff) = self.ruff(cx) else {
            self.show_toast(tr("ruff not found: install it in the project interpreter (pip install ruff)").into(), true, cx);
            return;
        };
        let (text, lines) = {
            let e = ed.read(cx);
            let sel = e.buffer.primary();
            let lines = (!sel.is_empty() && e.buffer.selections.len() == 1).then(|| {
                let r = sel.range();
                let (a, _) = e.buffer.pos_to_line_col(r.start);
                let (z, zc) = e.buffer.pos_to_line_col(r.end);
                (a, if zc == 0 && z > a { z - 1 } else { z })
            });
            (e.text_string(), lines)
        };
        let (root, p, t) = (self.root.clone(), path.clone(), text.clone());
        let profile = super::inspections_ui::profile();
        let run = move || match action {
            keymap::Action::ReformatCode => lint::format_text(&ruff, &root, &p, &t, lines),
            keymap::Action::CodeCleanup => lint::fix_all(&ruff, &root, &p, &t, None, &profile),
            _ => lint::optimize_imports(&ruff, &root, &p, &t),
        };
        #[cfg(feature = "smoke")]
        if self.ruff_at_once {
            let result = run();
            return self.apply_ruff(&ed, &path, &text, (action, lines.is_some()), result, cx);
        }
        let version = ed.read(cx).buffer.version();
        let task = cx.background_executor().spawn(async move { run() });
        self.status = tr("Reformatting…").into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if ed.read(cx).buffer.version() != version {
                    // Typed into meanwhile: the result is for an older text.
                    this.status = tr("Reformat Code: the file changed meanwhile; run it again").into();
                    return cx.notify();
                }
                this.apply_ruff(&ed, &path, &text, (action, lines.is_some()), result, cx);
            });
        })
        .detach();
    }

    fn apply_ruff(
        &mut self,
        ed: &Entity<Editor>,
        path: &Path,
        text: &str,
        (action, selection): (keymap::Action, bool),
        result: Result<String, String>,
        cx: &mut Context<Self>,
    ) {
        let (reformat, cleanup) = (action == keymap::Action::ReformatCode, action == keymap::Action::CodeCleanup);
        let what = if selection { tr("Reformatted the selected lines") } else { tr("Reformatted the file") };
        match result {
            Ok(out) if out.is_empty() && !text.is_empty() => self.status = tr("ruff returned nothing; the file was not changed").into(),
            Ok(out) => {
                let changed = out.replace("\r\n", "\n") != text.replace("\r\n", "\n");
                if changed {
                    history::record(path, &text.replace("\r\n", "\n"), history::Label::BeforeReformat);
                    ed.update(cx, |e, cx| e.replace_all_text(&out, cx));
                }
                if cleanup {
                    self.status = if changed { tr("Code Cleanup: applied ruff's fixes").into() } else { tr("Code Cleanup: nothing to fix").into() };
                } else if reformat {
                    self.status = if changed { format!("{what} (ruff)") } else { tr("No changes: the code is already formatted").into() };
                } else {
                    // What Optimize Imports did is reported in a balloon.
                    let msg = lint::imports_summary(text, &out);
                    self.status = msg.clone();
                    self.show_toast(msg, false, cx);
                }
            }
            Err(e) => self.show_toast(format!("ruff: {e}"), true, cx),
        }
        cx.notify();
    }
}

/// How a file other than Python is reformatted, in order: Biome when the project
/// uses it, Prettier when the project has it, Biome when Settings turns it on everywhere,
/// then TypeScript's server for JS / TS, then Litebrisk IDE's own formatter for the type.
enum Reformatter {
    Biome(PathBuf),
    Prettier(PathBuf, PathBuf),
    TypeScript,
    Builtin(format::Kind),
    /// Minify JSON, Sort JSON Keys.
    Json(bigfile::reformat::What),
}

fn reformatter(path: &Path, root: &Path) -> Option<Reformatter> {
    use lsp::biome;
    let with_biome = || biome::supports(path).then(|| biome::find(root)).flatten().map(Reformatter::Biome);
    if biome::in_use(root) {
        if let Some(b) = with_biome() {
            return Some(b);
        }
    }
    if lint::prettier::supports(path) {
        if let (Some(script), Some(node)) = (lint::prettier::find(path, root), run::node::on_path("node")) {
            return Some(Reformatter::Prettier(node, script));
        }
    }
    if settings::biome_everywhere() {
        if let Some(b) = with_biome() {
            return Some(b);
        }
    }
    if super::ts_ui::is_ts_path(path) {
        return Some(Reformatter::TypeScript);
    }
    format::Kind::of(path).map(Reformatter::Builtin)
}

fn json_text(text: &str, what: &bigfile::reformat::What) -> Result<String, String> {
    use bigfile::reformat::{run, Failed};
    match run(&text::TextRope::from_str(text), what, "\n", &[], &bigfile::Job::default()) {
        Ok((new, _)) => Ok(new.to_string()),
        Err(Failed::At(at, e)) => {
            let before = &text[..text.floor_char_boundary(at)];
            let (line, column) = (before.matches('\n').count() + 1, before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1);
            Err(trf("line {line}, column {column}: {error}", &[("line", &line.to_string()), ("column", &column.to_string()), ("error", &e)]))
        }
        Err(Failed::Message(e)) => Err(e),
        // Only a job somebody can cancel is cancelled, and JSON has no size limit.
        Err(Failed::Cancelled | Failed::TooLarge) => Err(tr("cancelled").into()),
    }
}

/// The text reformatted off the UI thread, without the TypeScript server (Actions on Save).
fn reformat_offline(how: &Reformatter, root: &Path, path: &Path, text: &str, unit: &str) -> Option<Result<String, String>> {
    Some(match how {
        Reformatter::Biome(exe) => lsp::biome::format(exe, root, path, text),
        Reformatter::Prettier(node, script) => lint::prettier::format(node, script, root, path, text),
        Reformatter::Builtin(kind) => format::format(*kind, &text.replace("\r\n", "\n"), unit),
        Reformatter::Json(what) => json_text(text, what),
        Reformatter::TypeScript => return None,
    })
}

impl Workspace {
    /// Ctrl+Alt+L on a file that is not Python: the whole file, by `reformatter`. A text the
    /// formatter cannot parse stays as it is, with the reason in the status bar.
    fn reformat_other(&mut self, ed: Entity<Editor>, path: PathBuf, cx: &mut Context<Self>) {
        let Some(how) = reformatter(&path, &self.root) else {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("these");
            self.status = trf("Reformat Code: no formatter for .{ext} files", &[("ext", ext)]);
            cx.notify();
            return;
        };
        self.reformat_with(ed, path, how, cx);
    }

    pub(super) fn reformat_json(&mut self, ed: Entity<Editor>, path: PathBuf, what: bigfile::reformat::What, cx: &mut Context<Self>) {
        self.reformat_with(ed, path, Reformatter::Json(what), cx);
    }

    fn reformat_with(&mut self, ed: Entity<Editor>, path: PathBuf, how: Reformatter, cx: &mut Context<Self>) {
        let (text, version, unit) = {
            let e = ed.read(cx);
            (e.text_string(), e.buffer.version(), e.buffer.indent_unit.clone())
        };
        let by = match &how {
            Reformatter::Biome(_) => "Biome",
            Reformatter::Prettier(..) => "Prettier",
            Reformatter::TypeScript => "TypeScript",
            Reformatter::Builtin(_) | Reformatter::Json(_) => "",
        };
        let task: gpui::Task<Result<String, String>> = match how {
            Reformatter::TypeScript => {
                self.ensure_ts(cx);
                let ready = self.lsp.ts.state == super::lsp_ui::TyState::Ready;
                let Some(server) = ready.then(|| self.ty_sync(&path, version, &text)).flatten() else {
                    self.status =
                        tr("Reformat Code for JavaScript and TypeScript needs Prettier in the project or TypeScript's language server, which is not running yet")
                            .into();
                    cx.notify();
                    return;
                };
                let tab = unit.chars().count().max(1);
                let request = server.formatting(&path, if unit == "\t" { 4 } else { tab }, unit != "\t");
                let before = text.replace("\r\n", "\n");
                cx.background_executor().spawn(async move { request.await.map(|edits| lint::apply_edits(&before, &edits)) })
            }
            how => {
                let (root, p, t) = (self.root.clone(), path.clone(), text.clone());
                cx.background_executor().spawn(async move { reformat_offline(&how, &root, &p, &t, &unit).unwrap_or(Ok(t)) })
            }
        };
        self.status = tr("Reformatting…").into();
        cx.notify();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            // What changes is found here as well: comparing two long texts takes a while.
            let (before, result) = bg
                .spawn(async move {
                    let before = text.replace("\r\n", "\n");
                    let result = result.map(|out| {
                        let empty = out.is_empty() && !before.trim().is_empty();
                        (!empty).then(|| text::diff_edits(&before, &out.replace("\r\n", "\n")))
                    });
                    (before, result)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let by = if by.is_empty() { String::new() } else { format!(" ({by})") };
                this.status = match result {
                    // Typed into meanwhile: the result is for an older text.
                    _ if ed.read(cx).buffer.version() != version => tr("Reformat Code: the file changed meanwhile; run it again").into(),
                    Ok(None) => trf("Reformat Code{by}: nothing came back; the file was not changed", &[("by", &by)]),
                    Ok(Some(edits)) if edits.is_empty() => tr("No changes: the code is already formatted").into(),
                    Ok(Some(edits)) => {
                        history::record_later(path, before, history::Label::BeforeReformat);
                        ed.update(cx, |e, cx| {
                            e.buffer.replace_ranges(edits);
                            cx.notify();
                        });
                        trf("Reformatted the file{by}", &[("by", &by)])
                    }
                    Err(e) => trf("Reformat Code{by}: {error}; the file was not changed", &[("by", &by), ("error", &e)]),
                };
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_class_of_a_called_name() {
        let hover = |code: &str| format!("```python\n{code}\n```\n---\nDocs");
        assert_eq!(class_name(&hover("class str(object: object = \"\")")).as_deref(), Some("str"));
        assert_eq!(class_name(&hover("class list[_T](iterable: Iterable[_T], /)")).as_deref(), Some("list"));
        assert_eq!(class_name(&hover("x: int")), None);
        assert_eq!(class_name(&hover("def classify() -> int")), None);
        assert_eq!(class_name(""), None);
    }

    #[test]
    fn builtin_reformat_keeps_blank_lines() {
        let (root, path) = (Path::new("."), Path::new("a.css"));
        for text in ["a { color: red; }\n\nb { color: blue; }\n", "a { color: red; }\r\n\r\nb { color: blue; }\r\n"] {
            let out = reformat_offline(&Reformatter::Builtin(format::Kind::Css), root, path, text, "    ").unwrap().unwrap();
            assert!(out.contains("}\n\nb"), "blank line lost: {out:?}");
        }
        let toml = "[a]\nx=1\n\n[b]\ny=2\n";
        let out = reformat_offline(&Reformatter::Builtin(format::Kind::Toml), root, Path::new("a.toml"), toml, "    ").unwrap().unwrap();
        assert!(out.contains("\n\n[b]"), "blank line lost: {out:?}");
    }

    /// A string literal that is nothing but line breaks is how C1 got in: an escaped `"\r\n"`
    /// expanded by a script into real line breaks. No source file may carry one.
    #[test]
    fn no_literal_made_of_raw_line_breaks() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut bad = Vec::new();
        let mut stack = vec![crates.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = entry.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|e| e == "rs") {
                    let s = std::fs::read_to_string(&p).unwrap_or_default();
                    let lines: Vec<&str> = s.lines().map(str::trim).collect();
                    // A line that is a lone `"`, then only blank lines, then a line that
                    // starts with `"`: the literal between them holds nothing but line breaks.
                    let found = lines
                        .iter()
                        .enumerate()
                        .any(|(i, l)| *l == "\"" && lines[i + 1..].iter().find(|l| !l.is_empty()).is_some_and(|next| next.starts_with('"')));
                    if found {
                        bad.push(p);
                    }
                }
            }
        }
        assert!(bad.is_empty(), "string literals made of raw line breaks in {bad:?}");
    }
}
