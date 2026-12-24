//! JSON, XML, YAML and TOML in their tab: the text, the same text as a tree, both side by side,
//! or a list of objects as a table (docs/design/data-viewer.md). The tree is a window onto the
//! text (`datatree`): it is read in the background, rows are looked up as they come into view,
//! and a change of a value replaces the bytes of that value and nothing else.
//!
//! The text belongs to an editor, to a large file's view (`big_view.rs`), or to nobody: an
//! answer of a server, a cell, a value of the debugger.

mod paint;
mod value;

use crate::csv_view::{CsvEvent, CsvView};
use crate::editor::Editor;
use datatree::edit::{self, Typed};
use datatree::path::{self, Step, Style};
use datatree::rows::Rows;
use datatree::{convert, diff, find, table, Format, Job, Kind, Node, Source, Tree};
use gpui::prelude::*;
use gpui::{App, Bounds, ClipboardItem, Context, Entity, FocusHandle, Keystroke, Pixels, Point, Task, WeakEntity, Window};
use i18n::{tr, trf};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Text,
    Split,
    Tree,
    Table,
}

impl Mode {
    pub fn key(self) -> &'static str {
        match self {
            Mode::Text => "text",
            Mode::Split => "split",
            Mode::Tree => "tree",
            Mode::Table => "table",
        }
    }

    pub fn from_key(k: &str) -> Option<Mode> {
        [Mode::Text, Mode::Split, Mode::Tree, Mode::Table].into_iter().find(|m| m.key() == k)
    }
}

/// What can be done with the chosen value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    Edit,
    Rename,
    Duplicate,
    Remove,
    CopyValue,
    Copy(Style),
    OpenAll,
    FoldAll,
    ShowInText,
    AsTable,
    Panel,
}

pub enum TreeEvent {
    /// The view was changed by hand: remember it.
    Mode(Mode),
    /// Write these into the text, which is not an editor's.
    Edit(Vec<edit::Edit>),
    /// Show this place of that text.
    Show(usize),
    /// The context menu of the chosen value.
    Menu(Point<Pixels>),
    Status(String),
}

/// Whose text it is.
enum Host {
    Editor(WeakEntity<Editor>),
    /// Set by [`TreeView::set_source`]; `true`: [`TreeEvent::Edit`] is understood.
    Given(Option<Source>, bool),
}

/// Typing in the text pauses this long before the tree follows.
const DEBOUNCE: Duration = Duration::from_millis(250);
/// Longer values are not edited here: the text is the place for them.
const MAX_EDITED: usize = 256 << 10;
/// Longer ones, and those of several lines, are edited in the panel.
const MAX_INLINE: usize = 400;

/// What is being typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Typing {
    Value,
    Key,
    /// In the panel under the rows.
    Panel,
}

struct Editing {
    what: Typing,
    node: Node,
    /// What was there.
    before: String,
}

struct Found {
    query: find::Query,
    matcher: find::Matcher,
    /// None while the text is searched.
    hits: Option<Arc<find::Hits>>,
    /// Where F3 is.
    at: Option<usize>,
}

/// The other side of a comparison.
struct Against {
    name: String,
    tree: Arc<Tree>,
    list: Option<Arc<diff::Differences>>,
    at: usize,
    scroll: gpui::UniformListScrollHandle,
    bar: crate::scrollbar::BarState,
    _work: Option<Task<()>>,
}

pub struct TreeView {
    /// Of a tab that has nothing else.
    pub title: String,
    pub format: Format,
    host: Host,
    /// The text can be shown instead of the tree.
    has_text: bool,
    mode: Mode,
    focus: FocusHandle,
    /// The tree, and the version of the text it was read from.
    tree: Option<(u64, Arc<Tree>)>,
    /// Counts the texts given by [`Self::set_source`].
    given: u64,
    error: Option<String>,
    work: Option<(Job, Task<()>)>,
    rows: RefCell<Rows>,
    /// The chosen value with what is around it, and its row.
    chain: Vec<Node>,
    selected: usize,
    /// The first row on screen, with its hidden part.
    top: f64,
    /// The rows' place in the window, as last painted.
    area: Rc<Cell<Bounds<Pixels>>>,
    bar: crate::scrollbar::BarState,
    /// The outline's place, while painted, and whether the mouse is dragging on it.
    map: Rc<Cell<Bounds<Pixels>>>,
    dragging: bool,
    search: Entity<Editor>,
    keys: bool,
    values: bool,
    found: Option<Found>,
    searching: Option<(Job, Task<()>)>,
    /// A path typed in the search field that leads nowhere: where it ends.
    lost: Option<String>,
    editing: Option<Editing>,
    /// Why what was typed cannot be written.
    refused: Option<String>,
    field: Entity<Editor>,
    long: Entity<Editor>,
    panel: bool,
    /// The panel's value, decoded, by the version of the text and its place.
    facts: Option<value::Facts>,
    /// The list shown as a table: its path, and the names of its columns.
    list: Option<(Vec<Step>, Vec<String>)>,
    table: Option<Entity<CsvView>>,
    tabling: Option<(Job, Task<()>)>,
    against: Option<Against>,
    /// The caret of the text that the tree has followed.
    caret: Option<usize>,
    /// What to choose when the tree of the changed text is there.
    after: Option<Vec<Step>>,
    /// The path at a caret, by the version of the tree.
    crumbs: RefCell<Option<(u64, usize, Vec<Step>)>>,
    next_problem: usize,
    _subs: Vec<gpui::Subscription>,
}

impl gpui::EventEmitter<TreeEvent> for TreeView {}

impl gpui::Focusable for TreeView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn field(cx: &mut Context<TreeView>) -> Entity<Editor> {
    cx.new(|cx| {
        let mut e = Editor::scratch("", cx);
        e.buffer.auto_pairs = false;
        e.is_field = true;
        e
    })
}

