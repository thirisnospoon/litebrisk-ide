//! Context menus (right click) and the main menu (☰): one mechanism for the editor, the project
//! tree and the title bar. A `Submenu` row opens a second menu next to it (hover, click, → or
//! Enter). Keyboard: ↑/↓, Enter, →/← into and out of submenus, Esc. A click outside closes the
//! menu without reaching what is under it.

use super::main_menu::Part;
use super::Workspace;
use crate::editor::Editor;
use crate::theme::ui_px;
use crate::theme::Theme;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, point, px, App, ClipboardItem, Context, Entity, KeyDownEvent, Pixels, Point, Size, Window};
use i18n::{tr, trf};
use keymap::Action;
use std::cell::Cell;
use std::rc::Rc;

pub(super) type MenuFn = Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

#[derive(Clone)]
pub(super) enum Entry {
    Item { label: String, shortcut: String, enabled: bool, run: MenuFn },
    Separator,
    Submenu { label: String, entries: Vec<Entry> },
    /// A color to pick, with a sample of it.
    Color { label: String, color: gpui::Hsla, chosen: bool, run: MenuFn },
}

impl Entry {
    /// Labels of the items, a submenu's own items in brackets (smoke tests).
    #[cfg(feature = "smoke")]
    pub(super) fn labels(&self) -> Vec<String> {
        match self {
            Entry::Item { label, .. } | Entry::Color { label, .. } => vec![label.clone()],
            Entry::Separator => Vec::new(),
            Entry::Submenu { label, entries } => std::iter::once(format!("{label}:")).chain(entries.iter().flat_map(Entry::labels)).collect(),
        }
    }

    fn selectable(&self) -> bool {
        matches!(self, Entry::Item { enabled: true, .. } | Entry::Submenu { .. } | Entry::Color { .. })
    }

    /// The painted height (rows are `ui_px`), so placement and submenus line up at any IDE zoom.
    fn height(&self) -> f32 {
        let h = if matches!(self, Entry::Separator) { 9.0 } else { ITEM_H };
        h * crate::theme::ui_scale()
    }
}

pub(super) struct ContextMenu {
    pub pos: Point<Pixels>,
    pub entries: Vec<Entry>,
    pub selected: Option<usize>,
    /// The open submenu: the row it belongs to and the menu itself.
    child: Option<(usize, Box<ContextMenu>)>,
    /// A row the mouse moved to while a submenu was open: it takes over after a pause.
    pending: Option<usize>,
    /// Where the menu was last painted (after flipping at the window edges).
    placed: Cell<(f32, f32)>,
}

impl ContextMenu {
    fn new(pos: Point<Pixels>, entries: Vec<Entry>) -> Self {
        let placed = Cell::new((f32::from(pos.x), f32::from(pos.y)));
        ContextMenu { pos, entries, selected: None, child: None, pending: None, placed }
    }

    /// The mouse picked row `i`: select it and open its submenu, or close another one.
    fn select_row(&mut self, i: usize) {
        self.selected = Some(i);
        if matches!(self.entries.get(i), Some(Entry::Submenu { .. })) {
            self.open_child(i, false);
        } else {
            self.child = None;
        }
    }

    /// The menu `depth` levels down (0 = this one).
    fn level(&self, depth: usize) -> Option<&ContextMenu> {
        if depth == 0 {
            Some(self)
        } else {
            self.child.as_ref()?.1.level(depth - 1)
        }
    }

    fn level_mut(&mut self, depth: usize) -> Option<&mut ContextMenu> {
        if depth == 0 {
            Some(self)
        } else {
            self.child.as_mut()?.1.level_mut(depth - 1)
        }
    }

    /// The deepest open level.
    fn depth(&self) -> usize {
        self.child.as_ref().map_or(0, |(_, c)| 1 + c.depth())
    }

    fn height(&self) -> f32 {
        self.entries.iter().map(Entry::height).sum::<f32>() + 10.0
    }

    /// Opens the submenu of row `i` (or closes the open one when `i` is not a submenu).
    fn open_child(&mut self, i: usize, select_first: bool) {
        if self.child.as_ref().is_some_and(|(j, _)| *j == i) && !select_first {
            return;
        }
        self.child = None;
        let Some(Entry::Submenu { entries, .. }) = self.entries.get(i) else { return };
        let (x, y) = self.placed.get();
        let top: f32 = self.entries[..i].iter().map(Entry::height).sum();
        let mut sub = ContextMenu::new(point(px(x + MENU_W - 6.0), px(y + top)), entries.clone());
        if select_first {
            sub.selected = sub.entries.iter().position(Entry::selectable);
        }
        self.child = Some((i, Box::new(sub)));
    }
}

