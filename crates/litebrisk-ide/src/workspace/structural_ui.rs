//! Edit › Find › Search Structurally… and Replace Structurally…: Python code found by its shape
//! (`syntax::pattern`) in the whole project (`index::structural`). The dialog has ready
//! templates; what is found goes to the Find window, and from there a replacement is previewed
//! and applied, all of it or the selected rows.

use super::find_ui::{Change, ReplaceOutcome};
use super::git_merge_ui::dialog_frame;
use super::{BottomTool, Workspace};
use crate::diff_view::DiffView;
use crate::editor::Editor;
use crate::theme::{ui_px, Theme};
use crate::ui_kit;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, AnyElement, Context, Entity, FocusHandle, Focusable, KeyDownEvent, Window};
use i18n::{mark, tr, trf};
use index::structural::{self, Found};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use syntax::pattern::{Left, Pattern, PatternError, Replacement};

/// Matches shown at most; a replacement needs all of them.
const LIMIT: usize = 10_000;
/// How often the count of files read is shown.
const TICK: Duration = Duration::from_millis(200);

struct Template {
    name: &'static str,
    pattern: &'static str,
    conditions: &'static str,
    with: &'static str,
}

const TEMPLATES: [Template; 10] = [
    Template { name: mark("open() without with"), pattern: "$file$ = open($args+$)", conditions: "not inside with header", with: "" },
    Template { name: mark("Comparison with None"), pattern: "$x$ == None", conditions: "", with: "$x$ is None" },
    Template { name: mark("Exception that is ignored"), pattern: "try:\n    $body+$\nexcept $error$:\n    pass", conditions: "", with: "with contextlib.suppress($error$):\n    $body$" },
    Template { name: mark("get() with None"), pattern: "$d$.get($key$, None)", conditions: "", with: "$d$.get($key$)" },
    Template { name: mark("Type compared with =="), pattern: "type($x$) == $type$", conditions: "$type$ is name", with: "isinstance($x$, $type$)" },
    Template { name: mark("Length compared with 0"), pattern: "len($x$) == 0", conditions: "", with: "not $x$" },
    Template { name: mark("Default value that is shared"), pattern: "def $name$($a*$, $p$=$value$, $b*$):\n    $body+$", conditions: "$value$ matches ^(\\[|\\{|list\\(|dict\\(|set\\()", with: "" },
    Template { name: mark("Request without a timeout"), pattern: "requests.get($args+$)", conditions: "$args$ not matches \\btimeout\\s*=", with: "requests.get($args$, timeout=10)" },
    Template { name: mark("print() to a logger"), pattern: "print($text$)", conditions: "$text$ is string", with: "logger.info($text$)" },
    Template { name: mark("Loop over indexes"), pattern: "for $i$ in range(len($items$)):\n    $body+$", conditions: "$i$ is name", with: "" },
];

/// What the dialog was closed with, to open it again.
#[derive(Clone, Default, PartialEq)]
struct Input {
    replace: bool,
    pattern: String,
    conditions: String,
    with: String,
}

/// The matches in the Find window: how to look for them again, and how to replace them.
pub(super) struct Hits {
    input: Input,
    pattern: Arc<Pattern>,
    with: Option<Arc<Replacement>>,
    found: Arc<Found>,
}

struct Running {
    cancel: Arc<AtomicBool>,
    done: Arc<AtomicUsize>,
}

pub(super) struct StructuralDialog {
    /// Replace Structurally was asked for.
    asked: bool,
    /// There is a field for the replacement: not for a template that only finds.
    replace: bool,
    pattern: Entity<Editor>,
    conditions: Entity<Editor>,
    with: Entity<Editor>,
    /// A search going on.
    running: Option<Running>,
    /// What is wrong with what was written, or that nothing was found.
    message: Option<(String, bool)>,
    back: Option<FocusHandle>,
}

impl Drop for StructuralDialog {
    fn drop(&mut self) {
        self.stop();
    }
}

impl StructuralDialog {
    pub(super) fn fields(&self) -> Vec<Entity<Editor>> {
        let mut all = vec![self.pattern.clone(), self.conditions.clone()];
        if self.replace {
            all.push(self.with.clone());
        }
        all
    }

    fn input(&self, cx: &gpui::App) -> Input {
        let text = |e: &Entity<Editor>| e.read(cx).text_string();
        Input { replace: self.replace, pattern: text(&self.pattern), conditions: text(&self.conditions), with: text(&self.with) }
    }

