//! Find in Files (Ctrl+Shift+F) / Replace in Files (Ctrl+Shift+R) popup and the Find tool window
//! (Alt+3, or Ctrl+Enter from the popup). Searches run in the background, restart on every
//! keystroke (debounced), and are cancelled when superseded.

use super::safe_refactor_ui::Place;
use super::*;
use crate::theme::ui_px;
use search::{Match, Options, Query, Results};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

mod replace;
pub(super) use replace::{ReplaceOutcome, Rewritten};
mod tree;

const LIMIT: usize = 10_000;
const ROW_H: f32 = 24.0;
const PREVIEW_CONTEXT: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Query,
    Replace,
    Mask,
}

pub struct FindWindow {
    title: String,
    files: Arc<FileList>,
    results: Arc<Results>,
    rows: Vec<WRow>,
    selected: usize,
    scroll: UniformListScrollHandle,
    bar: crate::scrollbar::BarState,
    pub focus: FocusHandle,
    /// Find Usages: each match's index in `tree::USAGE_GROUPS`; empty for a text search.
    group_of: Vec<u8>,
    /// Search Structurally: what was looked for, and what replaces it.
    pub(super) structural: Option<super::structural_ui::Hits>,
    /// Why each match is only a possible usage; empty when all are certain.
    why: Vec<Option<String>>,
    /// A refactoring's preview: whether each match is to be changed; empty without boxes.
    ticked: Vec<bool>,
    /// What a preview warns about, above the list.
    notes: Vec<String>,
    /// Folded nodes: `(group, file)`, `(group, usize::MAX)` for a whole group.
    collapsed: std::collections::HashSet<(u8, usize)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WRow {
    /// Usage group, number of usages.
    Group(u8, usize),
    /// Group, file, number of matches.
    File(u8, usize, usize),
    Match(usize),
}

pub struct Find {
    pub open: bool,
    replace_mode: bool,
    opts: Options,
    replace: String,
    mask_on: bool,
    field: Field,
    /// Prefilled text is "selected": the first typed char replaces it.
    seed_selected: bool,
    files: Option<Arc<FileList>>,
    results: Arc<Results>,
    selected: usize,
    error: Option<String>,
    searching: bool,
    took: Duration,
    gen: u64,
    cancel: Arc<AtomicBool>,
    scroll: UniformListScrollHandle,
    bar: crate::scrollbar::BarState,
    preview: Option<(usize, Arc<Vec<String>>)>,
    confirm_replace: bool,
    pub window: Option<FindWindow>,
    /// Find in Directory: only files under this folder (relative, '/' separators, ending in
    /// '/'); None searches the whole project.
    dir: Option<String>,
    /// Replace All writing files without an editor in the background.
    replacing: Option<Replacing>,
    /// The query of `results`, for what each match becomes.
    query: Option<Arc<Query>>,
    /// Replace in Files: the matches of `results` the user unticked.
    unticked: std::collections::HashSet<usize>,
    /// Replace in Files: text files the search leaves out and why, while the popup is open.
    pub(super) unsearched: Vec<String>,
    last_replace: Option<replace::LastReplace>,
}

/// A running Replace All in Files: the files without an editor, handled off the UI thread.
struct Replacing {
    /// Files handled so far, of `total`.
    done: Arc<AtomicUsize>,
    total: usize,
    /// Set by Cancel: the files not reached yet are left alone.
    cancel: Arc<AtomicBool>,
}

/// "1 file" or "{n} files", in the interface language.
fn files_text(n: usize) -> String {
    if n == 1 {
        tr("1 file").to_string()
    } else {
        trf("{n} files", &[("n", &n.to_string())])
    }
}

/// "1 match" or "{n} matches"; usages instead of matches for Find Usages.
fn matches_text(n: usize, usages: bool) -> String {
    match (n, usages) {
        (1, false) => tr("1 match").to_string(),
        (1, true) => tr("1 usage").to_string(),
        (_, false) => trf("{n} matches", &[("n", &n.to_string())]),
        (_, true) => trf("{n} usages", &[("n", &n.to_string())]),
    }
}

impl Find {
    /// Replace All in Files is writing files in the background.
    pub(super) fn replace_running(&self) -> bool {
        self.replacing.is_some()
    }
}

impl FindWindow {
    pub(super) fn files(&self) -> &Arc<FileList> {
        &self.files
    }

    /// The match of the selected row, or all of its file.
    pub(super) fn selected_matches(&self) -> Vec<usize> {
        match self.rows.get(self.selected) {
            Some(WRow::Match(i)) => vec![*i],
            Some(WRow::File(_, file, _)) => (0..self.results.matches.len()).filter(|i| self.results.matches[*i].file == *file).collect(),
            _ => Vec::new(),
        }
    }

    #[cfg(feature = "smoke")]
    pub fn rows_len(&self) -> usize {
        self.rows.len()
    }
}

impl Find {
    /// The results list (the scroll smoke points the wheel at its bounds).
    #[cfg(feature = "smoke")]
    pub(super) fn list_handle(&self) -> UniformListScrollHandle {
        self.scroll.clone()
    }

    pub fn new() -> Self {
        Self {
            open: false,
            replace_mode: false,
            opts: Options::default(),
            replace: String::new(),
            mask_on: false,
            field: Field::Query,
            seed_selected: false,
            files: None,
            results: Arc::new(Results::default()),
            selected: 0,
            error: None,
            searching: false,
            took: Duration::ZERO,
            gen: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            scroll: UniformListScrollHandle::new(),
            bar: Default::default(),
            preview: None,
            confirm_replace: false,
            dir: None,
            window: None,
            replacing: None,
            query: None,
            unticked: Default::default(),
            unsearched: Vec::new(),
            last_replace: None,
        }
    }

    fn effective_opts(&self) -> Options {
        let mut o = self.opts.clone();
        if !self.mask_on {
            o.file_mask.clear();
        }
        o
    }

    fn field_mut(&mut self) -> &mut String {
        match self.field {
            Field::Query => &mut self.opts.query,
            Field::Replace => &mut self.replace,
            Field::Mask => &mut self.opts.file_mask,
        }
    }