const ITEM_H: f32 = 26.0;
/// How long the mouse rests on another row before it replaces the open submenu.
const SUBMENU_DELAY_MS: u64 = 150;
/// Wide enough for the longest Run entries with their shortcuts ("Debug Context
/// Configuration  Ctrl+Shift+F9").
const MENU_W: f32 = 300.0;

impl Workspace {
    /// A menu entry that runs a keymap action (its shortcut shown on the right). `editor`:
    /// give the editor the focus first, so editor actions apply to it.
    pub(super) fn action_entry(&self, label: &str, a: Action, enabled: bool, editor: bool) -> Entry {
        Entry::Item {
            label: label.into(),
            shortcut: self.resolver.keymap().shortcut_label(a).unwrap_or_default(),
            enabled,
            run: Rc::new(move |this, window, cx| {
                if editor {
                    this.focus_editor(window, cx);
                }
                if this.menu_clicked {
                    this.dispatch_clicked(a, window, cx);
                } else {
                    this.dispatch(a, window, cx);
                }
            }),
        }
    }

    /// Whether `a` has something to act on now; the main menu greys out the rest instead of
    /// offering an item that does nothing.
    pub(super) fn action_enabled(&self, a: Action, cx: &App) -> bool {
        use Action as A;
        if self.light && super::light_ui::needs_project(a) {
            return false;
        }
        match a {
            A::OpenFolderAsProject => self.light,
            A::SaveAs => self.active_editor().is_some(),
            A::StopPythonConsole => self.pyc.as_ref().is_some_and(|p| p.running()),
            A::ClearPythonConsole => self.pyc.is_some(),
            A::RefreshPythonPackages => self.packages.is_some(),
            A::UninstallPythonPackage => self.packages.as_ref().is_some_and(|p| p.visible(cx).get(p.selected).is_some()),
            A::ExecuteQuery
            | A::DataSourceProperties
            | A::EditTableData
            | A::RefreshDatabase
            | A::Disconnect
            | A::JumpToDdl
            | A::ShowDatabaseDiagram
            | A::GridAddRow
            | A::GridDeleteRows
            | A::GridSetNull
            | A::GridSubmit
            | A::GridRevert
            | A::GridExport
            | A::ExplainPlan
            | A::ExplainAnalyze
            | A::QueryHistory
            | A::ImportDataFromFile
            | A::CompareDatabases
            | A::GenerateSampleData => self.db_action_enabled(a, cx),
            A::ShowMigrations | A::AlembicTask | A::ManageTask => self.migrations_enabled(a),
            A::ToggleLogView => settings::log_view() && self.active_path(cx).is_some_and(crate::big_view::is_log_path),
            A::ToggleCsvTable => self.active_path(cx).is_some_and(tabular::is_table_path),
            A::CopyCodeAsPicture => self.picture_editor(cx).is_some(),
            A::UndoReplaceInFiles => self.can_undo_replace(),
            A::FileEncoding => self.active_editor().is_some(),
            A::RepeatLastAction => !self.recent_actions.list().is_empty(),
            A::ShowLineValue | A::ShowChainSteps => match self.active.and_then(|i| self.tabs.get(i)) {
                Some(super::Tab::Notebook(_)) => true,
                _ => self.active_editor().is_some_and(|e| e.read(cx).is_python()),
            },
            A::MarkdownTableActions => self.active_editor().is_some_and(|e| e.read(cx).table_cell().is_some()),
            A::NewTour | A::AddTourStep => settings::code_tours() && self.active_editor().is_some_and(|e| e.read(cx).path.is_some()),
            A::TourNext | A::TourBack | A::EndTour => self.tour_plays(),
            A::ViewActions => settings::actions() && self.pulls.on_github(),
            A::ViewIssues | A::OpenTask | A::CreateIssue => settings::issues() && self.pulls.on_github(),
            A::ToggleTranslationsTable => self.active_translations().is_some(),
            A::ToggleTemplatePreview => self.active_template().is_some(),
            A::ToggleDataTree => self.active_tree(cx).is_some() || matches!(self.active.and_then(|i| self.tabs.get(i)), Some(super::Tab::Grid(_))) || self.active_table(cx).is_some() || self.active_big().is_some_and(|v| v.read(cx).has_tree()),
            A::CopyDataPath => self.active_tree(cx).is_some(),
            A::Print | A::ExportToHtml | A::ExportToPdf | A::ExportNotebookToHtml | A::ExportNotebookToMarkdown | A::ExportNotebookToPython => self.export_enabled(a, cx),
            _ => true,
        }
    }