fn set_text(f: &Entity<Editor>, text: &str, cx: &mut App) {
    f.update(cx, |f, cx| {
        f.buffer.set_text(text);
        f.buffer.select_all();
        cx.notify();
    });
}

impl TreeView {
    pub fn for_editor(editor: &Entity<Editor>, format: Format, mode: Mode, cx: &mut Context<Self>) -> Self {
        let follow = cx.observe(editor, |this: &mut Self, ed, cx| this.editor_changed(&ed, cx));
        let mut v = Self::build(Host::Editor(editor.downgrade()), format, mode, cx);
        v._subs.push(follow);
        v.read(false, cx);
        v
    }

    /// A tree of a text that is no editor's; `has_text`: its owner shows that text too.
    pub fn for_source(source: Option<Source>, format: Format, has_text: bool, cx: &mut Context<Self>) -> Self {
        let mut v = Self::build(Host::Given(source, false), format, Mode::Tree, cx);
        v.has_text = has_text;
        v.read(false, cx);
        v
    }

    fn build(host: Host, format: Format, mode: Mode, cx: &mut Context<Self>) -> Self {
        let (search, one, long) = (field(cx), field(cx), field(cx));
        let subs = vec![
            cx.observe(&search, |this: &mut Self, _, cx| this.search_changed(cx)),
            cx.observe(&one, |this: &mut Self, _, cx| {
                this.refused = None;
                cx.notify();
            }),
            cx.observe(&long, |this: &mut Self, _, cx| {
                this.refused = None;
                cx.notify();
            }),
        ];
        let nothing = Node::new(None, 0..0, Kind::Root);
        TreeView {
            title: String::new(),
            format,
            has_text: matches!(host, Host::Editor(_)),
            host,
            mode,
            focus: cx.focus_handle(),
            tree: None,
            given: 0,
            error: None,
            work: None,
            rows: RefCell::new(Rows::new(nothing)),
            chain: Vec::new(),
            selected: 0,
            top: 0.,
            area: Rc::default(),
            bar: Default::default(),
            map: Rc::default(),
            dragging: false,
            search,
            keys: true,
            values: true,
            found: None,
            searching: None,
            lost: None,
            editing: None,
            refused: None,
            field: one,
            long,
            panel: false,
            facts: None,
            list: None,
            table: None,
            tabling: None,
            against: None,
            caret: None,
            after: None,
            crumbs: RefCell::default(),
            next_problem: 0,
            _subs: subs,
        }
    }

    pub fn editor(&self) -> Option<Entity<Editor>> {
        match &self.host {
            Host::Editor(e) => e.upgrade(),
            Host::Given(..) => None,
        }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// The owner of the text shows the tree again.
    pub fn back(&mut self) {
        if self.mode == Mode::Text {
            self.mode = Mode::Tree;
        }
    }

    pub fn tree(&self) -> Option<&Arc<Tree>> {
        self.tree.as_ref().map(|t| &t.1)
    }

    /// The fields that take typed text.
    pub fn fields(&self) -> [Entity<Editor>; 3] {
        [self.search.clone(), self.field.clone(), self.long.clone()]
    }

    /// The table, while it is shown.
    pub fn table(&self) -> Option<&Entity<CsvView>> {
        self.table.as_ref().filter(|_| self.mode == Mode::Table)
    }

    /// Another text to show, or the same one changed.
    pub fn set_source(&mut self, source: Source, writable: bool, cx: &mut Context<Self>) {
        if let Host::Given(s, w) = &mut self.host {
            (*s, *w) = (Some(source), writable);
            self.given += 1;
            self.read(false, cx);
        }
    }

    pub fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.commit(cx);
        let beside = mode == Mode::Split && self.mode != Mode::Text;
        self.mode = mode;
        match mode {
            Mode::Table => self.show_table(window, cx),
            // What was looked at stays: the text goes to it.
            Mode::Split if beside => self.text_follows(cx),
            Mode::Split | Mode::Tree => self.follow_caret(cx),
            Mode::Text => {}
        }
        self.focus(window, cx);
        cx.emit(TreeEvent::Mode(mode));
        cx.notify();
    }

    /// The keys go to what is shown; beside a text, to the text.
    pub fn focus(&self, window: &mut Window, cx: &App) {
        match (self.mode, self.editor(), self.table()) {
            (Mode::Text | Mode::Split, Some(ed), _) => window.focus(&gpui::Focusable::focus_handle(ed.read(cx), cx)),
            (_, _, Some(t)) => t.read(cx).focus(window, cx),
            _ => window.focus(&self.focus),
        }
    }

    pub fn has_keys(&self, window: &Window) -> bool {
        self.mode != Mode::Text && self.focus.is_focused(window)
    }

    fn status(&self, s: impl Into<String>, cx: &mut Context<Self>) {
        cx.emit(TreeEvent::Status(s.into()));
    }

    // --- Reading ------------------------------------------------------------------------------

    /// The version of the text now.
    fn version(&self, cx: &App) -> u64 {
        match &self.host {
            Host::Editor(e) => e.upgrade().map_or(0, |e| e.read(cx).buffer.version()),
            Host::Given(..) => self.given,
        }
    }

    /// The tree is that of the text as it is now.
    fn fresh(&self, cx: &App) -> bool {
        self.tree.as_ref().is_some_and(|t| t.0 == self.version(cx))
    }

    fn editor_changed(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) {
        let version = ed.read(cx).buffer.version();
        if self.tree.as_ref().is_some_and(|t| t.0 == version) {
            if self.mode == Mode::Split {
                self.follow_caret(cx);
            }
            return;
        }
        self.read(true, cx);
    }