    fn stop(&mut self) {
        if let Some(r) = self.running.take() {
            r.cancel.store(true, Ordering::Relaxed);
        }
    }
}

fn error_text(e: &PatternError) -> String {
    let named = |text, name: &String| trf(text, &[("name", name)]);
    match e {
        PatternError::Empty => tr("Write the code to look for").into(),
        PatternError::TooLong => tr("The pattern is too long").into(),
        PatternError::Syntax(line) => trf("Line {n} is not Python code", &[("n", &line.to_string())]),
        PatternError::TooBroad => tr("This would match any code: add something to look for").into(),
        PatternError::InString(name) => named("${name}$ is inside a string: a placeholder stands for a whole string", name),
        PatternError::Mixed(name) => named("${name}$ stands for one thing in one place and for several in another", name),
        PatternError::TooManyLists => tr("Two placeholders with * or + at most may stand in one list").into(),
        PatternError::Unknown(name) => named("The pattern has no ${name}$", name),
        PatternError::Condition(line) => trf("This condition is not understood: {line}", &[("line", line)]),
    }
}

fn left_text(l: &Left) -> &'static str {
    match l {
        Left::Expression => mark("it is a part of an expression"),
        Left::NotAlone => mark("other code is on the same line"),
        Left::Comment => mark("a comment inside it would be lost"),
        Left::Broken => mark("the file has syntax errors"),
        Left::WouldBreak => mark("the code would not be correct"),
    }
}

fn compile(i: &Input) -> Result<(Pattern, Option<Replacement>), String> {
    let pattern = Pattern::new(&i.pattern, &i.conditions).map_err(|e| error_text(&e))?;
    let with = i.replace.then(|| Replacement::new(&i.with, &pattern)).transpose().map_err(|e| format!("{}: {}", tr("Replacement"), error_text(&e)))?;
    Ok((pattern, with))
}

fn change(text: &str, mark: u64, pattern: &Pattern, with: &Replacement, chosen: Option<&HashSet<usize>>) -> Change {
    match structural::replace(text, mark, pattern, with, chosen) {
        Some(r) => Change { text: (r.done > 0).then(|| r.apply(text)), occurrences: r.done, stale: false, left: r.left.iter().map(|l| left_text(&l.1)).collect() },
        None => Change { stale: true, ..Default::default() },
    }
}

impl Workspace {
    /// Search Structurally…, Replace Structurally…: with what the dialog had last, else with the
    /// selection of the editor.
    pub(super) fn open_structural(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let last = self.find.window.as_ref().and_then(|w| w.structural.as_ref()).map(|h| h.input.clone());
        let selected = self.python_editor(window, cx).and_then(|ed| {
            let e = ed.read(cx);
            let range = e.buffer.primary().range();
            Some(super::script_cells_ui::dedent(&e.buffer.slice(range))).filter(|s| !s.trim().is_empty())
        });
        let input = match selected {
            Some(pattern) => Input { replace, pattern, ..Default::default() },
            None => Input { replace, ..last.unwrap_or_default() },
        };
        self.show_structural(input, window, cx);
    }

    /// The Find window's ↻. False when it does not show a search by structure.
    pub(super) fn reopen_structural(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(input) = self.find.window.as_ref().and_then(|w| w.structural.as_ref()).map(|h| h.input.clone()) else { return false };
        self.show_structural(input, window, cx);
        true
    }

    fn show_structural(&mut self, i: Input, window: &mut Window, cx: &mut Context<Self>) {
        let mut field = |text: &str, python: bool| {
            cx.new(|cx| {
                let mut e = Editor::scratch(text, cx);
                e.set_language(python.then_some(syntax::Lang::Python));
                e
            })
        };
        let d = StructuralDialog { asked: i.replace, replace: i.replace, pattern: field(&i.pattern, true), conditions: field(&i.conditions, false), with: field(&i.with, true), running: None, message: None, back: window.focused(cx) };
        window.focus(&d.pattern.read(cx).focus_handle(cx));
        self.structural = Some(d);
        cx.notify();
    }

    fn close_structural(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.structural.take() else { return };
        match &d.back {
            Some(f) => window.focus(f),
            None => self.focus_editor(window, cx),
        }
        cx.notify();
    }