    pub(super) fn open_menu(&mut self, pos: Point<Pixels>, entries: Vec<Entry>, cx: &mut Context<Self>) {
        self.popup = None;
        self.menu = Some(ContextMenu::new(pos, entries));
        cx.notify();
    }

    /// The find bar's Sets menu: run a saved Replace Set, save the current pair as a new set
    /// or add it to one, or open the file of sets.
    pub(super) fn open_replace_sets_menu(&mut self, ed: Entity<Editor>, pos: Point<Pixels>, cx: &mut Context<Self>) {
        use crate::editor::replace_sets;
        let sets = replace_sets::load();
        let step = ed.read(cx).current_replace_step(cx);
        let mut v: Vec<Entry> = Vec::new();
        for set in &sets {
            let (ed, set) = (ed.clone(), set.clone());
            let n = set.steps.len();
            v.push(Entry::Item {
                label: if n == 1 {
                    trf("Run '{name}' (1 step)", &[("name", &set.name)])
                } else {
                    trf("Run '{name}' ({n} steps)", &[("name", &set.name), ("n", &n.to_string())])
                },
                shortcut: String::new(),
                enabled: n > 0,
                run: Rc::new(move |_, _, cx| ed.update(cx, |e, cx| e.run_replace_set(set.clone(), cx))),
            });
        }
        if sets.is_empty() {
            v.push(Entry::Item { label: tr("No replace sets yet").into(), shortcut: String::new(), enabled: false, run: Rc::new(|_, _, _| {}) });
        }
        v.push(Entry::Separator);
        let save = |into: Option<usize>, label: String, step: Option<replace_sets::Step>| Entry::Item {
            label,
            shortcut: String::new(),
            enabled: step.is_some(),
            run: Rc::new(move |this: &mut Workspace, _, cx| {
                if let Some(s) = step.clone() {
                    this.status = match replace_sets::add_step(s, into) {
                        Ok(name) => trf("Saved to replace set '{name}'", &[("name", &name)]),
                        Err(e) => trf("Could not save the replace sets: {err}", &[("err", &e.to_string())]),
                    };
                    cx.notify();
                }
            }),
        };
        v.push(save(None, tr("Save Pair as New Set").into(), step.clone()));
        if !sets.is_empty() {
            v.push(Entry::Submenu {
                label: tr("Add Pair to Set").into(),
                entries: sets.iter().enumerate().map(|(i, s)| save(Some(i), s.name.clone(), step.clone())).collect(),
            });
        }
        v.push(Entry::Item {
            label: tr("Edit Replace Sets…").into(),
            shortcut: String::new(),
            enabled: true,
            run: Rc::new(|this, window, cx| {
                let path = replace_sets::store_path();
                if !path.exists() {
                    let _ = replace_sets::save(&[]);
                }
                this.open_file(&path, window, cx);
            }),
        });
        self.open_menu(pos, v, cx);
    }