    /// Reads the text in the background; a newer text replaces the work on an older one.
    fn read(&mut self, wait: bool, cx: &mut Context<Self>) {
        if let Some((job, _)) = self.work.take() {
            job.cancel();
        }
        let job = Job::default();
        let format = self.format;
        let j = job.clone();
        let task = cx.spawn(async move |this, cx| {
            if wait {
                cx.background_executor().timer(DEBOUNCE).await;
            }
            let Ok(Some((version, source))) = this.update(cx, |v, cx| {
                let source = match &v.host {
                    Host::Editor(e) => Source::Text(e.upgrade()?.read(cx).buffer.rope().clone()),
                    Host::Given(s, _) => s.clone()?,
                };
                Some((v.version(cx), source))
            }) else {
                return;
            };
            let read = cx.background_executor().spawn(async move { Tree::read(source, format, &j) }).await;
            let _ = this.update(cx, |v, cx| {
                if let Some(read) = read.filter(|_| v.version(cx) == version) {
                    v.work = None;
                    match read {
                        Ok(t) => v.show(version, Arc::new(t), cx),
                        // The tree of the last text without an error stays, and says so.
                        Err(e) => v.error = Some(e),
                    }
                    cx.notify();
                }
            });
        });
        self.work = Some((job, task));
        cx.notify();
    }

    fn show(&mut self, version: u64, tree: Arc<Tree>, cx: &mut Context<Self>) {
        self.error = None;
        self.next_problem = 0;
        let mut rows = Rows::new(tree.top());
        let before = self.tree.take();
        let chosen = match &before {
            Some((_, old)) => {
                rows.reopen(&tree, &self.rows.borrow().opened(old));
                self.after.take().or_else(|| Some(path::steps(old, &self.chain)))
            }
            None => {
                open_first(&tree, &mut rows);
                None
            }
        };
        *self.rows.get_mut() = rows;
        // What is being typed belongs to a value of the old text.
        let typing = self.editing.take().map(|e| e.what);
        self.tree = Some((version, tree.clone()));
        self.chain.clear();
        match chosen {
            Some(steps) => {
                let chain = match path::follow(&tree, &steps) {
                    Ok(c) => Some(c),
                    // It is gone: what was around it.
                    Err(n) => path::follow(&tree, &steps[..n]).ok(),
                };
                if let Some(c) = chain.filter(|c| !c.is_empty()) {
                    self.choose(c, false, cx);
                }
            }
            None => self.follow_caret(cx),
        }
        if self.chain.is_empty() && !self.rows.get_mut().is_empty() {
            self.select(self.selected, cx);
        }
        if typing.is_some() {
            self.refused = Some(tr("The text has changed").into());
        }
        self.look(cx);
        if self.mode == Mode::Table {
            self.fill_table(true, cx);
        }
        if self.against.is_some() {
            self.compare_again(cx);
        }
    }

    // --- Choosing -----------------------------------------------------------------------------

    fn select(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(tree) = self.tree().cloned() else { return };
        let rows = self.rows.get_mut();
        let Some(p) = rows.place(row.min(rows.len().saturating_sub(1))) else { return };
        self.chain = rows.chain(&tree, p);
        self.selected = row.min(rows.len() - 1);
        self.chosen(cx);
    }

    /// Chooses a value anywhere in the text, opening what is around it.
    fn choose(&mut self, chain: Vec<Node>, centered: bool, cx: &mut Context<Self>) {
        let rows = self.rows.get_mut();
        let Some(row) = rows.reveal(&chain) else { return };
        let Some(p) = rows.place(row) else { return };
        let Some(tree) = self.tree.as_ref().map(|t| t.1.clone()) else { return };
        self.chain = self.rows.get_mut().chain(&tree, p);
        self.selected = row;
        let shown = self.shown_rows();
        if centered && !(self.top..self.top + shown - 1.).contains(&(row as f64)) {
            self.scroll_to(row as f64 - shown / 2.);
        }
        self.chosen(cx);
    }

    fn chosen(&mut self, cx: &mut Context<Self>) {
        let (row, shown) = (self.selected as f64, self.shown_rows());
        if row < self.top {
            self.scroll_to(row);
        } else if row + 1. > self.top + shown {
            self.scroll_to(row + 1. - shown);
        }
        if self.editing.as_ref().is_some_and(|e| self.node().is_none_or(|n| !n.is(&e.node))) {
            self.editing = None;
            self.refused = None;
        }
        cx.notify();
    }

    fn node(&self) -> Option<&Node> {
        self.chain.last()
    }

    /// How many rows fit.
    fn shown_rows(&self) -> f64 {
        (f64::from(f32::from(self.area.get().size.height)) / paint::row_h() as f64).max(1.)
    }

    fn scroll_to(&mut self, top: f64) {
        let most = (self.rows.get_mut().len() as f64 - self.shown_rows()).max(0.);
        self.top = top.clamp(0., most);
    }

    /// The path of the chosen value.
    pub fn path(&self) -> Vec<Step> {
        self.tree().map(|t| path::steps(t, &self.chain)).unwrap_or_default()
    }

    /// The path of a place in the text: that of the caret, while the text is on screen.
    pub fn path_at_caret(&self, cx: &App) -> Vec<Step> {
        let Some((version, tree)) = &self.tree else { return Vec::new() };
        let caret = match (self.mode, self.editor()) {
            (Mode::Text | Mode::Split, Some(ed)) => caret(ed.read(cx)),
            _ => return self.path(),
        };
        let mut known = self.crumbs.borrow_mut();
        match &*known {
            Some((v, at, steps)) if (*v, *at) == (*version, caret) || *version != self.version(cx) => steps.clone(),
            _ => {
                let steps = path::steps(tree, &tree.locate(caret));
                *known = Some((*version, caret, steps.clone()));
                steps
            }
        }
    }

    /// Beside the text: the value at the caret is the chosen one.
    fn follow_caret(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.editor() else { return };
        if self.mode == Mode::Text || !self.fresh(cx) {
            return;
        }
        let at = caret(ed.read(cx));
        if self.caret.replace(at) == Some(at) {
            return;
        }
        let chain = self.tree().map(|t| t.locate(at)).unwrap_or_default();
        if !chain.is_empty() {
            self.choose(chain, true, cx);
        }
    }