    #[cfg(feature = "smoke")]
    pub fn set_query_for_smoke(&mut self, q: &str) {
        self.opts.query = q.to_string();
    }

    #[cfg(feature = "smoke")]
    pub fn idle(&self) -> bool {
        !self.searching && self.error.is_none()
    }

    #[cfg(feature = "smoke")]
    pub fn summary(&self) -> String {
        format!(
            "{} matches in {} files (searched {}), {:.1?}, error={:?}",
            self.results.matches.len(),
            self.results.files_with_matches,
            self.results.files_searched,
            self.took,
            self.error
        )
    }

    fn rel(&self, m: &Match) -> &str {
        self.files.as_ref().map(|f| f.files[m.file].as_str()).unwrap_or("")
    }
}

fn split_rel(rel: &str) -> (&str, &str) {
    match rel.rsplit_once('/') {
        Some((d, n)) => (n, d),
        None => (rel, ""),
    }
}

/// A result line: leading whitespace trimmed, the match highlighted.
fn match_line(m: &Match) -> gpui::Div {
    match_line_as(m, None)
}

/// [`match_line`], and after the match what it becomes.
fn match_line_as(m: &Match, new: Option<String>) -> gpui::Div {
    let trimmed = m.text.len() - m.text.trim_start().len();
    let cut = trimmed.min(m.hl.start);
    let t = &m.text[cut..];
    let e = m.hl.end.saturating_sub(cut).min(t.len());
    let s = (m.hl.start - cut).min(e);
    let (s, e) = if t.is_char_boundary(s) && t.is_char_boundary(e) { (s, e) } else { (0, 0) };
    div()
        .flex()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .child(t[..s].to_string())
        .child(div().map(|d| if new.is_some() { d.bg(Theme::diff_deleted_word_bg()).line_through() } else { d.bg(Theme::search_hit()) }).rounded(px(2.)).child(t[s..e].to_string()))
        .children(new.filter(|n| !n.is_empty()).map(|n| div().bg(Theme::diff_added_word_bg()).rounded(px(2.)).child(n.replace('\n', "⏎"))))
        .child(t[e..].to_string())
}

impl Workspace {
    /// Find in Directory… (the Project view's folder menu): Find in Files limited to `dir`.
    pub(super) fn find_in_dir(&mut self, dir: &std::path::Path, window: &mut Window, cx: &mut Context<Self>) {
        let rel = dir.strip_prefix(&self.root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        self.find.open = false;
        self.open_find(false, window, cx);
        self.find.dir = (!rel.is_empty()).then(|| format!("{rel}/"));
        self.schedule_search(cx);
    }

    pub(super) fn open_find(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.open && self.find.replace_mode != replace {
            self.find.replace_mode = replace;
            self.find.field = if replace { Field::Replace } else { Field::Query };
            self.schedule_search(cx);
            cx.notify();
            return;
        }
        self.save_all(cx); // search what the user sees
                           // Files changed by other programs reach the index in the background; the search runs
                           // again when they change what it finds.
        if !self.find.open {
            self.ensure_text_index(super::text_index_ui::Refresh::Disk, cx);
        }
        // Ctrl+Shift+F searches the project; Find in Directory sets its folder after this.
        if !self.find.open {
            self.find.dir = None;
        }
        let seed = self.focused_editor(window, cx).and_then(|e| e.read(cx).search_seed());
        let f = &mut self.find;
        f.open = true;
        f.replace_mode = replace;
        f.field = Field::Query;
        f.confirm_replace = false;
        if let Some(s) = seed {
            f.opts.query = s;
        }
        f.seed_selected = !f.opts.query.is_empty();
        window.focus(&self.focus);
        self.schedule_search(cx);
        cx.notify();
    }

    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.open = false;
        self.find.cancel.store(true, Ordering::Relaxed);
        self.focus_editor(window, cx);
        cx.notify();
    }