    /// Right click in the editor.
    pub(super) fn open_editor_menu(&mut self, ed: Entity<Editor>, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let (python, code, path) = {
            let e = ed.read(cx);
            (e.is_python(), e.has_declarations(), e.path.clone())
        };
        let name = path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let item = |a: Action| self.action_entry(tr(self.action_title(a)), a, true, true);
        let sub = |label: &str, entries: Vec<Entry>| Entry::Submenu { label: label.into(), entries };
        let mut special = vec![item(Action::PasteFromHistory)];
        if path.is_some() {
            special.insert(0, item(Action::CopyPath));
        }
        if self.action_enabled(Action::CopyDataPath, cx) {
            special.push(item(Action::CopyDataPath));
        }
        if self.action_enabled(Action::CopyCodeAsPicture, cx) {
            special.push(item(Action::CopyCodeAsPicture));
        }
        if python {
            special.push(item(Action::PasteJsonAsClasses));
        }
        let mut v = vec![
            item(Action::ShowIntentionActions),
            Entry::Separator,
            item(Action::Cut),
            item(Action::Copy),
            item(Action::Paste),
            sub(tr("Copy / Paste Special"), special),
            item(Action::ToggleColumnSelectionMode),
            Entry::Separator,
        ];
        // What asks for a language: a plain text file has no declarations.
        if code {
            use Action as A;
            let go = [A::GotoDeclaration, A::GotoImplementation, A::GotoTypeDeclaration, A::GotoSuperMethod, A::GotoRelated, A::GotoTest];
            let go = if python { &go[..] } else { &go[..1] };
            v.push(sub(tr("Go To"), go.iter().map(|a| item(*a)).collect()));
            v.push(item(A::FindUsages));
            if python {
                v.push(sub(tr("Refactor"), self.menu_part(Part::Refactor, cx)));
                v.push(item(A::Generate));
            } else {
                v.push(item(A::Rename));
            }
        }
        v.push(sub(tr("Folding"), self.menu_part(Part::Folding, cx)));
        v.push(Entry::Separator);
        if python {
            v.push(self.action_entry(&trf("Run '{name}'", &[("name", &name)]), Action::RunContext, true, true));
            v.push(self.action_entry(&trf("Debug '{name}'", &[("name", &name)]), Action::DebugContext, true, true));
            v.push(item(Action::ExecuteSelection));
            if self.debug.read(cx).paused_thread().is_some() {
                v.push(item(Action::RunToCursor));
                v.push(item(Action::SetNextStatement));
            }
            v.push(Entry::Separator);
        }
        if ed.read(cx).is_sql() {
            // What this database cannot do is not offered.
            let can = [Action::ExecuteQuery, Action::ExplainPlan, Action::ExplainAnalyze, Action::QueryHistory].into_iter().filter(|a| self.db_action_enabled(*a, cx));
            v.extend(can.map(item));
            v.push(Entry::Separator);
        }
        if path.as_deref().is_some_and(super::http_ui::is_request_file) {
            v.extend([Action::RunAllHttpRequests, Action::CheckUnderLoad, Action::RequestAnswers, Action::CopyRequestAsCurl].map(item));
            v.push(Entry::Separator);
        }
        if path.as_deref().is_some_and(super::log_source_ui::holds_output) {
            v.push(self.log_source_entry(ed.read(cx).buffer.line(ed.read(cx).caret_line_col().0)));
            v.push(Entry::Separator);
        }
        if let Some(p) = path {
            v.push(self.open_in_entry(&p));
            v.push(self.history_entry(&p));
            v.extend(self.git_menu_entry(&p, Some(&ed), cx));
            if self.deploy_config().is_some() {
                v.push(self.deploy_menu(true));
            }
        }
        v.push(item(Action::CompareWithClipboard));
        self.open_menu(pos, v, cx);
    }

    /// Open In ▸ the file manager, the terminal.
    pub(super) fn open_in_entry(&self, path: &std::path::Path) -> Entry {
        let item = |label: &str, run: MenuFn| Entry::Item { label: label.into(), shortcut: String::new(), enabled: true, run };
        let dir = if path.is_dir() { Some(path) } else { path.parent() }.unwrap_or(&self.root).to_path_buf();
        let p = path.to_path_buf();
        let entries = vec![
            item(tr(platform::fs::FILE_MANAGER), Rc::new(move |_, _, cx| cx.reveal_path(&p))),
            item(tr("Terminal"), Rc::new(move |this, window, cx| this.open_terminal_in(dir.clone(), window, cx))),
        ];
        Entry::Submenu { label: tr("Open In").into(), entries }
    }

    /// Local History ▸ of a file or folder.
    pub(super) fn history_entry(&self, path: &std::path::Path) -> Entry {
        let item = |label: &str, a: Action, enabled: bool, run: MenuFn| Entry::Item {
            label: label.into(),
            shortcut: self.resolver.keymap().shortcut_label(a).unwrap_or_default(),
            enabled,
            run,
        };
        let (p, line) = (path.to_path_buf(), path.to_path_buf());
        let entries = vec![
            item(tr("Show History"), Action::ShowLocalHistory, true, Rc::new(move |this, _, cx| this.show_path_history(p.clone(), cx))),
            item(tr("Show Time Line"), Action::ShowTimeLine, !path.is_dir(), Rc::new(move |this, window, cx| this.show_time_line_of(&line, window, cx))),
            item(tr("Put Label…"), Action::PutLabel, true, Rc::new(|this, _, _| this.start_put_label())),
        ];
        Entry::Submenu { label: tr("Local History").into(), entries }
    }

    /// "Copy Path": the absolute path to the clipboard.
    pub(super) fn path_entries(&self, p: std::path::PathBuf) -> Entry {
        Entry::Item {
            label: tr("Copy Path").into(),
            shortcut: self.resolver.keymap().shortcut_label(Action::CopyPath).unwrap_or_default(),
            enabled: true,
            run: Rc::new(move |this, _, cx| this.copy_path(&p, cx)),
        }
    }