    /// The chosen value in the text, with the caret there.
    fn show_in_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.node().map(|n| n.extent().start) else { return };
        match self.editor() {
            Some(ed) => {
                if self.mode != Mode::Split {
                    self.set_mode(Mode::Text, window, cx);
                }
                self.caret = Some(at);
                ed.update(cx, |e, cx| e.go_to_byte(at, cx));
                self.focus(window, cx);
            }
            None => cx.emit(TreeEvent::Show(at)),
        }
    }

    /// Beside the text, what is chosen in the tree is shown there.
    fn text_follows(&mut self, cx: &mut Context<Self>) {
        if self.mode != Mode::Split || !self.fresh(cx) {
            return;
        }
        if let (Some(at), Some(ed)) = (self.node().map(|n| n.extent().start), self.editor()) {
            self.caret = Some(at);
            ed.update(cx, |e, cx| e.go_to_byte(at, cx));
        }
    }

    fn set_open(&mut self, row: usize, open: bool, cx: &mut Context<Self>) {
        let Some(tree) = self.tree().cloned() else { return };
        let rows = self.rows.get_mut();
        let Some(p) = rows.place(row) else { return };
        rows.set_open(&tree, p, open);
        // The chosen row moves with what opens above it; hidden in what folds, that one is chosen.
        if let Some(now) = rows.nearest(&self.chain) {
            self.selected = now;
            if let Some(p) = rows.place(now) {
                self.chain = rows.chain(&tree, p);
            }
        }
        self.scroll_to(self.top);
        cx.notify();
    }

    fn open_all(&mut self, cx: &mut Context<Self>) {
        let Some(tree) = self.tree().cloned() else { return };
        let row = self.selected;
        let rows = self.rows.get_mut();
        let Some(p) = rows.place(row) else { return };
        if !rows.open_all(&tree, Some(p), usize::MAX) {
            self.status(trf("Opened the first {n}: there are more", &[("n", &crate::csv_view::thousands(datatree::rows::OPEN_AT_ONCE))]), cx);
        }
        cx.notify();
    }

    /// Everything folded but the first levels.
    fn fold_to(&mut self, depth: usize, cx: &mut Context<Self>) {
        let Some(tree) = self.tree().cloned() else { return };
        let rows = self.rows.get_mut();
        rows.fold_all();
        rows.open_all(&tree, None, depth);
        let row = rows.nearest(&self.chain).unwrap_or(0);
        self.select(row, cx);
        self.scroll_to(self.top);
    }

    // --- Searching ----------------------------------------------------------------------------

    fn search_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.search.read(cx).text_string().trim().to_string();
        if self.found.as_ref().map_or("", |f| f.query.text.as_str()) == text {
            return;
        }
        self.lost = None;
        self.found = (!text.is_empty()).then(|| {
            let query = find::Query { text: text.clone(), keys: self.keys, values: self.values, case: false };
            Found { matcher: find::Matcher::new(&text, false), query, hits: None, at: None }
        });
        self.look(cx);
        cx.notify();
    }

    /// Searches the present text for the present query, in the background.
    fn look(&mut self, cx: &mut Context<Self>) {
        if let Some((job, _)) = self.searching.take() {
            job.cancel();
        }
        let Some(tree) = self.tree().cloned() else { return };
        let Some(f) = &mut self.found else { return };
        if path::read(&f.query.text, self.format).is_some() {
            // A path leads to one place: Enter goes there.
            f.hits = None;
            return;
        }
        let (query, job) = (f.query.clone(), Job::default());
        let j = job.clone();
        let work = cx.background_executor().spawn(async move { find::find(&tree, &query, &j) });
        let task = cx.spawn(async move |this, cx| {
            let hits = work.await;
            let _ = this.update(cx, |v, cx| {
                v.searching = None;
                if let (Some(f), Some(h)) = (&mut v.found, hits) {
                    f.hits = Some(Arc::new(h));
                    cx.notify();
                }
            });
        });
        self.searching = Some((job, task));
    }

    fn toggle_scope(&mut self, keys: bool, cx: &mut Context<Self>) {
        let on = if keys { &mut self.keys } else { &mut self.values };
        *on = !*on;
        if !self.keys && !self.values {
            // Neither would find nothing.
            *(if keys { &mut self.values } else { &mut self.keys }) = true;
        }
        if let Some(f) = &mut self.found {
            (f.query.keys, f.query.values, f.hits, f.at) = (self.keys, self.values, None, None);
        }
        self.look(cx);
        cx.notify();
    }

    /// F3 and Shift+F3, from the chosen value on. A path goes to its value.
    pub fn go_found(&mut self, forward: bool, cx: &mut Context<Self>) {
        let (Some(tree), Some(f)) = (self.tree().cloned(), &mut self.found) else { return };
        if let Some(steps) = path::read(&f.query.text, self.format) {
            self.go_to_path(&steps, cx);
            return;
        }
        let Some(hits) = f.hits.clone().filter(|h| !h.at.is_empty()) else { return };
        let here = self.chain.last().map(|n| n.extent());
        let next = match (f.at.filter(|i| here.as_ref().is_some_and(|h| hits.at.get(*i).is_some_and(|a| h.contains(a)))), here) {
            (Some(i), _) if forward => (i + 1) % hits.at.len(),
            (Some(i), _) => (i + hits.at.len() - 1) % hits.at.len(),
            (None, Some(h)) if forward => hits.at.partition_point(|a| *a < h.start) % hits.at.len(),
            (None, Some(h)) => (hits.at.partition_point(|a| *a < h.start) + hits.at.len() - 1) % hits.at.len(),
            (None, None) => 0,
        };
        f.at = Some(next);
        let chain = tree.locate(hits.at[next]);
        self.choose(chain, true, cx);
        self.text_follows(cx);
    }

    /// Goes to a path; says where one that leads nowhere ends.
    pub fn go_to_path(&mut self, steps: &[Step], cx: &mut Context<Self>) -> bool {
        let Some(tree) = self.tree().cloned() else { return false };
        match path::follow(&tree, steps) {
            Ok(chain) => {
                self.lost = None;
                if chain.is_empty() {
                    self.select(0, cx);
                } else {
                    self.choose(chain, true, cx);
                }
                self.text_follows(cx);
                true
            }
            Err(n) => {
                if let Ok(chain) = path::follow(&tree, &steps[..n]) {
                    if !chain.is_empty() {
                        self.choose(chain, true, cx);
                    }
                }
                self.lost = Some(trf("There is no {name} here", &[("name", &path::label(&steps[n]))]));
                cx.notify();
                false
            }
        }
    }

    fn next_problem(&mut self, cx: &mut Context<Self>) {
        let Some(tree) = self.tree().cloned() else { return };
        let first = &tree.problems.first;
        let Some(p) = first.get(self.next_problem % first.len().max(1)) else { return };
        self.next_problem += 1;
        let chain = tree.locate(p.at);
        if !chain.is_empty() {
            self.choose(chain, true, cx);
        }
        self.status(tr(p.message), cx);
        if let (Mode::Split, Some(ed)) = (self.mode, self.editor()) {
            self.caret = Some(p.at);
            ed.update(cx, |e, cx| e.go_to_byte(p.at, cx));
        }
    }

    // --- Changing -----------------------------------------------------------------------------

    fn writable(&self) -> bool {
        match &self.host {
            Host::Editor(_) => true,
            Host::Given(_, w) => *w,
        }
    }

    /// Writes changes of the text; `then` is chosen in what comes out.
    fn write(&mut self, edits: Result<Vec<edit::Edit>, String>, then: Option<Vec<Step>>, cx: &mut Context<Self>) -> bool {
        let edits = match edits {
            Ok(e) if !self.writable() || self.error.is_some() || !self.fresh(cx) => {
                let why = if self.writable() { tr("The text has changed: try again") } else { tr("This text is only for reading") };
                drop(e);
                self.refused = Some(why.into());
                self.status(why, cx);
                return false;
            }
            Ok(e) => e,
            Err(e) => {
                self.refused = Some(e.clone());
                self.status(e, cx);
                return false;
            }
        };
        (self.editing, self.refused) = (None, None);
        if edits.is_empty() {
            return true;
        }
        self.after = then;
        match self.editor() {
            Some(ed) => {
                // Read at once, not after the pause for typing.
                let first = edits.iter().map(|e| e.0.start).min();
                ed.update(cx, |e, cx| {
                    let rope = e.buffer.rope();
                    let ranges = edits.into_iter().map(|(r, s)| (rope.byte_to_char(r.start)..rope.byte_to_char(r.end), s)).collect();
                    e.buffer.own_undo_step(|b| b.replace_ranges(ranges));
                    if let Some(at) = first {
                        e.go_to_byte(at, cx);
                    }
                });
                self.caret = Some(caret(ed.read(cx)));
                self.read(false, cx);
            }
            None => cx.emit(TreeEvent::Edit(edits)),
        }
        cx.notify();
        true
    }

    fn edit_value(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(tree), Some(n)) = (self.tree().cloned(), self.node().cloned()) else { return };
        if n.opens() || (n.kind.is_container() && n.kind != Kind::Element) {
            // A container is opened: there is nothing to type in one.
            if self.mode != Mode::Table && n.opens() {
                let open = self.rows.get_mut().place(self.selected).is_some_and(|p| self.rows.borrow().is_open(p));
                self.set_open(self.selected, !open, cx);
            }
            return;
        }
        if !self.writable() {
            self.panel = true;
            cx.notify();
            return;
        }
        let (text, cut) = tree.value(&n, MAX_EDITED);
        if cut {
            self.status(tr("This value is too long to edit here: change it in the text"), cx);
            return;
        }
        let long = self.mode == Mode::Table || text.len() > MAX_INLINE || text.contains('\n');
        let (what, f) = if long { (Typing::Panel, &self.long) } else { (Typing::Value, &self.field) };
        self.panel |= long;
        set_text(f, &text, cx);
        window.focus(&gpui::Focusable::focus_handle(f.read(cx), cx));
        self.editing = Some(Editing { what, node: n, before: text });
        self.refused = None;
        cx.notify();
    }

    fn edit_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(tree), Some(n)) = (self.tree().cloned(), self.node().cloned()) else { return };
        let Some(name) = tree.key(&n).filter(|_| self.writable() && self.mode != Mode::Table) else { return };
        set_text(&self.field, &name, cx);
        window.focus(&gpui::Focusable::focus_handle(self.field.read(cx), cx));
        self.editing = Some(Editing { what: Typing::Key, node: n, before: name });
        self.refused = None;
        cx.notify();
    }

    /// Writes what was typed. False: it cannot be written, and the field stays.
    pub fn commit(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(e) = &self.editing else { return true };
        let f = if e.what == Typing::Panel { &self.long } else { &self.field };
        let typed = f.read(cx).text_string();
        if typed == e.before {
            self.editing = None;
            self.refused = None;
            cx.notify();
            return true;
        }
        let Some(tree) = self.tree().cloned() else { return true };
        let mut then = self.path();
        let edits = match e.what {
            Typing::Key => {
                if let Some(last) = then.last_mut() {
                    *last = match last {
                        Step::Element(..) => Step::Element(typed.clone(), None),
                        Step::Attribute(_) => Step::Attribute(typed.clone()),
                        _ => Step::Key(typed.clone()),
                    };
                }
                edit::rename(&tree, &e.node, &typed)
            }
            _ => edit::set(&tree, &e.node, typed_as(&tree, &e.node, &typed)),
        };
        self.write(edits, Some(then), cx)
    }

    fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.editing, self.refused) = (None, None);
        self.focus_rows(window, cx);
        cx.notify();
    }

    /// The keys go to the rows, the text beside them or not.
    fn focus_rows(&self, window: &mut Window, cx: &App) {
        match self.table() {
            Some(t) => t.read(cx).focus(window, cx),
            None => window.focus(&self.focus),
        }
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let (Some(tree), Some(n)) = (self.tree().cloned(), self.node().cloned()) else { return };
        let parent = self.chain.len().checked_sub(2).map_or_else(|| tree.root().clone(), |i| self.chain[i].clone());
        // The next one is chosen, or the one before the last.
        let mut then = self.path();
        then.pop();
        let rest = (parent.count > 1).then(|| {
            let i = if n.index + 1 < parent.count { n.index + 1 } else { n.index - 1 };
            tree.page(&parent, i / datatree::PAGE).get(i % datatree::PAGE).cloned()
        });
        if let Some(next) = rest.flatten() {
            let mut step = path::step(&tree, &next);
            if let (Step::Index(i), true) = (&mut step, next.index > n.index) {
                *i -= 1;
            }
            then.push(step);
        }
        self.write(edit::remove(&tree, &parent, &n), Some(then), cx);
    }

    fn duplicate(&mut self, cx: &mut Context<Self>) {
        let (Some(tree), Some(n)) = (self.tree().cloned(), self.node().cloned()) else { return };
        let mut then = self.path();
        match then.last_mut() {
            Some(Step::Index(i)) => *i += 1,
            Some(Step::Key(k)) => k.push_str(" copy"),
            _ => {}
        }
        self.write(edit::duplicate(&tree, &n), Some(then), cx);
    }

    // --- The menu's actions -------------------------------------------------------------------

    pub fn can(&self, what: Do) -> bool {
        let Some(n) = self.node() else { return false };
        match what {
            Do::Edit => self.writable() && !n.opens() && (!n.kind.is_container() || n.kind == Kind::Element),
            Do::Rename => self.writable() && n.key.is_some() && self.mode != Mode::Table,
            Do::Duplicate => self.writable() && n.kind != Kind::Attribute,
            Do::Remove => self.writable(),
            Do::OpenAll => n.opens() && self.mode != Mode::Table,
            Do::FoldAll => self.mode != Mode::Table,
            Do::AsTable => self.mode != Mode::Table && self.nearest_list().is_some(),
            Do::Copy(Style::XPath) => self.format == Format::Xml,
            Do::Copy(_) => self.format != Format::Xml,
            Do::ShowInText => self.has_text,
            Do::CopyValue | Do::Panel => true,
        }
    }

    pub fn run(&mut self, what: Do, window: &mut Window, cx: &mut Context<Self>) {
        match what {
            Do::Edit => self.edit_value(window, cx),
            Do::Rename => self.edit_key(window, cx),
            Do::Duplicate => self.duplicate(cx),
            Do::Remove => self.remove(cx),
            Do::CopyValue => self.copy_value(cx),
            Do::Copy(style) => self.copy_path(style, cx),
            Do::OpenAll => self.open_all(cx),
            Do::FoldAll => self.fold_to(1, cx),
            Do::ShowInText => self.show_in_text(window, cx),
            Do::AsTable => self.set_mode(Mode::Table, window, cx),
            Do::Panel => {
                self.panel = !self.panel;
                cx.notify();
            }
        }
    }

    /// A text without its quotes, anything else as it is written.
    fn copy_value(&mut self, cx: &mut Context<Self>) {
        /// The clipboard takes its text on the UI thread.
        const MOST: usize = 16 << 20;
        let (Some(tree), Some(n)) = (self.tree(), self.node()) else { return };
        let (text, cut) = match n.kind {
            Kind::Element if n.text.is_none() => tree.raw(n.start..n.end, MOST),
            Kind::Object | Kind::Array | Kind::Root => tree.raw(n.start..n.end, MOST),
            _ => tree.value(n, MOST),
        };
        if cut {
            return self.status(trf("The value is larger than {size}: it was not copied", &[("size", &crate::file_open::size_label(MOST as u64))]), cx);
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.status(tr("Copied the value"), cx);
    }

    /// The path in the style of the format: `$.a[3]`, or XPath.
    pub fn own_style(&self) -> Style {
        if self.format == Format::Xml { Style::XPath } else { Style::Path }
    }

    pub fn copy_path(&mut self, style: Style, cx: &mut Context<Self>) {
        let text = path::write(&self.path_at_caret(cx), style);
        self.status(trf("Copied {text}", &[("text", &text)]), cx);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    // --- The table ----------------------------------------------------------------------------

    /// The list that the table shows: around the chosen value, else the first one at the top.
    fn nearest_list(&self) -> Option<Vec<Node>> {
        let tree = self.tree()?;
        for i in (0..self.chain.len()).rev() {
            if table::fits(tree, &self.chain[i]) {
                return Some(self.chain[..=i].to_vec());
            }
        }
        let top = tree.top();
        if table::fits(tree, &top) {
            return Some(if top.kind == Kind::Root { Vec::new() } else { vec![top] });
        }
        let under: Vec<Node> = if top.kind == Kind::Root { Vec::new() } else { vec![top.clone()] };
        let inside = tree.page(&top, 0).into_iter().find(|n| table::fits(tree, n))?;
        Some(under.into_iter().chain([inside]).collect())
    }

    fn show_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let steps = self.nearest_list().and_then(|c| Some(path::steps(self.tree()?, &c)));
        self.list = steps.map(|s| (s, Vec::new()));
        if self.table.is_none() {
            let t = cx.new(|cx| CsvView::for_rows(window, cx));
            t.update(cx, |t, _| t.of_tree = true);
            self._subs.push(cx.subscribe_in(&t, window, |this: &mut Self, _, ev: &CsvEvent, window, cx| match ev {
                CsvEvent::Cell(row, column) => this.open_cell(*row, *column, window, cx),
                CsvEvent::Status(s) => this.status(s.clone(), cx),
                CsvEvent::ModeChanged(_) => {}
            }));
            self.table = Some(t);
        }
        self.fill_table(false, cx);
    }

    /// Builds the rows of the table in the background.
    fn fill_table(&mut self, same: bool, cx: &mut Context<Self>) {
        if let Some((job, _)) = self.tabling.take() {
            job.cancel();
        }
        let (Some(tree), Some((steps, _)), Some(view)) = (self.tree().cloned(), &self.list, self.table.clone()) else { return };
        let list = match path::follow(&tree, steps) {
            Ok(chain) => chain.last().cloned().unwrap_or_else(|| tree.root().clone()),
            Err(_) => {
                self.list = None;
                return cx.notify();
            }
        };
        let job = Job::default();
        let j = job.clone();
        let work = cx.background_executor().spawn(async move { table::build(&tree, &list, &j) });
        let task = cx.spawn(async move |this, cx| {
            let Some(built) = work.await else { return };
            let _ = this.update(cx, |v, cx| {
                v.tabling = None;
                if built.left_out > 0 {
                    v.status(trf("{n} columns more are not shown", &[("n", &built.left_out.to_string())]), cx);
                }
                if let Some(l) = &mut v.list {
                    l.1 = built.columns;
                }
                view.update(cx, |t, cx| t.set_rows(built.text.into(), Some(true), same, cx));
                cx.notify();
            });
        });
        self.tabling = Some((job, task));
    }

    /// Enter or a double click in the table: the value is edited under it, a nested one is
    /// shown in the tree.
    fn open_cell(&mut self, row: usize, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(tree), Some((steps, columns))) = (self.tree().cloned(), &self.list) else { return };
        let Ok(mut chain) = path::follow(&tree, steps) else { return };
        let list = chain.last().cloned().unwrap_or_else(|| tree.root().clone());
        let Some((item, cell)) = columns.get(column).and_then(|c| table::at(&tree, &list, row, c)) else { return };
        let Some(cell) = cell else { return self.status(tr("This item has no such key"), cx) };
        if !cell.is(&item) {
            chain.push(item);
        }
        chain.push(cell);
        let nested = chain.last().is_some_and(Node::opens);
        self.choose(chain, true, cx);
        if nested {
            self.set_open(self.selected, true, cx);
            self.set_mode(Mode::Tree, window, cx);
        } else {
            self.edit_value(window, cx);
        }
    }

    // --- Comparing ----------------------------------------------------------------------------

    /// Compares with another file by path. `None` ends it.
    pub fn compare_with(&mut self, other: Option<(String, Source, Format)>, cx: &mut Context<Self>) {
        let Some((name, source, format)) = other else {
            self.against = None;
            return cx.notify();
        };
        let work = cx.background_executor().spawn(async move { Tree::read(source, format, &Job::default()) });
        cx.spawn(async move |this, cx| {
            let read = work.await;
            let _ = this.update(cx, |v, cx| match read {
                Some(Ok(t)) => {
                    v.against = Some(Against { name, tree: Arc::new(t), list: None, at: 0, scroll: Default::default(), bar: Default::default(), _work: None });
                    v.compare_again(cx);
                }
                Some(Err(e)) => v.status(trf("Cannot read {name}: {error}", &[("name", &name), ("error", &e)]), cx),
                None => {}
            });
        })
        .detach();
    }

    fn compare_again(&mut self, cx: &mut Context<Self>) {
        let (Some(mine), Some(a)) = (self.tree().cloned(), &mut self.against) else { return };
        let other = a.tree.clone();
        let work = cx.background_executor().spawn(async move { diff::compare(&other, &mine, &Job::default()) });
        a._work = Some(cx.spawn(async move |this, cx| {
            let list = work.await;
            let _ = this.update(cx, |v, cx| {
                if let Some(a) = &mut v.against {
                    a.list = list.map(Arc::new);
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn go_to_difference(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(a) = &mut self.against else { return };
        let Some(d) = a.list.as_ref().and_then(|l| l.list.get(i)).cloned() else { return };
        a.at = i;
        a.scroll.scroll_to_item(i, gpui::ScrollStrategy::Center);
        let there = &d.path[..d.path.len() - (d.change == diff::Change::Removed) as usize];
        if let Some(Ok(chain)) = self.tree().map(|t| path::follow(t, there)).filter(|c| c.as_ref().is_ok_and(|c| !c.is_empty())) {
            self.choose(chain, true, cx);
            self.text_follows(cx);
        }
        cx.notify();
    }

    // --- Keys ---------------------------------------------------------------------------------

    /// The keys of the rows and of the fields; false: not for this view.
    pub fn key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.mode == Mode::Text {
            return false;
        }
        let focused = |f: &Entity<Editor>, cx: &App| gpui::Focusable::focus_handle(f.read(cx), cx).is_focused(window);
        let m = &k.modifiers;
        if self.editing.is_some() && (focused(&self.field, cx) || focused(&self.long, cx)) {
            match k.key.as_str() {
                "enter" if !m.shift && !m.control && !m.alt => {
                    if self.commit(cx) {
                        self.focus_rows(window, cx);
                    }
                }
                "escape" => self.cancel_edit(window, cx),
                "tab" if !m.modified() => {
                    if self.commit(cx) {
                        self.focus_rows(window, cx);
                    }
                }
                _ => return false,
            }
            return true;
        }
        if focused(&self.search, cx) {
            match k.key.as_str() {
                "enter" => self.go_found(!m.shift, cx),
                "down" | "tab" if !m.modified() => self.focus_rows(window, cx),
                "escape" => {
                    set_text(&self.search, "", cx);
                    self.search_changed(cx);
                    self.focus_rows(window, cx);
                }
                _ => return false,
            }
            return true;
        }
        if !self.focus.is_focused(window) || self.mode == Mode::Table {
            return false;
        }
        self.row_key(k, window, cx)
    }

    fn row_key(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (len, page) = (self.rows.get_mut().len(), self.shown_rows() as usize);
        if len == 0 {
            return false;
        }
        let m = &k.modifiers;
        let to = match (k.key.as_str(), m.control, m.shift || m.alt || m.platform) {
            ("up", false, false) => Some(self.selected.saturating_sub(1)),
            ("down", false, false) => Some(self.selected + 1),
            ("home", _, false) => Some(0),
            ("end", _, false) => Some(len - 1),
            ("pageup", false, false) => Some(self.selected.saturating_sub(page.max(2) - 1)),
            ("pagedown", false, false) => Some(self.selected + page.max(2) - 1),
            _ => None,
        };
        if let Some(row) = to {
            self.select(row.min(len - 1), cx);
            self.text_follows(cx);
            return true;
        }
        let place = self.rows.get_mut().place(self.selected);
        let open = place.is_some_and(|p| self.rows.borrow().is_open(p));
        let opens = self.node().is_some_and(Node::opens);
        match (k.key.as_str(), m.control, m.shift, m.alt || m.platform) {
            ("right", false, false, false) if opens && !open => self.set_open(self.selected, true, cx),
            ("right", false, false, false) => {
                if opens {
                    self.select(self.selected + 1, cx);
                    self.text_follows(cx);
                }
            }
            ("left", false, false, false) if open => self.set_open(self.selected, false, cx),
            ("left", false, false, false) => {
                if let Some(row) = place.and_then(|p| self.rows.borrow().parent_row(p)) {
                    self.select(row, cx);
                    self.text_follows(cx);
                }
            }
            ("enter", false, false, false) => self.edit_value(window, cx),
            ("enter", true, false, false) => self.show_in_text(window, cx),
            ("f2", false, false, false) => self.edit_key(window, cx),
            ("delete", false, false, false) => self.remove(cx),
            ("d", true, false, false) => self.duplicate(cx),
            ("c", true, false, false) => self.copy_value(cx),
            ("c", true, true, false) => {
                let text = path::write(&self.path(), self.own_style());
                self.status(trf("Copied {text}", &[("text", &text)]), cx);
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            ("space", false, false, false) => self.run(Do::Panel, window, cx),
            ("f3", false, back, false) => self.go_found(!back, cx),
            ("escape", false, false, false) if self.against.is_some() => self.compare_with(None, cx),
            ("escape", false, false, false) if self.panel => self.run(Do::Panel, window, cx),
            ("8", false, true, false) | ("*", false, _, false) | ("multiply", false, false, false) => self.open_all(cx),
            (d, false, false, false) if d.len() == 1 && matches!(d.as_bytes()[0], b'1'..=b'9') => self.fold_to((d.as_bytes()[0] - b'0') as usize, cx),
            _ => return false,
        }
        true
    }

    /// Goes to the search field.
    pub fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.table() {
            return window.focus(&gpui::Focusable::focus_handle(t.read(cx).filter_field().read(cx), cx));
        }
        self.search.update(cx, |s, _| s.buffer.select_all());
        window.focus(&gpui::Focusable::focus_handle(self.search.read(cx), cx));
        cx.notify();
    }

    /// The text that is shown.
    /// The tree is that of the text, or the text is no such thing.
    #[cfg(feature = "smoke")]
    pub fn smoke_ready(&self, cx: &App) -> bool {
        self.work.is_none() && (self.error.is_some() || self.fresh(cx))
    }

    #[cfg(feature = "smoke")]
    pub fn smoke_differences(&self) -> Option<usize> {
        self.against.as_ref()?.list.as_ref().map(|l| l.list.len())
    }
}

fn caret(ed: &Editor) -> usize {
    let rope = ed.buffer.rope();
    rope.char_to_byte(ed.buffer.primary().head.min(rope.len_chars()))
}

/// A text stays a text; a number, a word or nothing takes any value of the format, and a word
/// that is none of them becomes a text only in quotes.
fn typed_as<'a>(tree: &Tree, n: &Node, typed: &'a str) -> Typed<'a> {
    let literal = matches!(n.kind, Kind::Number | Kind::Bool | Kind::Null | Kind::Missing | Kind::Other) && tree.format != Format::Xml;
    if literal { Typed::Literal(typed) } else { Typed::Text(typed) }
}

/// What is open at first: small documents whole, a single container at the top, never much.
fn open_first(tree: &Tree, rows: &mut Rows) {
    if tree.stats.values <= 60 {
        rows.open_all(tree, None, usize::MAX);
        return;
    }
    let mut row = 0;
    for _ in 0..4 {
        let Some(p) = rows.place(row) else { return };
        let single = rows.node(tree, p).filter(|n| n.opens() && rows.len() - row <= 12);
        let Some(_) = single else { return };
        rows.set_open(tree, p, true);
        if rows.place(row + 1).and_then(|p| rows.node(tree, p)).is_none_or(|n| n.index != 0 || n.count > 60) {
            return;
        }
        row += 1;
    }
}

/// How a loss of a conversion is said.
pub fn loss_label(l: convert::Loss, n: usize) -> String {
    use convert::Loss as L;
    let s = match l {
        L::Comments => tr("{n} comments are left out"),
        L::Nulls => tr("{n} nulls are left out: TOML has none"),
        L::Tags => tr("{n} tags are left out"),
        L::Anchors => tr("{n} aliases are written out as copies"),
        L::Documents => tr("{n} more documents are left out: only the first one is converted"),
        L::RepeatedKeys => tr("{n} repeated keys: the last value stays"),
        L::Dates => tr("{n} dates become text"),
        L::Numbers => tr("{n} numbers are longer than the format holds"),
        L::NotFinite => tr("{n} infinite numbers or NaN become text"),
        L::Mixed => tr("{n} elements mix text with elements: their order is lost"),
        L::Instructions => tr("{n} instructions and declarations are left out"),
    };
    s.replace("{n}", &n.to_string())
}