    pub(super) fn schedule_search(&mut self, cx: &mut Context<Self>) {
        let f = &mut self.find;
        f.cancel.store(true, Ordering::Relaxed);
        f.gen += 1;
        f.confirm_replace = false;
        f.unsearched.clear();
        let (gen, replace_mode) = (f.gen, f.replace_mode);
        if f.opts.query.is_empty() {
            f.results = Arc::new(Results::default());
            f.error = None;
            f.searching = false;
            f.preview = None;
            f.unticked.clear();
            return;
        }
        let Some(files) = self.files.clone() else {
            f.error = Some(tr("Indexing…").into());
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        f.cancel = cancel.clone();
        f.searching = true;
        let opts = f.effective_opts();
        // Find in Directory: the folder's files only.
        let files = match &f.dir {
            Some(d) => {
                Arc::new(project::FileList { root: files.root.clone(), files: files.files.iter().filter(|p| p.starts_with(d.as_str())).cloned().collect() })
            }
            None => files,
        };
        let narrow = self.find_narrow(cx);
        let timer = cx.background_executor().timer(Duration::from_millis(90));
        let bg = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            timer.await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let q = match Query::new(&opts) {
                Ok(q) => Arc::new(q),
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.find.gen == gen {
                            this.find.error = Some(e);
                            this.find.searching = false;
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let started = Instant::now();
            let (f2, c2, q2) = (files.clone(), cancel.clone(), q.clone());
            let res = bg
                .spawn(async move {
                    // The trigram index narrows the files to read; the results are the scan's.
                    narrow.and_then(|n| n.search(&f2, &opts, &q2, LIMIT, &c2)).unwrap_or_else(|| search::search(&f2.root, &f2.files, &q2, LIMIT, &c2))
                })
                .await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let took = started.elapsed();
            let _ = this.update(cx, |this, cx| {
                if this.find.gen != gen {
                    return;
                }
                crate::stall::note("find: apply results");
                let f = &mut this.find;
                // Searched again because other files changed: the ticks hold.
                if f.results.matches != res.matches || f.files.as_ref().is_none_or(|old| old.files != files.files) {
                    f.unticked.clear();
                }
                f.results = Arc::new(res);
                f.files = Some(files.clone());
                f.query = Some(q.clone());
                f.error = None;
                f.searching = false;
                f.took = took;
                f.selected = 0;
                f.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
                this.load_preview();
                cx.notify();
            });
            if !replace_mode {
                return;
            }
            let left = bg
                .spawn(async move {
                    let left = search::unsearched(&files.root, &files.files, &q, LIMIT, &cancel);
                    left.into_iter().map(|(i, why)| format!("{} ({})", files.files[i], match why {
                        search::Unsearched::TooLarge => tr("too large"),
                        search::Unsearched::NotUtf8 => tr("not UTF-8"),
                    })).collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.find.gen == gen {
                    this.find.unsearched = left;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn load_preview(&mut self) {
        let f = &mut self.find;
        let Some(m) = f.results.matches.get(f.selected) else {
            f.preview = None;
            return;
        };
        if f.preview.as_ref().is_some_and(|(i, _)| *i == m.file) {
            return;
        }
        let Some(files) = &f.files else { return };
        let text = search::read_text(&files.root.join(&files.files[m.file])).unwrap_or_default();
        f.preview = Some((m.file, Arc::new(text.lines().map(|l| l.replace('\t', "    ")).collect())));
    }

    fn open_match(&mut self, files: &Arc<FileList>, m: &Match, window: &mut Window, cx: &mut Context<Self>) {
        let path = files.root.join(&files.files[m.file]);
        self.open_file(&path, window, cx);
        if let Some(ed) = self.active_editor().cloned() {
            let (line, col) = (m.line, m.col.clone());
            ed.update(cx, |e, cx| e.select_on_line(line, col, cx));
        }
    }

    fn open_in_find_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let f = &self.find;
        let Some(files) = f.files.clone() else { return };
        if f.results.matches.is_empty() {
            return;
        }
        let title = trf("“{query}” in Project", &[("query", &f.opts.query)]);
        self.show_in_find_window(title, files, f.results.clone(), None, window, cx);
    }

    pub(super) fn show_in_find_window(
        &mut self,
        title: String,
        files: Arc<FileList>,
        results: Arc<Results>,
        structural: Option<super::structural_ui::Hits>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A new search or usages list replaces a Refactoring Preview.
        self.nav.pending = None;
        self.refactor.safe.plan = None;
        let focus = cx.focus_handle();
        let mut w = FindWindow {
            title,
            files,
            results,
            rows: Vec::new(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            bar: Default::default(),
            focus: focus.clone(),
            group_of: Vec::new(),
            structural,
            why: Vec::new(),
            ticked: Vec::new(),
            notes: Vec::new(),
            collapsed: Default::default(),
        };
        w.rebuild_rows();
        w.selected = w.rows.iter().position(|r| matches!(r, WRow::Match(_))).unwrap_or(0);
        self.find.window = Some(w);
        self.find.open = false;
        self.bottom = Some(BottomTool::Find);
        window.focus(&focus);
        cx.notify();
    }

    /// Find Usages results in the Find tool window: `(file, line, char columns)`.
    /// Line text comes from the open editor when the file is open (unsaved edits), else disk.
    /// The Find window's results as `file:line` (1-based), for smokes.
    #[cfg(feature = "smoke")]
    pub(super) fn smoke_find_hits(&self) -> Vec<String> {
        let files = self.find.files.as_ref();
        self.find.results.matches.iter().map(|m| format!("{}:{}", files.map(|f| f.files[m.file].clone()).unwrap_or_default(), m.line + 1)).collect()
    }

    /// The rows of Replace in Files: ticked, the match, what it becomes.
    #[cfg(feature = "smoke")]
    pub(super) fn smoke_replace_rows(&self) -> Vec<(bool, String, Option<String>)> {
        let f = &self.find;
        let new = |m| f.query.as_ref().and_then(|q| q.shown_as(m, &f.replace));
        f.results.matches.iter().enumerate().map(|(i, m)| (!f.unticked.contains(&i), m.text[m.hl.clone()].to_string(), new(m))).collect()
    }

    /// The files and texts of the Find window's results.
    #[cfg(feature = "smoke")]
    pub(super) fn smoke_find_texts(&self) -> Vec<(String, String)> {
        let files = self.find.files.as_ref();
        self.find.results.matches.iter().map(|m| (files.map(|f| f.files[m.file].clone()).unwrap_or_default(), m.text.clone())).collect()
    }

    pub(super) fn show_usages(
        &mut self,
        title: String,
        mut usages: Vec<(PathBuf, usize, std::ops::Range<usize>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        usages.sort_by(|a, b| (&a.0, a.1, a.2.start).cmp(&(&b.0, b.1, b.2.start)));
        usages.dedup();
        let truncated = usages.len() > LIMIT;
        usages.truncate(LIMIT);
        let mut files: Vec<String> = Vec::new();
        let mut matches = Vec::new();
        let mut groups = Vec::new();
        let mut cache: Option<(PathBuf, Vec<String>)> = None;
        for (path, line, cols) in usages {
            if cache.as_ref().map(|c| &c.0) != Some(&path) {
                let open = self.editors().find(|e| e.read(cx).path.as_deref() == Some(path.as_path())).map(|e| e.read(cx).text_string());
                let text = open.or_else(|| search::read_text(&path)).unwrap_or_default();
                cache = Some((path.clone(), text.lines().map(|l| l.replace('\t', "    ")).collect()));
            }
            let text = cache.as_ref().and_then(|c| c.1.get(line).cloned()).unwrap_or_default();
            let text = if settings::hide_secrets() { crate::editor::masked(&text, Some(&path), false) } else { text };
            let byte = |c: usize| text.char_indices().nth(c).map(|(b, _)| b).unwrap_or(text.len());
            // The definition itself (`def add`, `class A`) is not a usage.
            let before: String = text.chars().take(cols.start).collect();
            let before = before.trim();
            if before == "def" || before == "class" || before.ends_with(" def") {
                continue;
            }
            let rel = match path.strip_prefix(&self.root) {
                Ok(r) => r.to_string_lossy().replace('\\', "/"),
                Err(_) => path.to_string_lossy().into_owned(),
            };
            if files.last() != Some(&rel) {
                files.push(rel);
            }
            let hl = byte(cols.start)..byte(cols.end).max(byte(cols.start));
            groups.push(tree::usage_group(&text, cols.clone()));
            matches.push(Match { file: files.len() - 1, line, col: cols, text, hl });
        }
        let n_files = files.len();
        let n = matches.len();
        if n == 0 {
            return 0;
        }
        let list = Arc::new(FileList { root: self.root.clone(), files });
        let results = Results { matches, files_with_matches: n_files, files_searched: n_files, truncated };
        self.find.files = Some(list.clone());
        self.find.results = Arc::new(results);
        self.find.opts.query = String::new();
        self.open_in_find_window(window, cx);
        if let Some(w) = self.find.window.as_mut() {
            w.title = title;
            w.group_of = groups;
            w.rebuild_rows();
            w.selected = w.rows.iter().position(|r| matches!(r, WRow::Match(_))).unwrap_or(0);
        }
        n
    }

    /// Places found by a refactoring in the Find tool window, in their order: the possible ones
    /// as a group of their own, with boxes when they have them, `notes` above the list.
    pub(super) fn show_places(&mut self, title: String, places: Vec<Place>, notes: Vec<String>, window: &mut Window, cx: &mut Context<Self>) -> usize {
        if places.is_empty() {
            return 0;
        }
        let (mut files, mut matches, mut groups, mut why, mut ticked) = (Vec::<String>::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for p in places {
            let text = p.text.replace('\t', "    ");
            let text = if settings::hide_secrets() { crate::editor::masked(&text, Some(&p.path), false) } else { text };
            // The columns are of the line with its tabs.
            let shift = |col: usize| col + 3 * p.text.chars().take(col).filter(|c| *c == '\t').count();
            let byte = |c: usize| text.char_indices().nth(shift(c)).map_or(text.len(), |(b, _)| b);
            let hl = byte(p.cols.start)..byte(p.cols.end).max(byte(p.cols.start));
            let rel = p.path.strip_prefix(&self.root).unwrap_or(&p.path).to_string_lossy().replace('\\', "/");
            if files.last() != Some(&rel) {
                files.push(rel);
            }
            let group = match p.why {
                Some(refactor::Why::Text) => 3,
                Some(_) => tree::POSSIBLE,
                None => tree::usage_group(&text, shift(p.cols.start)..shift(p.cols.end)),
            };
            groups.push(group);
            why.push(p.why.map(|w| p.note.unwrap_or_else(|| super::safe_refactor_ui::why_text(w).to_string())));
            ticked.extend(p.ticked);
            matches.push(Match { file: files.len() - 1, line: p.line, col: p.cols, text, hl });
        }
        let (n, n_files) = (matches.len(), files.len());
        let list = Arc::new(FileList { root: self.root.clone(), files });
        self.find.files = Some(list);
        self.find.results = Arc::new(Results { matches, files_with_matches: n_files, files_searched: n_files, truncated: false });
        self.find.opts.query = String::new();
        self.open_in_find_window(window, cx);
        if let Some(w) = self.find.window.as_mut() {
            w.title = title;
            w.group_of = groups;
            w.why = why;
            w.ticked = ticked;
            w.notes = notes;
            w.rebuild_rows();
            w.selected = w.rows.iter().position(|r| matches!(r, WRow::Match(_))).unwrap_or(0);
        }
        n
    }

    /// The boxes of the preview in the Find window.
    pub(super) fn ticked_places(&self) -> Vec<bool> {
        self.find.window.as_ref().map(|w| w.ticked.clone()).unwrap_or_default()
    }

    /// The Find window's tree as text and a key pressed in it, for smokes.
    #[cfg(feature = "smoke")]
    pub(super) fn find_window_rows(&self) -> Vec<String> {
        self.find.window.as_ref().map(|w| w.rows_text()).unwrap_or_default()
    }

    #[cfg(feature = "smoke")]
    pub(super) fn dispatch_find_window_for_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_in_find_window(window, cx);
    }

    pub(super) fn toggle_find_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bottom == Some(BottomTool::Find) {
            self.bottom = None;
            self.focus_editor(window, cx);
        } else {
            self.bottom = Some(BottomTool::Find);
            if let Some(w) = &self.find.window {
                window.focus(&w.focus.clone());
            }
        }
    }

    pub(super) fn find_window_focused(&self, window: &Window) -> bool {
        self.find.window.as_ref().is_some_and(|w| w.focus.is_focused(window))
    }

    pub(super) fn find_window_key(&mut self, k: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(w) = self.find.window.as_mut() else { return false };
        let n = w.rows.len();
        match k.key.as_str() {
            "up" => w.selected = w.selected.saturating_sub(1),
            "down" => w.selected = (w.selected + 1).min(n.saturating_sub(1)),
            "left" => w.left(),
            "right" => w.right(),
            "space" if !w.ticked.is_empty() => w.tick(w.selected),
            "enter" | "f4" => {
                match w.rows.get(w.selected).copied() {
                    Some(WRow::Match(i)) => {
                        let (files, m) = (w.files.clone(), w.results.matches[i].clone());
                        self.open_match(&files, &m, window, cx);
                    }
                    // Enter on a group or file folds it.
                    Some(_) if k.key == "enter" => {
                        let at = w.selected;
                        w.toggle(at);
                        cx.notify();
                    }
                    _ => {}
                }
                return true;
            }
            _ => return false,
        }
        w.scroll.scroll_to_item(w.selected, gpui::ScrollStrategy::Center);
        cx.notify();
        true
    }

    /// Replace All in Files while it runs in the background: "Replacing 12 / 340" and Cancel,
    /// for the status bar.
    pub(super) fn render_replace_progress(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let r = self.find.replacing.as_ref()?;
        let done = r.done.load(Ordering::Relaxed).min(r.total);
        let cancelled = r.cancel.load(Ordering::Relaxed);
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(6.))
                .child(if cancelled {
                    tr("Cancelling Replace All…").to_string()
                } else {
                    trf("Replacing in files {done} / {total}", &[("done", &done.to_string()), ("total", &r.total.to_string())])
                })
                .when(!cancelled, |d| {
                    d.child(
                        div()
                            .id("sb-replace-cancel")
                            .px(px(6.))
                            .rounded(px(4.))
                            .cursor_pointer()
                            .text_color(Theme::accent())
                            .hover(|s| s.bg(Theme::hover_row()))
                            .child(tr("Cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(r) = &this.find.replacing {
                                    r.cancel.store(true, Ordering::Relaxed);
                                }
                                cx.notify();
                            })),
                    )
                })
                .into_any_element(),
        )
    }

    /// All keys while the popup is open.
    pub(super) fn find_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let m = k.modifiers;
        let n = self.find.results.matches.len();
        let mut research = false;
        match k.key.as_str() {
            "escape" => return self.close_find(window, cx),
            "up" | "down" | "pageup" | "pagedown" => {
                let f = &mut self.find;
                let step = if k.key.starts_with("page") { 10 } else { 1 };
                f.selected = if k.key == "up" || k.key == "pageup" { f.selected.saturating_sub(step) } else { (f.selected + step).min(n.saturating_sub(1)) };
                f.scroll.scroll_to_item(f.selected, gpui::ScrollStrategy::Center);
                self.load_preview();
            }
            "enter" if m.control => return self.open_in_find_window(window, cx),
            "enter" if m.alt || (self.find.field == Field::Replace && self.find.confirm_replace) => return self.replace_all(window, cx),
            "enter" => {
                let f = &self.find;
                if let (Some(files), Some(mt)) = (f.files.clone(), f.results.matches.get(f.selected).cloned()) {
                    self.find.open = false;
                    self.open_match(&files, &mt, window, cx);
                }
            }
            "tab" => {
                let f = &mut self.find;
                f.seed_selected = false;
                let order: Vec<Field> =
                    [Some(Field::Query), f.replace_mode.then_some(Field::Replace), f.mask_on.then_some(Field::Mask)].into_iter().flatten().collect();
                let i = order.iter().position(|x| *x == f.field).unwrap_or(0);
                f.field = order[if m.shift { (i + order.len() - 1) % order.len() } else { (i + 1) % order.len() }];
            }
            "c" | "w" | "x" | "m" if m.alt && !m.control => {
                let f = &mut self.find;
                match k.key.as_str() {
                    "c" => f.opts.case_sensitive = !f.opts.case_sensitive,
                    "w" => f.opts.whole_words = !f.opts.whole_words,
                    "x" => f.opts.regex = !f.opts.regex,
                    _ => {
                        f.mask_on = !f.mask_on;
                        if f.mask_on && f.opts.file_mask.is_empty() {
                            f.opts.file_mask = "*.py".into();
                        }
                        f.field = if f.mask_on { Field::Mask } else { Field::Query };
                    }
                }
                research = true;
            }
            "a" if m.alt && self.find.replace_mode => return self.replace_all(window, cx),
            "e" if m.alt && self.find.replace_mode => self.find.toggle_tick(self.find.selected, m.shift),
            "f" | "r" if m.control && m.shift => {
                let replace = k.key == "r";
                return self.open_find(replace, window, cx);
            }
            "backspace" => {
                let f = &mut self.find;
                if f.seed_selected || m.control {
                    f.field_mut().clear();
                } else {
                    f.field_mut().pop();
                }
                f.seed_selected = false;
                research = f.field != Field::Replace;
            }
            "v" if m.control => {
                if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    let line = t.lines().next().unwrap_or("").to_string();
                    let f = &mut self.find;
                    if f.seed_selected {
                        f.field_mut().clear();
                    }
                    f.field_mut().push_str(&line);
                    f.seed_selected = false;
                    research = f.field != Field::Replace;
                }
            }
            "a" if m.control => self.find.seed_selected = true,
            _ => {
                if !(m.control || m.alt || m.platform) {
                    if let Some(ch) = crate::keys::typed_text(k) {
                        if !ch.chars().any(|c| c.is_control()) {
                            let f = &mut self.find;
                            if f.seed_selected {
                                f.field_mut().clear();
                                f.seed_selected = false;
                            }
                            f.field_mut().push_str(ch);
                            research = f.field != Field::Replace;
                            f.confirm_replace = false;
                        }
                    }
                }
            }
        }
        if research {
            self.schedule_search(cx);
        }
        cx.notify();
    }

    // --- Rendering -------------------------------------------------------------------

    pub(super) fn render_find_popup(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.find.open {
            return None;
        }
        let f = &self.find;
        let n = f.results.matches.len();
        let count = if f.opts.query.is_empty() {
            String::new()
        } else if f.searching {
            tr("Searching…").into()
        } else if let Some(e) = &f.error {
            e.clone()
        } else if n == 0 {
            tr("No matches").into()
        } else {
            let matches = if n == 1 && !f.results.truncated {
                tr("1 match").to_string()
            } else {
                trf("{n} matches", &[("n", &format!("{n}{}", if f.results.truncated { "+" } else { "" }))])
            };
            format!("{} · {:.0?}", trf("{matches} in {files}", &[("matches", &matches), ("files", &files_text(f.results.files_with_matches))]), f.took)
        };
        let toggle = |id: &'static str, label: &'static str, on: bool, tip: String, which: u8, cx: &mut Context<Self>| {
            let tip: SharedString = tip.into();
            div()
                .id(id)
                .px(px(6.))
                .py(px(1.))
                .rounded(px(4.))
                .text_size(ui_px(12.))
                .font_family(mono_font())
                .cursor_pointer()
                .when(on, |d| d.bg(Theme::selection_row()).text_color(Theme::text()))
                .when(!on, |d| d.text_color(Theme::text_muted()))
                .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
                .tooltip(move |_, cx| cx.new(|_| Tip(tip.clone())).into())
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let f = &mut this.find;
                    match which {
                        0 => f.opts.case_sensitive = !f.opts.case_sensitive,
                        1 => f.opts.whole_words = !f.opts.whole_words,
                        2 => f.opts.regex = !f.opts.regex,
                        _ => {
                            f.mask_on = !f.mask_on;
                            if f.mask_on && f.opts.file_mask.is_empty() {
                                f.opts.file_mask = "*.py".into();
                            }
                            f.field = if f.mask_on { Field::Mask } else { Field::Query };
                        }
                    }
                    this.schedule_search(cx);
                    cx.notify();
                }))
        };
        let field_box = |id: &'static str, value: &str, placeholder: &'static str, focused: bool, selected: bool, which: Field, cx: &mut Context<Self>| {
            crate::ui_kit::input_frame(focused, false, crate::ui_kit::CONTROL_H)
                .id(id)
                .mx(px(10.))
                .px(px(8.))
                .font_family(mono_font())
                .cursor_text()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.find.field = which;
                    this.find.seed_selected = false;
                    cx.notify();
                }))
                .child(if value.is_empty() {
                    div()
                        .flex()
                        .child(div().when(focused, |d| d.w(px(1.5)).h(ui_px(16.)).bg(Theme::caret())))
                        .child(div().text_color(Theme::text_dim()).child(placeholder))
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(div().when(selected, |d| d.bg(Theme::selection())).child(value.to_string()))
                        .when(focused, |d| d.child(div().w(px(1.5)).h(ui_px(16.)).bg(Theme::caret())))
                        .into_any_element()
                })
                .when(focused, |d| d.child(crate::ui_kit::focus_ring(crate::ui_kit::RADIUS, 0.)))
        };

        let header = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(14.))
            .pt(px(10.))
            .pb(px(6.))
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(tr(if f.replace_mode { "Replace in Files" } else { "Find in Files" })))
            .child(div().pl(px(8.)).text_size(ui_px(12.)).text_color(if f.error.is_some() { Theme::error() } else { Theme::text_muted() }).child(count))
            .child(div().flex_1())
            .child(toggle("ft-case", "Cc", f.opts.case_sensitive, format!("{}  Alt+C", tr("Match Case")), 0, cx))
            .child(toggle("ft-words", "W", f.opts.whole_words, format!("{}  Alt+W", tr("Words")), 1, cx))
            .child(toggle("ft-regex", ".*", f.opts.regex, format!("{}  Alt+X", tr("Regex")), 2, cx))
            .child(toggle("ft-mask", tr("File mask"), f.mask_on, format!("{}  Alt+M  (*.py, !test_*)", tr("File mask")), 3, cx));
        let scope = div()
            .flex()
            .gap(px(4.))
            .px(px(10.))
            .pb(px(6.))
            .text_size(ui_px(12.))
            .child(
                div()
                    .id("fs-project")
                    .px(px(10.))
                    .py(px(3.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .when(f.dir.is_none(), |d| d.bg(Theme::selection_row()))
                    .when(f.dir.is_some(), |d| d.hover(|s| s.bg(Theme::hover_row())))
                    .child(tr("In Project"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.find.dir = None;
                        this.schedule_search(cx);
                        cx.notify();
                    })),
            )
            .when_some(f.dir.clone(), |d, dir| {
                d.child(
                    div()
                        .px(px(10.))
                        .py(px(3.))
                        .rounded(px(5.))
                        .bg(Theme::selection_row())
                        .child(trf("Directory: {dir}", &[("dir", dir.trim_end_matches('/'))])),
                )
            })
            .when(f.mask_on, |d| {
                d.child(div().flex_1()).child(div().w(px(220.)).child(field_box(
                    "fx-mask",
                    &f.opts.file_mask,
                    "*.py",
                    f.field == Field::Mask,
                    false,
                    Field::Mask,
                    cx,
                )))
            });

        let selected = f.selected;
        let list = uniform_list(
            "find-results",
            n,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let f = &this.find;
                range
                    .map(|i| {
                        let m = &f.results.matches[i];
                        let (name, _) = split_rel(f.rel(m));
                        let ticked = !f.unticked.contains(&i);
                        // What the match becomes; "…" where one line does not tell.
                        let new = (f.replace_mode && ticked).then(|| f.query.as_ref().and_then(|q| q.shown_as(m, &f.replace)).unwrap_or_else(|| "…".into()));
                        div()
                            .id(("fr", i))
                            .h(ui_px(ROW_H))
                            .mx(px(6.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .rounded(px(5.))
                            .when(i == selected, |d| d.bg(Theme::selection_row()))
                            .when(!(i == selected), |d| d.hover(|s| s.bg(Theme::hover_row())))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                                this.find.selected = i;
                                this.load_preview();
                                if e.click_count() >= 2 {
                                    let f = &this.find;
                                    if let (Some(files), Some(m)) = (f.files.clone(), f.results.matches.get(i).cloned()) {
                                        this.find.open = false;
                                        this.open_match(&files, &m, window, cx);
                                    }
                                }
                                cx.notify();
                            }))
                            .when(f.replace_mode, |d| {
                                d.child(crate::ui_kit::checkbox(("fr-tick", i), ticked, false, "", "").on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                                    this.find.toggle_tick(i, e.modifiers().shift);
                                    cx.stop_propagation();
                                    cx.notify();
                                })))
                            })
                            .child(match_line_as(m, new).flex_1().font_family(mono_font()).text_size(ui_px(12.5)).when(!ticked && f.replace_mode, |d| d.text_color(Theme::text_dim())))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(ui_px(12.))
                                    .text_color(Theme::text_muted())
                                    .whitespace_nowrap()
                                    .child(format!("{name} {}", m.line + 1)),
                            )
                    })
                    .collect()
            }),
        )
        .track_scroll(f.scroll.clone())
        .flex_1();
        let list = div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(list)
            .child(crate::scrollbar::scrollbar(crate::scrollbar::Source::list(&f.scroll), f.bar.clone()));

        // Preview of the selected match with a few lines of context.
        let preview = f.results.matches.get(f.selected).and_then(|m| {
            let (_, lines) = f.preview.as_ref().filter(|(fi, _)| *fi == m.file)?;
            let lo = m.line.saturating_sub(PREVIEW_CONTEXT);
            let hi = (m.line + PREVIEW_CONTEXT + 1).min(lines.len());
            let rel = f.rel(m).to_string();
            Some(
                div()
                    .flex()
                    .flex_col()
                    .h(ui_px(190.))
                    .flex_shrink_0()
                    .border_t_1()
                    .border_color(Theme::divider())
                    .bg(Theme::editor_bg())
                    .child(div().px(px(12.)).py(px(4.)).text_size(ui_px(12.)).text_color(Theme::text_muted()).child(rel))
                    .children((lo..hi).map(|l| {
                        let text = lines[l].clone();
                        let row = div().h(ui_px(18.)).flex().font_family(mono_font()).text_size(ui_px(12.5));
                        let num = div().w(px(48.)).flex_shrink_0().pr(px(10.)).flex().justify_end().text_color(Theme::gutter_fg()).child((l + 1).to_string());
                        if l == m.line {
                            row.bg(Theme::current_line()).child(num).child(match_line(&Match { text: m.text.clone(), hl: m.hl.clone(), ..m.clone() }).flex_1())
                        } else {
                            row.child(num).child(div().whitespace_nowrap().overflow_hidden().child(text))
                        }
                    })),
            )
        });

        let replace_bar = f.replace_mode.then(|| {
            let label = if f.confirm_replace {
                {
                    let (n, files) = f.ticked();
                    trf("Confirm: replace {n} in {files}", &[("n", &n.to_string()), ("files", &files_text(files))])
                }
            } else {
                format!("{}  Alt+A", tr("Replace All"))
            };
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(10.))
                .pt(px(6.))
                .child(
                    div()
                        .flex_1()
                        .child(field_box("fx-replace", &f.replace, tr("Replace with"), f.field == Field::Replace, false, Field::Replace, cx).mx(px(0.))),
                )
                .child(
                    div()
                        .id("btn-replace-all")
                        .px(px(12.))
                        .py(px(5.))
                        .rounded(px(5.))
                        .text_size(ui_px(13.))
                        .cursor_pointer()
                        .when(f.confirm_replace, |d| d.bg(Theme::error()).text_color(Theme::on_error()))
                        .when(!f.confirm_replace, |d| d.bg(Theme::accent()).text_color(Theme::accent_label()))
                        .child(label)
                        .on_click(cx.listener(|this, _, window, cx| this.replace_all(window, cx))),
                )
        });

        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .justify_center()
                .pt(px(60.))
                .occlude()
                .child(
                    div()
                        .id("find-popup")
                        .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_find(window, cx)))
                        .w(px(860.))
                        .h(ui_px(620.))
                        .max_w(gpui::relative(0.95))
                        .max_h(gpui::relative(0.92))
                        .flex()
                        .flex_col()
                        .bg(Theme::panel())
                        .border_1()
                        .border_color(Theme::divider())
                        .rounded(px(10.))
                        .map(crate::ui_kit::floating)
                        .overflow_hidden()
                        .text_size(ui_px(13.))
                        .text_color(Theme::text())
                        .child(header)
                        .child(scope)
                        .child(field_box("fx-query", &f.opts.query, tr("Text to find"), f.field == Field::Query, f.seed_selected, Field::Query, cx))
                        .children(replace_bar)
                        .child(div().h(ui_px(6.)))
                        .child(list)
                        .when(f.replace_mode && !f.unsearched.is_empty(), |d| {
                            d.child(
                                div()
                                    .px(px(14.))
                                    .py(px(4.))
                                    .text_size(ui_px(12.))
                                    .text_color(Theme::warning())
                                    .child(trf("Not searched, so not changed: {files}", &[("files", &replace::some_names(&f.unsearched))])),
                            )
                        })
                        .children(preview)
                        .child(
                            div()
                                .h(ui_px(26.))
                                .flex()
                                .items_center()
                                .px(px(12.))
                                .gap(px(14.))
                                .border_t_1()
                                .border_color(Theme::divider())
                                .text_size(ui_px(11.))
                                .text_color(Theme::text_dim())
                                .child(format!("Enter — {}", tr("open")))
                                .child(format!("Ctrl+Enter — {}", tr("open in Find window")))
                                .child(format!("Tab — {}", tr("next field")))
                                .when(f.replace_mode, |d| d.child(format!("Alt+E — {}", tr("tick or untick"))).child(format!("Alt+Shift+E — {}", tr("the whole file"))))
                                .child(format!("Esc — {}", tr("close"))),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn render_find_window(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(w) = &self.find.window else {
            return Self::render_placeholder("Find", tr("Search with Ctrl+Shift+F, then Ctrl+Enter to show results here."));
        };
        let n = w.rows.len();
        let focus = w.focus.clone();
        let usages = !w.group_of.is_empty();
        let notes = w.notes.clone();
        let header = format!(
            "{}   {}",
            w.title,
            trf("{matches} in {files}", &[("matches", &matches_text(w.results.matches.len(), usages)), ("files", &files_text(w.results.files_with_matches))])
        );
        let list = uniform_list(
            "find-window",
            n,
            cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                let Some(w) = this.find.window.as_ref() else { return Vec::new() };
                let focused = w.focus.is_focused(window);
                range
                    .map(|i| {
                        let selected = w.selected == i;
                        let base = div()
                            .id(("fw", i))
                            .h(ui_px(22.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(ui_px(13.))
                            .w_full()
                            .when(selected, |d| d.bg(if focused { Theme::selection_row() } else { Theme::hover_row() }))
                            .when(!selected, |d| d.hover(|s| s.bg(Theme::hover_row())))
                            .cursor_pointer();
                        let row = w.rows[i];
                        let indent = 10. + 18. * w.depth(row) as f32;
                        // Folding: a click on the arrow or a double click on the node.
                        let node_click = cx.listener(move |this, e: &ClickEvent, window, cx| {
                            if let Some(w) = this.find.window.as_mut() {
                                w.selected = i;
                                window.focus(&w.focus.clone());
                                if e.click_count() >= 2 {
                                    w.toggle(i);
                                }
                            }
                            cx.notify();
                        });
                        let arrow = div().id(("fw-fold", i)).child(crate::icons::tree_arrow(true, !w.is_collapsed(row), Theme::text_muted())).on_click(
                            cx.listener(move |this, e: &ClickEvent, _, cx| {
                                if e.click_count() == 1 {
                                    if let Some(w) = this.find.window.as_mut() {
                                        w.toggle(i);
                                    }
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            }),
                        );
                        let tick = w.tick_state(row).map(|on| {
                            let mark = match on {
                                Some(true) => "☑",
                                Some(false) => "☐",
                                None => "☒",
                            };
                            div().id(("fw-tick", i)).flex_shrink_0().text_color(Theme::text_muted()).child(mark).on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(w) = this.find.window.as_mut() {
                                    w.selected = i;
                                    window.focus(&w.focus.clone());
                                    w.tick(i);
                                }
                                cx.stop_propagation();
                                cx.notify();
                            }))
                        });
                        let usages = !w.group_of.is_empty();
                        let count_label = move |n: usize| matches_text(n, usages);
                        match row {
                            WRow::Group(g, count) => base
                                .pl(px(indent))
                                .on_click(node_click)
                                .child(arrow)
                                .children(tick)
                                .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(match g {
                                    // `tree::USAGE_GROUPS`, translated.
                                    0 => tr("Import statements"),
                                    1 => tr("Value write"),
                                    2 => tr("Usages in code"),
                                    3 => tr("Usages in comments and strings"),
                                    _ => tr("Possible usages"),
                                }))
                                .child(div().text_color(Theme::text_muted()).text_size(ui_px(12.)).child(count_label(count))),
                            WRow::File(_, fi, count) => {
                                let (name, dir) = split_rel(&w.files.files[fi]);
                                let (icon, color) = file_icon(name, false);
                                base.pl(px(indent))
                                    .on_click(node_click)
                                    .child(arrow)
                                    .children(tick)
                                    .child(div().flex().items_center().child(crate::icons::glyph(icon, 14., color)))
                                    .child(name.to_string())
                                    .child(div().text_color(Theme::text_dim()).text_size(ui_px(12.)).child(dir.to_string()))
                                    .child(div().text_color(Theme::text_muted()).text_size(ui_px(12.)).child(count_label(count)))
                            }
                            WRow::Match(mi) => {
                                let m = &w.results.matches[mi];
                                base.pl(px(indent))
                                    .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                                        let Some(w) = this.find.window.as_mut() else { return };
                                        w.selected = i;
                                        window.focus(&w.focus.clone());
                                        if e.click_count() >= 2 {
                                            let (files, m) = (w.files.clone(), w.results.matches[mi].clone());
                                            this.open_match(&files, &m, window, cx);
                                        }
                                        cx.notify();
                                    }))
                                    .children(tick)
                                    .child(
                                        div()
                                            .w(px(40.))
                                            .flex_shrink_0()
                                            .flex()
                                            .justify_end()
                                            .text_color(Theme::gutter_fg_active())
                                            .font_family(mono_font())
                                            .text_size(ui_px(12.))
                                            .child((m.line + 1).to_string()),
                                    )
                                    .child(match_line(m).flex_1().font_family(mono_font()).text_size(ui_px(12.5)))
                                    .children(w.why.get(mi).cloned().flatten().filter(|_| w.group_of.get(mi) == Some(&tree::POSSIBLE)).map(|why| {
                                        div().flex_shrink_0().pr(px(14.)).text_color(Theme::text_dim()).text_size(ui_px(12.)).child(why)
                                    }))
                            }
                        }
                    })
                    .collect()
            }),
        )
        .track_scroll(w.scroll.clone())
        .flex_1();
        let list = div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(list)
            .child(crate::scrollbar::scrollbar(crate::scrollbar::Source::list(&w.scroll), w.bar.clone()));
        div()
            .id("find-window-root")
            .track_focus(&focus)
            .key_context("FindView")
            .size_full()
            .flex()
            .flex_col()
            .child(
                crate::ui_kit::tool_header()
                    .gap(px(12.))
                    .border_b_1()
                    .border_color(Theme::divider())
                    .child(crate::ui_kit::tool_title(tr("Find")).pr(px(0.)))
                    .child(div().text_color(Theme::text_muted()).child(header))
                    .child(div().flex_1())
                    .children(self.render_structural_buttons(cx))
                    .when(self.nav.pending.is_some() || self.refactor.safe.plan.is_some(), |d| {
                        let button = |id: &'static str, label: &'static str, primary: bool| {
                            div()
                                .id(id)
                                .px(px(10.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .text_size(ui_px(12.5))
                                .border_1()
                                .border_color(Theme::divider())
                                .when(primary, |d| d.bg(Theme::selection_row()))
                                .hover(|s| s.bg(Theme::hover_row()))
                                .child(label)
                        };
                        d.child(
                            button("fw-do-refactor", tr("Do Refactor"), true).on_click(cx.listener(|this, _, window, cx| this.do_pending_refactor(window, cx))),
                        )
                        .child(button("fw-cancel-refactor", tr("Cancel"), false).on_click(cx.listener(|this, _, window, cx| {
                            this.nav.pending = None;
                            this.refactor.safe.plan = None;
                            this.find.window = None;
                            this.bottom = None;
                            this.focus_editor(window, cx);
                            cx.notify();
                        })))
                    })
                    .child(crate::ui_kit::header_action("fw-rerun").child(crate::icons::ui_icon("rotate-cw", 14., Theme::text_muted())).on_click(cx.listener(
                        |this, _, window, cx| {
                            if this.reopen_structural(window, cx) {
                                return;
                            }
                            this.find.open = true;
                            this.find.seed_selected = false;
                            window.focus(&this.focus);
                            this.schedule_search(cx);
                            cx.notify();
                        },
                    ))),
            )
            .children((!notes.is_empty()).then(|| {
                div()
                    .flex_shrink_0()
                    .px(px(12.))
                    .py(px(4.))
                    .border_b_1()
                    .border_color(Theme::divider())
                    .text_size(ui_px(12.5))
                    .children(notes.into_iter().map(|n| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(crate::icons::ui_icon("triangle-alert", 13., Theme::warning()).flex_shrink_0())
                            .child(div().min_w_0().child(n))
                    }))
            }))
            .child(list)
            .into_any_element()
    }
}