    fn copy_path(&mut self, p: &std::path::Path, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(p.to_string_lossy().into_owned()));
        self.status = trf("Copied {path}", &[("path", &p.display().to_string())]);
    }

    /// Copy Path (Ctrl+Shift+C): the selected row's path in the Project view, else the
    /// active file's.
    pub(super) fn copy_current_path(&mut self, window: &Window, cx: &mut Context<Self>) {
        let path = if self.tree_focus.is_focused(window) {
            self.selected_path().map(|(_, p, _)| p)
        } else {
            self.active_path(cx).map(std::path::Path::to_path_buf)
        };
        match path {
            Some(p) => self.copy_path(&p, cx),
            None => self.status = tr("No file to copy the path of").into(),
        }
    }

    /// Row `i` of the menu at `depth`: runs an item, opens a submenu.
    fn run_menu_entry(&mut self, depth: usize, i: usize, clicked: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.menu.as_mut().and_then(|m| m.level_mut(depth)) else { return };
        match m.entries.get(i) {
            Some(Entry::Submenu { .. }) => {
                m.selected = Some(i);
                m.open_child(i, true);
            }
            Some(Entry::Item { enabled: true, run, .. } | Entry::Color { run, .. }) => {
                let run = run.clone();
                self.menu = None;
                self.menu_clicked = clicked;
                run(self, window, cx);
                self.menu_clicked = false;
            }
            _ => {}
        }
        cx.notify();
    }

    /// Keys while a menu is open. Always consumes the key. They act on the deepest open level.
    pub(super) fn menu_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.menu.as_mut() else { return };
        let depth = root.depth();
        let key = e.keystroke.key.as_str();
        if key == "escape" || key == "left" {
            if depth > 0 {
                if let Some(parent) = root.level_mut(depth - 1) {
                    parent.child = None;
                }
            } else if key == "escape" {
                self.menu = None;
            }
            cx.notify();
            return;
        }
        let Some(m) = root.level_mut(depth) else { return };
        let selectable: Vec<usize> = m.entries.iter().enumerate().filter(|(_, e)| e.selectable()).map(|(i, _)| i).collect();
        let at = m.selected.and_then(|s| selectable.iter().position(|&i| i == s));
        match key {
            "down" => m.selected = selectable.get(at.map_or(0, |a| (a + 1) % selectable.len().max(1))).copied(),
            "up" => {
                m.selected = selectable.get(at.map_or(selectable.len().saturating_sub(1), |a| (a + selectable.len() - 1) % selectable.len().max(1))).copied()
            }
            "right" => {
                if let Some(i) = m.selected.filter(|&i| matches!(m.entries.get(i), Some(Entry::Submenu { .. }))) {
                    m.open_child(i, true);
                }
            }
            "enter" => {
                if let Some(i) = m.selected {
                    return self.run_menu_entry(depth, i, false, window, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn render_menu(&self, viewport: Size<Pixels>, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let root = self.menu.as_ref()?;
        let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
        let mut panels = Vec::new();
        let mut parent_x: Option<f32> = None;
        for depth in 0..=root.depth() {
            let Some(m) = root.level(depth) else { break };
            let h = m.height().min(vh - 8.0);
            // Keep the menu inside the window: flip up / left near the edges (a submenu flips to
            // the parent's left side).
            let (mut x, mut y) = (f32::from(m.pos.x), f32::from(m.pos.y));
            if x + MENU_W > vw {
                x = match parent_x {
                    Some(px_) => (px_ - MENU_W + 6.0).max(0.0),
                    None => (x - MENU_W).max(0.0),
                };
            }
            if y + h > vh {
                y = if depth == 0 { (y - h).max(0.0) } else { (vh - h - 4.0).max(0.0) };
            }
            m.placed.set((x, y));
            parent_x = Some(x);
            panels.push(self.render_menu_panel(m, depth, x, y, h, cx));
        }
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .on_any_mouse_down(cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    cx.notify();
                }))
                .children(panels)
                .into_any_element(),
        )
    }

    fn render_menu_panel(&self, m: &ContextMenu, depth: usize, x: f32, y: f32, h: f32, cx: &mut Context<Self>) -> gpui::AnyElement {
        let selected = m.selected;
        let open = m.child.as_ref().map(|(i, _)| *i);
        let rows = m.entries.iter().enumerate().map(|(i, e)| match e {
            Entry::Separator => div().h(ui_px(9.)).flex().items_center().child(div().h(ui_px(1.)).w_full().bg(Theme::divider())).into_any_element(),
            Entry::Item { .. } | Entry::Submenu { .. } | Entry::Color { .. } => {
                let (label, enabled, right, sub) = match e {
                    Entry::Item { label, shortcut, enabled, .. } => (label.clone(), *enabled, shortcut.clone(), false),
                    Entry::Submenu { label, .. } => (label.clone(), true, "›".to_string(), true),
                    Entry::Color { label, chosen, .. } => (label.clone(), true, if *chosen { "\u{2713}".to_string() } else { String::new() }, false),
                    Entry::Separator => unreachable!(),
                };
                div()
                    .id(("menu-item", depth * 1000 + i))
                    .h(ui_px(ITEM_H))
                    .flex_shrink_0()
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .rounded(px(4.))
                    .text_color(if enabled { Theme::text() } else { Theme::text_dim() })
                    .when(selected == Some(i) || (open == Some(i) && selected.is_none()), |d| d.bg(Theme::selection_row()))
                    // The mouse moves the selection, so hover and keyboard never show two rows;
                    // it also opens the row's submenu, or closes another one.
                    .when(enabled, |d| {
                        d.cursor_pointer().on_mouse_move(cx.listener(move |this, _, _, cx| {
                            let Some(root) = this.menu.as_mut() else { return };
                            // Moving inside a submenu cancels a pending switch of its parent,
                            // whose highlight goes back to the row that opened it.
                            if depth > 0 {
                                if let Some(parent) = root.level_mut(depth - 1) {
                                    parent.pending = None;
                                    let back = parent.child.as_ref().map(|(j, _)| *j);
                                    if back.is_some() && parent.selected != back {
                                        parent.selected = back;
                                        cx.notify();
                                    }
                                }
                            }
                            let Some(m) = root.level_mut(depth) else { return };
                            let open = m.child.as_ref().map(|(j, _)| *j);
                            if m.selected == Some(i) && open == sub.then_some(i) {
                                m.pending = None;
                                return;
                            }
                            // With a submenu open, the highlight follows the mouse at once, but the
                            // submenu switches only after a short pause, so a diagonal move toward
                            // it does not switch it on the way.
                            if open.is_some_and(|j| j != i) {
                                if m.selected != Some(i) {
                                    m.selected = Some(i);
                                    cx.notify();
                                }
                                if m.pending == Some(i) {
                                    return;
                                }
                                m.pending = Some(i);
                                let timer = cx.background_executor().timer(std::time::Duration::from_millis(SUBMENU_DELAY_MS));
                                cx.spawn(async move |this, cx| {
                                    timer.await;
                                    let _ = this.update(cx, |this, cx| {
                                        let Some(m) = this.menu.as_mut().and_then(|m| m.level_mut(depth)) else { return };
                                        if m.pending == Some(i) {
                                            m.pending = None;
                                            m.select_row(i);
                                            cx.notify();
                                        }
                                    });
                                })
                                .detach();
                                return;
                            }
                            m.select_row(i);
                            cx.notify();
                        }))
                    })
                    .on_click(cx.listener(move |this, _, window, cx| this.run_menu_entry(depth, i, true, window, cx)))
                    .when_some(if let Entry::Color { color, .. } = e { Some(*color) } else { None }, |d, c| {
                        d.gap(px(8.)).child(div().flex_none().size(ui_px(14.)).rounded(px(3.)).bg(c))
                    })
                    // A long label gives way to its shortcut (cut with an ellipsis), so the
                    // shortcut never runs past the menu's edge.
                    .child(div().flex_1().min_w_0().overflow_hidden().one_line().child(label))
                    .child(div().flex_none().whitespace_nowrap().text_size(px(if sub { 14. } else { 12. })).text_color(Theme::text_muted()).child(right))
                    .into_any_element()
            }
        });
        div()
            .id(("context-menu", depth))
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(MENU_W))
            .max_h(px(h))
            .overflow_y_scroll()
            .p(px(5.))
            .flex()
            .flex_col()
            .bg(Theme::panel())
            .border_1()
            .border_color(Theme::divider())
            .rounded(px(8.))
            .map(crate::ui_kit::floating)
            .text_size(ui_px(13.))
            // A press inside a menu panel is not a click outside.
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .children(rows)
            .into_any_element()
    }
}