    fn use_template(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(d), Some(t)) = (self.structural.as_mut(), TEMPLATES.get(i)) else { return };
        d.stop();
        d.replace = d.asked && !t.with.is_empty();
        d.message = (d.asked && !d.replace).then(|| (tr("This one is only for searching: what is right instead depends on the code").to_string(), false));
        window.focus(&d.pattern.read(cx).focus_handle(cx));
        for (e, text) in [(&d.pattern, t.pattern), (&d.conditions, t.conditions), (&d.with, t.with)] {
            e.update(cx, |e, cx| e.replace_all_text(text, cx));
        }
        cx.notify();
    }

    /// Find: looks through the project in the background and shows what there is.
    pub(super) fn run_structural(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.structural.as_ref().filter(|d| d.running.is_none()).map(|d| d.input(cx)) else { return };
        let running = Running { cancel: Arc::default(), done: Arc::default() };
        let (cancel, done) = (running.cancel.clone(), running.done.clone());
        let compiled = compile(&input);
        let Some(d) = self.structural.as_mut() else { return };
        let (pattern, with) = match compiled {
            Ok((p, w)) => (Arc::new(p), w.map(Arc::new)),
            Err(e) => {
                d.message = Some((e, true));
                return cx.notify();
            }
        };
        d.message = None;
        d.running = Some(running);
        let task = self.find_structure(pattern.clone(), cancel.clone(), done, cx);
        cx.spawn_in(window, async move |this, cx| {
            let (files, found) = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(d) = this.structural.as_mut().filter(|d| d.running.as_ref().is_some_and(|r| Arc::ptr_eq(&r.cancel, &cancel))) else { return };
                d.running = None;
                cx.notify();
                if found.results.matches.is_empty() {
                    d.message = Some((trf("Nothing found in {n} Python files", &[("n", &found.results.files_searched.to_string())]), false));
                    return;
                }
                this.structural = None;
                this.show_hits(files, Hits { input, pattern, with, found: Arc::new(found) }, window, cx);
            });
        })
        .detach();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(TICK).await;
            let going = this.update(cx, |t, cx| {
                cx.notify();
                t.structural.as_ref().is_some_and(|d| d.running.is_some())
            });
            if !going.unwrap_or(false) {
                break;
            }
        })
        .detach();
        cx.notify();
    }

    fn find_structure(&self, pattern: Arc<Pattern>, cancel: Arc<AtomicBool>, done: Arc<AtomicUsize>, cx: &mut Context<Self>) -> gpui::Task<(Arc<project::FileList>, Found)> {
        let (root, files) = (self.root.clone(), self.files.clone());
        let texts: HashMap<String, String> = self
            .editors()
            .filter_map(|e| {
                let e = e.read(cx);
                let path = e.path.as_ref().filter(|p| e.buffer.is_dirty() && p.starts_with(&root))?;
                Some((run::relativize(&root, path), e.text_string()))
            })
            .collect();
        cx.background_executor().spawn(async move {
            let files = files.unwrap_or_else(|| Arc::new(project::FileList::scan(&root)));
            let found = structural::find(&files, &texts, &pattern, |_| true, LIMIT, &cancel, &done);
            (files, found)
        })
    }

    fn show_hits(&mut self, files: Arc<project::FileList>, hits: Hits, window: &mut Window, cx: &mut Context<Self>) {
        let first = hits.input.pattern.trim().lines().next().unwrap_or_default().to_string();
        let title = trf("Structure “{query}” in Project", &[("query", &first)]);
        let results = Arc::new(hits.found.results.clone());
        self.show_in_find_window(title, files, results, Some(hits), window, cx);
    }

    /// Preview, Replace Selected and Replace All over matches with a replacement.
    pub(super) fn render_structural_buttons(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let hits = self.find.window.as_ref()?.structural.as_ref()?;
        if hits.with.is_none() || hits.found.results.matches.is_empty() {
            return None;
        }
        let idle = !self.find.replace_running();
        let button = |id, label, primary| ui_kit::button(id, label, idle, primary);
        Some(
            div()
                .flex()
                .gap(px(6.))
                .child(button("fw-st-preview", tr("Preview"), false).when(idle, |b| b.on_click(cx.listener(|this, _, w, cx| this.preview_structural(w, cx)))))
                .child(button("fw-st-one", tr("Replace Selected"), false).when(idle, |b| b.on_click(cx.listener(|this, _, w, cx| this.replace_structural(false, w, cx)))))
                .child(button("fw-st-all", tr("Replace All"), true).when(idle, |b| b.on_click(cx.listener(|this, _, w, cx| this.replace_structural(true, w, cx)))))
                .into_any_element(),
        )
    }

    /// The file of the selected row as it is and as Replace All leaves it.
    pub(super) fn preview_structural(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(w) = self.find.window.as_ref() else { return };
        let (Some(h), Some(&i)) = (w.structural.as_ref(), w.selected_matches().first()) else { return };
        let Some(with) = h.with.clone() else { return };
        let file = h.found.results.matches[i].file;
        let rel = w.files().files[file].clone();
        let path = w.files().root.join(&rel);
        let (pattern, mark) = (h.pattern.clone(), h.found.marks.get(&file).copied().unwrap_or_default());
        let open = self.editors().find(|e| e.read(cx).path.as_ref() == Some(&path)).map(|e| e.read(cx).text_string());
        let read = path.clone();
        let task = cx.background_executor().spawn(async move {
            let text = open.or_else(|| search::read_text(&read)).unwrap_or_default().replace("\r\n", "\n");
            let c = change(&text, mark, &pattern, &with, None);
            (text, c)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (before, c) = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let out = ReplaceOutcome { left: count(c.left), changed: if c.stale { vec![rel.clone()] } else { Vec::new() }, ..Default::default() };
                let Some(after) = c.text else { return this.show_toast(out.message().0, true, cx) };
                let name = rel.rsplit('/').next().unwrap_or(&rel);
                let label = tr("After Replace All");
                let view = cx.new(|cx| DiffView::new(format!("{name} ({label})"), Some(path), tr("Now").into(), &before, label.into(), &after, cx));
                this.open_diff(view, window, cx);
            });
        })
        .detach();
    }

    /// Replaces all matches, or those of the selected row, and looks for what is left.
    pub(super) fn replace_structural(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(w) = self.find.window.as_ref() else { return };
        let Some((h, with)) = w.structural.as_ref().and_then(|h| Some((h, h.with.clone()?))) else { return };
        if all && h.found.results.truncated {
            return self.show_toast(trf("More than {n} matches: narrow the search before replacing", &[("n", &LIMIT.to_string())]), true, cx);
        }
        if self.find.replace_running() {
            return self.show_toast(tr("Replace All is still running: wait for it, or cancel it in the status bar").into(), true, cx);
        }
        let mut chosen: BTreeMap<usize, HashSet<usize>> = BTreeMap::new();
        for i in if all { (0..h.found.results.matches.len()).collect() } else { w.selected_matches() } {
            chosen.entry(h.found.results.matches[i].file).or_default();
        }
        if !all {
            for i in w.selected_matches() {
                chosen.entry(h.found.results.matches[i].file).or_default().insert(h.found.ordinal(i));
            }
        }
        let (files, pattern, found) = (w.files().clone(), h.pattern.clone(), h.found.clone());
        let editors = self.file_editors(cx);
        let mut out = ReplaceOutcome::default();
        let mut closed: Vec<(PathBuf, String)> = Vec::new();
        let mut jobs: Vec<(u64, Option<HashSet<usize>>)> = Vec::new();
        for (file, set) in chosen {
            let (name, path) = (files.files[file].clone(), files.root.join(&files.files[file]));
            let mark = found.marks.get(&file).copied().unwrap_or_default();
            let set = (!all).then_some(set);
            let Some(ed) = editors.iter().find(|e| e.read(cx).path.as_ref() == Some(&path)) else {
                closed.push((path, name));
                jobs.push((mark, set));
                continue;
            };
            // Changed in the editor: one Undo takes it back.
            let text = ed.read(cx).text_string();
            let c = change(&text, mark, &pattern, &with, set.as_ref());
            for (why, n) in count(c.left) {
                *out.left.entry(why).or_default() += n;
            }
            if c.stale {
                out.changed.push(name);
            } else if let Some(new) = c.text {
                ed.update(cx, |e, cx| e.replace_all_text(&new, cx));
                out.occurrences += c.occurrences;
                out.files += 1;
            }
        }
        let work = move |i: usize, text: &str| {
            let (mark, set) = &jobs[i];
            change(text, *mark, &pattern, &with, set.as_ref())
        };
        self.replace_closed(closed, work, out, |this, window, cx| this.refresh_hits(window, cx), window, cx);
    }

    /// The matches as the files are now, in the window that shows them.
    fn refresh_hits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(h) = self.find.window.as_ref().and_then(|w| w.structural.as_ref()) else { return };
        let (input, pattern, with, shown) = (h.input.clone(), h.pattern.clone(), h.with.clone(), h.found.clone());
        let task = self.find_structure(pattern.clone(), Arc::default(), Arc::default(), cx);
        cx.spawn_in(window, async move |this, cx| {
            let (files, found) = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Another search is shown by now.
                let same = this.find.window.as_ref().and_then(|w| w.structural.as_ref()).is_some_and(|h| Arc::ptr_eq(&h.found, &shown));
                if same {
                    let focused = this.find_window_focused(window);
                    let before = window.focused(cx);
                    let bottom = this.bottom;
                    this.show_hits(files, Hits { input, pattern, with, found: Arc::new(found) }, window, cx);
                    this.bottom = bottom.or(Some(BottomTool::Find));
                    if let Some(f) = before.filter(|_| !focused) {
                        window.focus(&f);
                    }
                }
            });
        })
        .detach();
    }

    /// Keys while the dialog is open; the rest go to the focused field.
    pub(super) fn structural_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.structural.as_mut() else { return false };
        let k = &e.keystroke;
        let fields = d.fields();
        let at = fields.iter().position(|f| f.read(cx).focus_handle(cx).is_focused(window));
        match k.key.as_str() {
            "enter" if k.modifiers.control => self.run_structural(window, cx),
            "escape" if d.running.is_some() => {
                d.stop();
                d.message = Some((tr("Cancelled").into(), false));
                cx.notify();
            }
            "escape" => self.close_structural(window, cx),
            // Tab alone indents the code.
            "tab" if k.modifiers.control => {
                let step = if k.modifiers.shift { fields.len() - 1 } else { 1 };
                window.focus(&fields[at.map_or(0, |i| (i + step) % fields.len())].read(cx).focus_handle(cx));
                cx.notify();
            }
            _ => return at.is_none(),
        }
        true
    }

    pub(super) fn render_structural(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.structural.as_ref()?;
        let label = |text: &'static str| div().pb(px(3.)).text_size(ui_px(12.)).text_color(Theme::text_muted()).child(text);
        let field = |name: &'static str, e: &Entity<Editor>, hint: &'static str, h: f32| {
            let focused = e.read(cx).focus_handle(cx).is_focused(window);
            div().flex().flex_col().child(label(name)).child(ui_kit::text_area(e, hint, focused, cx).h(ui_px(h)))
        };
        let templates = TEMPLATES.iter().enumerate().map(|(i, t)| {
            div()
                .id(("structural-template", i))
                .flex_none()
                .px(px(8.))
                .py(px(3.))
                .rounded(px(5.))
                .cursor_pointer()
                .hover(|s| s.bg(Theme::hover_row()))
                .one_line()
                .child(tr(t.name))
                .on_click(cx.listener(move |this, _, w, cx| this.use_template(i, w, cx)))
        });
        let running = d.running.as_ref().map(|r| r.done.load(Ordering::Relaxed));
        let status = match (&running, &d.message) {
            (Some(n), _) => div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(super::packages_ui::spinner("structural-spin"))
                .child(div().text_color(Theme::text_muted()).child(trf("Files read: {n}", &[("n", &n.to_string())]))),
            (None, Some((m, bad))) => div().text_color(if *bad { Theme::error() } else { Theme::text() }).child(m.clone()),
            (None, None) => div().text_color(Theme::text_dim()).child(tr("$x$ is any one thing, $x*$ any number of them, $x+$ one or more; the same name is the same code")),
        };
        let busy = running.is_some();
        let stop = cx.listener(|this, _, window, cx| match this.structural.as_mut().filter(|d| d.running.is_some()) {
            Some(d) => {
                d.stop();
                cx.notify();
            }
            None => this.close_structural(window, cx),
        });
        let title = if d.replace { tr("Replace Structurally") } else { tr("Search Structurally") };
        let fields = div()
            .id("structural-fields")
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(field(tr("Python code to find"), &d.pattern, "open($path$)", 92.))
            .child(field(tr("Conditions, one on a line"), &d.conditions, "not inside with", 66.))
            .when(d.replace, |f| f.child(field(tr("Replace with (nothing: delete the statement)"), &d.with, "", 92.)))
            .child(div().min_h(ui_px(34.)).text_size(ui_px(12.5)).child(status));
        let body = dialog_frame("structural", 800., title)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .gap(px(14.))
                    .child(
                        div()
                            .w(ui_px(200.))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .child(label(tr("Templates")))
                            .child(div().id("structural-templates").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().text_size(ui_px(12.5)).children(templates)),
                    )
                    .child(fields),
            )
            .child(
                div()
                    .pt(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().one_line().text_size(ui_px(11.5)).text_color(Theme::text_dim()).child(tr("Ctrl+Enter find · Ctrl+Tab next field · Esc close")))
                    .child(ui_kit::button("structural-cancel", if busy { tr("Stop") } else { tr("Close") }, true, false).on_click(stop))
                    .child(ui_kit::button("structural-find", tr("Find"), !busy, true).when(!busy, |b| b.on_click(cx.listener(|this, _, w, cx| this.run_structural(w, cx))))),
            );
        Some(div().absolute().top_0().left_0().size_full().flex().justify_center().items_start().pt(px(30.)).occlude().child(body).into_any_element())
    }
}

fn count(left: Vec<&'static str>) -> BTreeMap<&'static str, usize> {
    let mut out = BTreeMap::new();
    for why in left {
        *out.entry(why).or_default() += 1;
    }
    out
}

/// For smokes.
#[cfg(feature = "smoke")]
impl Workspace {
    pub(super) fn structural_set(&mut self, replace: bool, texts: [&str; 3], window: &mut Window, cx: &mut Context<Self>) {
        let [pattern, conditions, with] = texts.map(String::from);
        self.show_structural(Input { replace, pattern, conditions, with }, window, cx);
        self.run_structural(window, cx);
    }

    /// The dialog's message; None while it searches or when it is closed.
    pub(super) fn structural_message(&self) -> Option<String> {
        self.structural.as_ref()?.message.as_ref().map(|m| m.0.clone())
    }

    pub(super) fn structural_busy(&self) -> bool {
        self.structural.as_ref().is_some_and(|d| d.running.is_some()) || self.find.replace_running()
    }

    /// `file:line` of the matches in the Find window, from 1.
    pub(super) fn structural_hits(&self) -> Option<Vec<String>> {
        let w = self.find.window.as_ref()?;
        let h = w.structural.as_ref()?;
        Some(h.found.results.matches.iter().map(|m| format!("{}:{}", w.files().files[m.file], m.line + 1)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_template_is_right() {
        for t in &TEMPLATES {
            let i = Input { replace: !t.with.is_empty(), pattern: t.pattern.into(), conditions: t.conditions.into(), with: t.with.into() };
            assert_eq!(compile(&i).err(), None, "{}", t.name);
        }
    }

    #[test]
    fn templates_do_what_they_say() {
        let run = |name: &str, text: &str| {
            let t = TEMPLATES.iter().find(|t| t.name == name).unwrap();
            let i = Input { replace: true, pattern: t.pattern.into(), conditions: t.conditions.into(), with: t.with.into() };
            let (p, w) = compile(&i).unwrap();
            change(text, structural::text_mark(text), &p, &w.unwrap(), None).text
        };
        assert_eq!(run("Exception that is ignored", "try:\n    a()\n    b()\nexcept (A, B):\n    pass\n").unwrap(), "with contextlib.suppress((A, B)):\n    a()\n    b()\n");
        assert_eq!(run("Request without a timeout", "requests.get(u, timeout=3)\nrequests.get(u)\n").unwrap(), "requests.get(u, timeout=3)\nrequests.get(u, timeout=10)\n");
        assert_eq!(run("Type compared with ==", "if type(a) == int: pass\n").unwrap(), "if isinstance(a, int): pass\n");
        assert_eq!(run("Comparison with None", "a is None\n"), None);
    }

    #[test]
    fn errors_in_words() {
        let bad = |pattern: &str, with: &str| compile(&Input { replace: true, pattern: pattern.into(), with: with.into(), ..Default::default() }).err().unwrap();
        assert_eq!(bad("f($x$", "g()"), "Line 1 is not Python code");
        assert_eq!(bad("f($x$)", "g($y$)"), "Replacement: The pattern has no $y$");
    }
}
