//! Main window: tool window stripes, project tree, editor tabs, popups, status bar.
//! All shortcuts go through keymap's default keymap.

mod bookmarks_ui;
mod bookmarks_window;
pub(crate) mod budget_probe;
mod call_graph_ui;
mod clipboard_link_ui;
mod clone_ui;
mod commit_checks_ui;
mod console_ui;
mod css_ui;
mod db_diagram_ui;
mod db_compare_ui;
mod db_form_ui;
mod db_guard_ui;
mod db_history_ui;
mod db_import_ui;
mod db_plan_ui;
mod db_sample_ui;
mod db_ui;
mod debug;
mod def_complete_ui;
mod disk_ui;
mod django_ui;
mod doc_commands_ui;
mod docker_ui;
mod document_ui;
mod files_ui;
mod import_ui;
mod find_ui;
mod folder_picker_ui;
mod net_dialog_ui;
mod net_ui;
mod requests_ui;
mod new_project_ui;
mod git_annotate_ui;
mod git_bisect_ui;
mod git_branch_ui;
mod git_compare_ui;
mod git_experts_ui;
mod git_flow_ui;
mod git_history_ui;
pub(crate) mod git_leftovers_ui;
mod git_hooks_ui;
mod git_log_filter;
mod git_log_menu;
mod git_merge_ui;
mod git_news_ui;
mod git_push_ui;
mod git_rebase_ui;
mod git_split_ui;
mod git_stash_ui;
mod git_ui;
mod git_undo_ui;
mod git_worktrees_ui;
mod js_ui;
mod json_classes_ui;
mod building;
mod compare_speed_ui;
mod structural_ui;
mod pin_ui;
mod explain_ui;
mod quality_ui;
mod report_list;
mod slow_imports_ui;
mod slow_tests_ui;
mod test_choice_ui;
mod test_pythons_ui;
mod test_repeat_ui;
mod color_picker_ui;
mod debug_code_ui;
mod drop_code_ui;
mod duplicates_ui;
mod regex_ui;
mod keymap_ui;
mod packages_ui;
mod pr_ui;
mod hub;
mod services_ui;
mod ssh_ui;
mod text_index_ui;
mod text_tools_ui;
mod todo_ui;
mod tours_ui;
mod web_lsp_ui;
mod web_ui;
// Markdown preview, HTTP Client and Compare Files.
mod companion_ui;
mod compare_ui;
mod crash_test_ui;
mod deploy_ui;
mod file_job_ui;
mod folder_compare_ui;
mod remote_files_ui;
mod http_ui;
pub(crate) use companion_ui::is_markdown_path;
pub(crate) use env_usages_ui::env_wanted;
pub(crate) use git_ui::{checkbox, fmt_time};
pub(crate) use trust_ui::decide as decide_trust;
pub(crate) use web_ui::method_color;
mod about_ui;
pub(crate) mod first_run_ui;
mod theme_ui;
mod support_ui;
mod auto_test_ui;
mod branch_tabs_ui;
mod before_launch_ui;
mod api_ui;
mod balloons;
mod changes_ui;
mod big_ui;
mod biome_ui;
mod class_refactor_ui;
mod chain_ui;
mod code_vision_ui;
mod coverage_ui;
mod entity_ui;
mod env_ui;
mod last_good_ui;
mod memory_search_ui;
mod error_snapshot_ui;
mod executable_ui;
mod release_ui;
mod export_ui;
pub(crate) mod config_ui;
mod docstring_ui;
mod inspections_ui;
mod enum_ui;
mod vulns_ui;
mod env_usages_ui;
mod fixtures_ui;
mod generate_ui;
mod git_patch_ui;
mod goto_test_ui;
mod hierarchy_ui;
mod history_ui;
mod install_offer_ui;
mod line_value_ui;
mod live_ui;
mod local_refs;
mod log_source_ui;
mod lsp_ui;
mod main_menu;
mod md_table_ui;
mod memory_ui;
mod memory_use_ui;
mod menu_ui;
mod migrations_ui;
mod notebook_lsp_ui;
mod notebook_ui;
mod open_ui;
mod page_ui;
mod picture_ui;
mod power_ui;
mod places_ui;
mod plots_ui;
mod problems_ui;
mod profile_ui;
mod project_color_ui;
mod project_setup_ui;
mod project_map_ui;
pub(crate) mod project_ui;
mod python_env;
mod requirements_ui;
mod quickfix_ui;
mod archive_ui;
mod clean_shot_ui;
mod comfort;
pub(crate) mod light_ui;
mod notes_ui;
mod elevate_ui;
mod encoding_ui;
mod recent_actions_ui;
mod recovery_ui;
mod refactor_ui;
mod module_move_ui;
mod review_copy_ui;
mod safe_refactor_ui;
mod run_anything_ui;
mod run_config_ui;
mod run_help_ui;
mod run_marks_ui;
mod script_cells_ui;
mod script_form_ui;
mod run_notes_ui;
mod run_ui;
mod scratch_ui;
mod settings_transfer_ui;
mod settings_ui;
mod layouts_ui;
mod stacks_ui;
mod startup_ui;
mod shortcut_hints_ui;
#[cfg(feature = "smoke")]
mod smoke;
mod spell_ui;
mod sql_complete_ui;
mod sql_strings_ui;
mod splitter_ui;
mod status_ui;
mod tabs_ui;
mod taskbar_ui;
mod template_ui;
mod share_error_ui;
mod test_failures_ui;
mod templates_ui;
mod terminal_env_ui;
mod together_ui;
mod tool_strips_ui;
mod trace_ui;
mod translations_ui;
mod table_compare_ui;
mod tree_ui;
mod trust_ui;
mod ts_client_ui;
mod ts_ui;
mod update_ui;
mod vcs_model;
mod venv_ui;
mod vim_ui;
mod versions_ui;
mod welcome_back_ui;
mod zen_ui;
mod history_slider_ui;
mod look;
mod my_day_ui;
mod picture_theme_ui;
mod shortcut_overlay_ui;

use crate::diff_view::DiffView;
use crate::editor::Editor;
use crate::grid_view::GridView;
use crate::keys;
use crate::merge_view::MergeView;
use crate::terminal_view::TerminalPanel;
use crate::theme::ui_px;
use crate::theme::{mono_font, ui_font, Theme};
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{
    div, px, uniform_list, App, ClickEvent, Context, Entity, FocusHandle, Focusable, KeyDownEvent, ModifiersChangedEvent, MouseButton, SharedString,
    UniformListScrollHandle, Window,
};
use i18n::{tr, trf};
use keymap::{Action, KeyContext, KeyResolver, Resolution, ALL_ACTIONS};
use project::{FileList, NodeId, ProjectTree};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LeftTool {
    Project,
    Commit,
    Structure,
    Bookmarks,
    Tours,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BottomTool {
    Terminal,
    Run,
    Debug,
    Problems,
    Git,
    Services,
    Find,
    PythonConsole,
    Packages,
    Todo,
    Endpoints,
    Coverage,
    Profiler,
    PullRequests,
}

impl BottomTool {
    fn title(self) -> &'static str {
        match self {
            BottomTool::Terminal => i18n::mark("Terminal"),
            BottomTool::Run => i18n::mark("Run"),
            BottomTool::Debug => i18n::mark("Debug"),
            BottomTool::Problems => i18n::mark("Problems"),
            BottomTool::Git => i18n::mark("Git"),
            BottomTool::Services => i18n::mark("Services"),
            BottomTool::Find => i18n::mark("Find"),
            BottomTool::PythonConsole => i18n::mark("Python Console"),
            BottomTool::Packages => i18n::mark("Python Packages"),
            BottomTool::Todo => i18n::mark("TODO"),
            BottomTool::Endpoints => i18n::mark("Endpoints"),
            BottomTool::Coverage => i18n::mark("Coverage"),
            BottomTool::Profiler => i18n::mark("Profiler"),
            BottomTool::PullRequests => i18n::mark("Pull Requests"),
        }
    }
    fn stage(self) -> &'static str {
        match self {
            BottomTool::Terminal => "",
            BottomTool::Run => tr("Nothing is running. Run a file with Ctrl+Shift+F10, the selected configuration with Shift+F10."),
            BottomTool::Debug => tr("Shift+F9 debugs the selected configuration, Ctrl+Shift+F9 the current file."),
            BottomTool::Problems => tr("Stage 2: ruff + ty diagnostics."),
            BottomTool::Git => "",
            BottomTool::Services => tr("Stage 5: Docker and databases."),
            BottomTool::Find => "",
            BottomTool::PythonConsole
            | BottomTool::Packages
            | BottomTool::Todo
            | BottomTool::Endpoints
            | BottomTool::Coverage
            | BottomTool::Profiler
            | BottomTool::PullRequests => "",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PopupKind {
    SearchEverywhere(SeTab),
    FindAction,
    RecentFiles,
    GotoLine,
    Branches,
    NewBranch,
    VcsOperations,
    Confirm,
    /// Run configurations; `true` runs the picked one (Alt+Shift+F10), `false` only selects it.
    RunConfigs(bool),
    Interpreters,
    /// Add Interpreter: the base Python for a new project venv.
    AddInterpreter,
    /// Add SSH Interpreter: the host.
    SshHosts,
    /// Services › Add Docker Connection.
    DockerConnections,
    /// The user requests to a server are sent as, by its row in Services.
    RequestUser(u64),
    /// Running containers, for Add Docker Interpreter.
    DockerContainers,
    /// Keymap: every action with its shortcuts.
    Keymap,
    /// Keymap: what to do with one action's shortcuts.
    KeymapAction(Action),
    /// Add SSH Interpreter: one of the Pythons found on the host.
    SshPythons,
    /// Run Anything (double Ctrl).
    RunAnything,
    /// Alt+Enter: quick fixes for the problem at the caret.
    Intentions,
    /// Shift+F6: the new name.
    Rename,
    /// Ctrl+F6: the new parameter list.
    Signature,
    /// F6 in the editor: the module to move the function or class to.
    MoveTo,
    /// Pull Members Up: the members to move.
    PullUp,
    /// Push Members Down: the members to move.
    PushDown,
    /// Extract Superclass: `Name: members`.
    ExtractSuperclass,
    /// Copy Class (F5 on a class): the new name.
    CopyClass,
    /// Create Patch: where to save it.
    CreatePatch,
    /// Apply Patch: the patch file.
    ApplyPatch,
    /// Litebrisk IDE's folder picker (Open…, New Project…): a path and its subfolders.
    /// The project widget: New Project…, Open…, recent projects.
    Projects,
    /// "Open Project": This Window / New Window.
    OpenWhere,
    /// New / rename / copy / move in the Project view: the name or target path.
    FileName,
    /// Delete confirmation.
    FileDelete,
    /// Files dropped from the file manager: copy them in?
    Import,
    /// Help › Support Litebrisk IDE.
    Support,
    /// Ctrl+F12.
    FileStructure,
    /// Shift+F11.
    Bookmarks,
    /// Ctrl+F11: pick a digit or letter.
    BookmarkMnemonic,
    /// Tools › Tasks & Contexts › Open Task….
    Tasks,
    /// Ctrl+Shift+V.
    PasteHistory,
    /// Show Local History.
    LocalHistory,
    /// Local History → Put Label: the label's name.
    PutLabel,
    /// A name for a layout of the tool windows.
    LayoutName,
    /// File › New › Scratch File: the language.
    NewScratch,
    /// Ctrl+Shift+E.
    RecentLocations,
    /// A breakpoint's condition.
    BreakpointCondition,
    /// A directory breadcrumb: the folder's contents (`Workspace::crumb_dir`).
    FolderCrumb,
    /// The status bar's background tasks.
    BackgroundTasks,
    /// The status bar's recent messages.
    StatusHistory,
    /// The ▾ at the end of the tab strip: every tab of the group, hidden ones marked.
    TabList,
    /// Compare With…: the second file.
    CompareWith,
}

impl PopupKind {
    /// A question with a few fixed answers: no text field, typing does nothing; the arrows,
    /// Enter, Escape and the mouse pick.
    fn is_choice(self) -> bool {
        matches!(self, PopupKind::Confirm | PopupKind::FileDelete | PopupKind::Import | PopupKind::Support | PopupKind::OpenWhere | PopupKind::KeymapAction(_))
    }

    /// A list picked from more than searched: its filter field shows only once the list is
    /// long or something is typed (typing filters either way).
    fn filters_on_demand(self) -> bool {
        matches!(
            self,
            PopupKind::RunConfigs(_)
                | PopupKind::Interpreters
                | PopupKind::AddInterpreter
                | PopupKind::Projects
                | PopupKind::VcsOperations
                | PopupKind::Intentions
                | PopupKind::DockerConnections
                | PopupKind::SshHosts
        )
    }

    /// Lists up to this long show no filter field until something is typed.
    const SHORT_LIST: usize = 8;
}

#[derive(Clone)]
pub enum Tab {
    Editor(Entity<Editor>),
    Diff(Entity<DiffView>),
    Grid(Entity<GridView>),
    /// View as DataFrame / Array of the paused program.
    Data(Entity<crate::data_view::DataView>),
    Merge(Entity<MergeView>),
    /// A picture (PNG, JPEG…) opened from the Project tree.
    Image(Entity<crate::image_view::ImageView>),
    /// An office document, a spreadsheet or a Parquet file, read-only.
    Document(Entity<crate::document_view::DocumentView>),
    /// A Jupyter notebook.
    Notebook(Entity<crate::notebook_view::NotebookView>),
    /// Two folders compared.
    Folders(Entity<crate::folder_view::FolderView>),
    /// A large file or a log.
    Big(Entity<crate::big_view::BigView>),
    /// A binary file.
    Hex(Entity<crate::hex_view::HexView>),
    /// A database diagram or the project diagram.
    Graph(Entity<crate::graph_view::GraphView>),
    /// Browse Remote Host: the files of the project's server.
    Remote(Entity<crate::remote_view::RemoteView>),
    /// An archive as a folder.
    Archive(Entity<crate::archive_view::ArchiveView>),
    /// A report, an error snapshot.
    Page(page_ui::Page),
    /// An answer, a cell or a variable as a tree.
    Tree(Entity<crate::tree_view::TreeView>),
    /// A chain of calls on a table, step by step.
    Chain(Entity<crate::chain_view::ChainView>),
    /// Two tables compared.
    Compare(Entity<crate::table_compare_view::CompareView>),
    /// The page of an API whose schema is not a file of the project.
    Api(Entity<crate::api_view::ApiView>),
}

impl Tab {
    fn entity_id(&self) -> gpui::EntityId {
        match self {
            Tab::Editor(e) => e.entity_id(),
            Tab::Diff(d) => d.entity_id(),
            Tab::Grid(g) => g.entity_id(),
            Tab::Data(v) => v.entity_id(),
            Tab::Merge(m) => m.entity_id(),
            Tab::Image(v) => v.entity_id(),
            Tab::Document(v) => v.entity_id(),
            Tab::Notebook(v) => v.entity_id(),
            Tab::Folders(v) => v.entity_id(),
            Tab::Big(v) => v.entity_id(),
            Tab::Hex(v) => v.entity_id(),
            Tab::Graph(v) => v.entity_id(),
            Tab::Remote(v) => v.entity_id(),
            Tab::Archive(v) => v.entity_id(),
            Tab::Page(p) => p.view.entity_id(),
            Tab::Tree(v) => v.entity_id(),
            Tab::Compare(v) => v.entity_id(),
            Tab::Chain(v) => v.entity_id(),
            Tab::Api(v) => v.entity_id(),
        }
    }

    fn focus(&self, cx: &App) -> FocusHandle {
        match self {
            Tab::Editor(e) => e.read(cx).focus_handle(cx),
            // A live diff types into its editor.
            Tab::Diff(d) => match d.read(cx).live_editor() {
                Some(e) => e.read(cx).focus_handle(cx),
                None => d.read(cx).focus_handle(cx),
            },
            Tab::Grid(g) => g.read(cx).focus_handle(cx),
            Tab::Data(v) => v.read(cx).focus_handle(cx),
            Tab::Image(v) => v.read(cx).focus_handle(cx),
            Tab::Document(v) => v.read(cx).tab_focus(cx),
            Tab::Notebook(v) => v.read(cx).tab_focus(cx),
            Tab::Folders(v) => v.read(cx).focus_handle(cx),
            Tab::Big(v) => v.read(cx).focus_handle(cx),
            Tab::Hex(v) => v.read(cx).focus_handle(cx),
            Tab::Graph(v) => v.read(cx).focus_handle(cx),
            Tab::Remote(v) => v.read(cx).focus_handle(cx),
            Tab::Archive(v) => v.read(cx).focus_handle(cx),
            Tab::Page(p) => p.focus.clone(),
            Tab::Tree(v) => v.read(cx).focus_handle(cx),
            Tab::Compare(v) => v.read(cx).focus_handle(cx),
            Tab::Chain(v) => v.read(cx).focus_handle(cx),
            Tab::Api(v) => v.read(cx).focus_handle(cx),
            // The merge window types into its result.
            Tab::Merge(m) => m.read(cx).editor().read(cx).focus_handle(cx),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SeTab {
    All,
    Classes,
    Files,
    Symbols,
    Actions,
}

impl SeTab {
    const ORDER: [SeTab; 5] = [SeTab::All, SeTab::Classes, SeTab::Files, SeTab::Symbols, SeTab::Actions];

    fn title(self) -> &'static str {
        match self {
            SeTab::All => tr("All"),
            SeTab::Classes => tr("Classes"),
            SeTab::Files => tr("Files"),
            SeTab::Symbols => tr("Symbols"),
            SeTab::Actions => tr("Actions"),
        }
    }

    fn next(self) -> SeTab {
        let i = Self::ORDER.iter().position(|t| *t == self).unwrap_or(0);
        Self::ORDER[(i + 1) % Self::ORDER.len()]
    }
}

#[derive(Clone)]
enum Target {
    /// A row that only explains (a name that cannot be used): Enter keeps the popup open.
    Note,
    /// A section title in a list (Type Hierarchy's Supertypes): Enter does nothing.
    Heading,
    File(PathBuf),
    /// A folder in the folder-crumb popup: Enter or → steps into it.
    Dir(PathBuf),
    Action(Action),
    /// A row of the Settings dialog.
    Setting(&'static str),
    Line(usize),
    /// A value of JSON, XML, YAML or TOML.
    DataPath(Vec<datatree::path::Step>),
    /// Go to Line:Column: line (None: the caret's), column, 0-based.
    LineCol(Option<usize>, usize),
    Branch(git::Branch),
    NewBranch,
    Confirm(git_ui::Pending),
    Cancel,
    /// A row of the background tasks popup (nothing to do on Enter).
    Task,
    /// A tab of the focused editor group (the ▾ list).
    Tab(usize),
    RunConfig(Option<String>, bool),
    /// The configuration is still running: stop it and run it again.
    StopAndRerun(Box<run::RunConfig>),
    /// The process that holds the port a run needs: stop it and run again.
    StopPortHolder(platform::port::PortProcess, u16),
    /// Send a request of a server again: its row in Services, the request.
    RepeatRequest { row: u64, id: u64, debug: bool },
    RequestUser(u64, Option<run::requests::User>),
    /// Ask the server for users with this in their name.
    FindRequestUser(u64, String),
    /// Extract an archive (it, the new folder).
    Extract(PathBuf, PathBuf),
    /// Open a file in the system's app for its type.
    OpenInSystem(PathBuf),
    EditRunConfigs,
    /// Make a temporary run configuration permanent.
    SaveRunConfig(String),
    Interpreter(PathBuf),
    /// "Add Interpreter…" in the interpreter popup.
    AddInterpreter,
    /// "Add SSH Interpreter".
    AddSsh,
    /// Add Docker Interpreter: pick a running container.
    AddDocker,
    /// A container's "host" (see `run::ssh::container_host`): list its Pythons.
    DockerPython(String),
    /// A dev container or Compose service of the project (an index into what Add Docker
    /// Interpreter read), to bring up on the engine behind the SSH host (None: this machine's);
    /// true: rebuilt first.
    DockerUp(usize, Option<String>, bool),
    KeymapPick(Action),
    KeymapAdd(Action),
    /// The action and the shortcut to remove (`chord_id` form).
    KeymapRemove(Action, String),
    KeymapReset(Action),
    KeymapResetAll,
    KeymapImport,
    /// A host to look for Pythons on.
    SshHost(String),
    /// A Docker engine (`DOCKER_HOST` form) to add to Services.
    DockerConnect(String),
    /// Host, Python path, version: the new SSH interpreter.
    SshPython(String, String, String),
    /// An SSH interpreter (its `ssh://` URI) as the project interpreter.
    SshUse(String),
    /// A new project venv from this base interpreter.
    CreateVenv(PathBuf),
    /// Add Interpreter: a conda environment to make.
    SetupStep(Box<scaffold::setup::Step>),
    /// `uv sync` / `poetry install`: the project's environment from its lock file.
    SyncEnv(run::pyproj::Manager),
    /// A Run Anything command line.
    RunAnything(String),
    Intention(Box<problems_ui::Intent>),
    Rename(String),
    Project(project_ui::ProjectCmd),
    /// A row of the folder picker.
    /// A class or function from the symbol index: file, line, column.
    Symbol(PathBuf, usize, usize, syntax::OutlineKind),
    /// Run the pending file operation with this target.
    FileDo(PathBuf),
    /// Copy the dropped files in; true replaces names that exist.
    Import(bool),
    /// Insert code that reads the dropped data file; true copies it into the project first.
    ReadCode(bool),
    /// A web page to open.
    Url(&'static str),
    /// A bookmark: file and line.
    /// By its id.
    Bookmark(u64),
    WorkTask(hub::tasks::TaskPick),
    /// Ctrl+F11: set a bookmark with this mnemonic.
    Mnemonic(char),
    /// Paste from History: entry index.
    Clip(usize),
    /// A Local History revision: file and time (ms).
    History(PathBuf, u64),
    /// Put a Local History label with this name.
    PutLabel(String),
    LayoutName(String),
    /// Create a scratch file with this extension.
    NewScratch(&'static str),
    /// A place in a file: line, column (Recent Locations, Go to Line:Column).
    Place(PathBuf, usize, usize),
    /// Set the edited breakpoint's condition (empty: none).
    BpCondition(String),
    /// Make the edited breakpoint a logpoint with this message.
    BpLog(String),
    BpPrint(String),
    BpRemove,
    /// Compare With…: the file to compare the first one with.
    CompareWith(PathBuf),
}

#[derive(Clone)]
struct PopupItem {
    label: String,
    detail: String,
    hint: String,
    target: Target,
}

struct Popup {
    kind: PopupKind,
    query: String,
    selected: usize,
    items: Vec<PopupItem>,
}

/// Structure tool window state: its scroll and the item it last followed the caret to.
#[derive(Default)]
struct StructureView {
    scroll: UniformListScrollHandle,
    bar: crate::scrollbar::BarState,
    follow: Option<usize>,
    /// Caret line of the active editor at the last repaint.
    caret: Option<usize>,
}

pub struct Workspace {
    root: PathBuf,
    runs: run_ui::Runs,
    /// Interpreters, the project interpreter, creating and syncing environments.
    env: Entity<python_env::PythonEnv>,
    /// What the open interpreter popup lists (taken when it opened).
    env_view: python_env::EnvView,
    problems: problems_ui::Problems,
    spell: spell_ui::Spell,
    refactor: refactor_ui::Refactor,
    /// Create Patch: the changes the popup saves.
    patch_files: Vec<git::FileChange>,
    lsp: lsp_ui::Lsp,
    nav: lsp_ui::Nav,
    places: places_ui::Places,
    symbols: project_ui::Symbols,
    text_index: text_index_ui::TextIndex,
    /// The open context menu.
    menu: Option<menu_ui::ContextMenu>,
    /// The file operation waiting for a name or a confirmation.
    file_op: Option<files_ui::FileOp>,
    import: Option<import_ui::Import>,
    /// The folder waiting for the This Window / New Window choice.
    project_pending: Option<PathBuf>,
    folder_picker: Option<folder_picker_ui::FolderPicker>,
    /// Git log › Interactively Rebase from Here… while open.
    rebase_dialog: Option<git_rebase_ui::RebaseDialog>,
    /// File › Get from Version Control… while open.
    clone_dialog: Option<clone_ui::CloneDialog>,
    /// Undo Git Action, Worktrees, the search for a broken commit, tabs per branch.
    flow: git_flow_ui::GitFlow,
    clipboard_link: clipboard_link_ui::ClipboardLink,
    project_setup: project_setup_ui::ProjectSetup,
    welcome_back: welcome_back_ui::WelcomeBack,
    file_job: file_job_ui::FileJob,
    deploy: deploy_ui::Deploy,
    sql_runs: sql_strings_ui::SqlRuns,
    /// The dialog of a database tool while it is open.
    form: Option<db_form_ui::Form>,
    query_history: Option<db_history_ui::History>,
    db_reports: db_plan_ui::DbReports,
    migrations: migrations_ui::Migrations,
    diagrams: Vec<db_diagram_ui::DbDiagram>,
    project_map: Option<project_map_ui::ProjectMap>,
    remote_files: remote_files_ui::RemoteFiles,
    new_project: Option<new_project_ui::NewProjectDialog>,
    /// Edit › Insert Sequence… while open.
    seq: Option<text_tools_ui::SeqDialog>,
    json_classes: Option<json_classes_ui::JsonDialog>,
    ts_client: Option<ts_client_ui::TsDialog>,
    changes: changes_ui::Changes,
    /// Run › Share Error… while open.
    share_dialog: Option<share_error_ui::ShareDialog>,
    /// The commands of a Markdown file whose ▶ was clicked, and the Terminal tab that ran the last one.
    doc_card: Option<doc_commands_ui::DocCard>,
    doc_tab: Option<u64>,
    speed: Option<compare_speed_ui::SpeedDialog>,
    structural: Option<structural_ui::StructuralDialog>,
    building: building::Building,
    quality: quality_ui::Quality,
    /// The picker of a clicked color swatch.
    color_picker: Option<color_picker_ui::ColorPicker>,
    regex: Option<regex_ui::RegexPanel>,
    /// The list of debugging code in the commit, while open.
    debug_code: Option<debug_code_ui::DebugCode>,
    /// The sample text of the regular expression panel, for the next time it opens.
    regex_sample: String,
    /// The editors whose file's dependencies the package index was asked about.
    versions_asked: std::collections::HashSet<gpui::EntityId>,
    doc_style: docstring_ui::ProjectStyle,
    configs: config_ui::Configs,
    vulns: vulns_ui::Vulns,
    enum_dialog: Option<enum_ui::EnumDialog>,
    inspections: inspections_ui::Inspections,
    tree: ProjectTree,
    tree_selected: Option<NodeId>,
    tree_scroll: UniformListScrollHandle,
    popup_scroll: UniformListScrollHandle,
    tree_bar: crate::scrollbar::BarState,
    structure_view: StructureView,
    files: Option<Arc<FileList>>,
    tabs: Vec<Tab>,
    active: Option<usize>,
    /// The tab strips of the two editor groups (index: `second`), and the (active tab, tab
    /// count) each last scrolled to, so a newly active tab is brought into view once.
    tab_scroll: [gpui::ScrollHandle; 2],
    tab_seen: [std::cell::Cell<(Option<usize>, usize)>; 2],
    /// The repository and the Git and Commit windows' state (step 17), created on first use.
    vcs: Option<Entity<vcs_model::VcsModel>>,
    toast: Option<(String, bool)>,
    toast_gen: u64,
    find: find_ui::Find,
    db: db_ui::Db,
    plots: plots_ui::Plots,
    services: services_ui::Services,
    /// Markdown previews and HTTP Client bars of open editors.
    companions: companion_ui::Companions,
    big: big_ui::BigTabs,
    /// Smokes that check the text right after an action: ruff runs on the UI thread.
    #[cfg(feature = "smoke")]
    ruff_at_once: bool,
    http: http_ui::Http,
    net: net_ui::Net,
    /// Hears the servers started here; there from the first one on.
    requests: Option<run::requests::Listener>,
    compare: compare_ui::Compare,
    docker: docker_ui::Docker,
    /// The debug session in front; `debugs` has them all.
    debug: Entity<debug::DebugModel>,
    debugs: debug::Sessions,
    /// Created on first open of the Python Console.
    pyc: Option<console_ui::PyConsole>,
    /// Counts the values asked for beside the code (workspace/line_value_ui.rs).
    last_value: u64,
    /// The format of the file that Go to Line was opened in, when it takes a path.
    path_format: Option<datatree::Format>,
    /// Steps of chains that a kernel works out.
    chains: Vec<(u64, gpui::WeakEntity<crate::chain_view::ChainView>)>,
    /// Editors whose code runs as it is typed (workspace/live_ui.rs).
    live: live_ui::LiveRuns,
    /// Notebooks' cells as the language server sees them (workspace/notebook_lsp_ui.rs).
    cell_code: notebook_lsp_ui::CellCode,
    fixture_types: fixtures_ui::FixtureTypes,
    /// The "press the keys" box of Keymap.
    key_capture: Option<keymap_ui::KeyCapture>,
    /// The keymap generation the resolver was built from.
    keymap_gen: u64,
    /// Run Anything history, newest first.
    ra_history: Vec<String>,
    /// The last coverage report (Run with Coverage).
    coverage: coverage_ui::Coverage,
    /// A coverage run whose report comes when its tab finishes.
    cov_pending: Option<coverage_ui::Pending>,
    /// Offer to install a missing package (coverage.py, debugpy), then launch again.
    install_offer: Option<install_offer_ui::InstallOffer>,
    /// The restricted-mode balloon is up (`trust_ui`).
    trust_balloon: bool,
    /// Updates: the balloon, the dialog and a download in progress.
    update: update_ui::Update,
    /// Help › About is open.
    about: bool,
    /// Copy Code as Picture.
    picture: Option<picture_ui::PictureDialog>,
    /// The one-time balloon asking for a star (`support_ui`).
    support_balloon: bool,
    /// Which of the balloons is up (`balloons`).
    balloons: balloons::Balloons,
    /// The last profile (Run › Profile).
    profile: profile_ui::Profiler,
    /// A profiled run whose stats come when its tab finishes.
    prof_pending: Option<profile_ui::Pending>,
    call_graph: Option<call_graph_ui::CallGraph>,
    log_source: Option<gpui::Task<()>>,
    types_run: Option<quality_ui::Watched>,
    fragment: Option<pin_ui::Pinned>,
    /// Before launch steps in progress.
    before: Option<before_launch_ui::Chain>,
    /// Members of a Compound whose Before launch steps wait for their turn.
    before_members: std::collections::VecDeque<(run::RunConfig, before_launch_ui::Then)>,
    /// The configuration whose Before launch just passed (its launch skips the check once).
    before_passed: Option<String>,
    /// The last `http(s)://` link opened from the Run console.
    last_url: Option<String>,
    /// pytest results per file for the run icons in the gutter.
    test_marks: run_marks_ui::TestMarks,
    test_failures: test_failures_ui::TestFailures,
    /// Created on first open of Python Packages.
    packages: Option<packages_ui::Packages>,
    /// Created on first open of the TODO window; then kept current on save.
    todo: todo_ui::Todo,
    tours: tours_ui::Tours,
    /// Repeated code: made by the first Locate Duplicates.
    duplicates: Option<Entity<duplicates_ui::DuplicatesModel>>,
    pulls: pr_ui::Pulls,
    hub: hub::Hub,
    /// Routes and templates of a Django / FastAPI / Flask project (built on first use).
    web: web_ui::WebState,
    /// Created on first open of the Endpoints window.
    endpoints: web_ui::Endpoints,
    /// The breakpoint whose condition the popup edits.
    debug_edit: Option<(Entity<Editor>, usize)>,
    settings_dialog: Option<settings_ui::SettingsDialog>,
    theme_switch: Option<theme_ui::ThemeSwitch>,
    first_run: Option<first_run_ui::FirstRun>,
    recent: Vec<PathBuf>,
    /// Bookmarks of files that are not open.
    bookmarks: Vec<bookmarks_ui::Stored>,
    marks_window: bookmarks_window::BookmarksWindow,
    /// The last one with a description that was removed.
    removed_bookmark: Option<bookmarks_ui::Stored>,
    /// Items of the File Structure / Bookmarks popup, taken when it opens.
    structure: Vec<PopupItem>,
    /// The folder the folder-crumb popup lists.
    crumb_dir: (PathBuf, String),
    /// The second editor group (split editor).
    split: Option<tabs_ui::Split>,
    /// Recently closed files (Reopen Closed Tab).
    closed: Vec<PathBuf>,
    /// Pinned tabs (both groups): kept first and spared by Close Other / All / Left / Right.
    pinned: std::collections::HashSet<gpui::EntityId>,
    /// Tool window sizes set by dragging the splitters.
    splits: splitter_ui::Splits,
    /// Expanded folders' modification times (the disk poll).
    dir_stamps: disk_ui::DirStamps,
    /// The window is the active one (another application is not in front).
    window_active: bool,
    left: Option<LeftTool>,
    bottom: Option<BottomTool>,
    popup: Option<Popup>,
    /// Created on first Alt+F12 — no shell process until the user asks for one.
    terminal: Option<Entity<TerminalPanel>>,
    memory: memory_use_ui::MemoryUse,
    resolver: KeyResolver,
    focus: FocusHandle,
    tree_focus: FocusHandle,
    shift_alone: bool,
    /// Double Ctrl ("Ctrl, Ctrl+Up"): when Ctrl was last tapped alone, whether it is held now
    /// alone, and whether this hold is the second tap (arrows clone the caret).
    ctrl_tap: Option<Instant>,
    ctrl_alone: bool,
    ctrl_clone: bool,
    status: String,
    /// What the status bar shows of `status`: a new message stays 6 s, then fades; the last
    /// 20 are kept for the history popup (a click on the message area).
    status_log: status_ui::StatusLog,
    /// The newest file-list scan; older ones that finish later are dropped.
    reindex_gen: u64,
    /// The `reindex_gen` of a full file-list scan still running.
    reindex_full: Option<u64>,
    /// Where the Terminal's first shell starts when Open In → Terminal opens it.
    terminal_start: Option<PathBuf>,
    /// Usage counts for the editors' "N usages" lines.
    code_vision: code_vision_ui::CodeVision,
    /// Run tabs with Auto-test on: the pending rerun after a save.
    auto_test: auto_test_ui::AutoTest,
    /// Distraction Free or Zen Mode, and the layout from before it.
    zen: Option<zen_ui::Zen>,
    /// The layout the name popup renames; none: it names a new one.
    layout_renamed: Option<String>,
    look: look::Look,
    recent_actions: recent_actions_ui::RecentActions,
    comfort: comfort::Comfort,
    /// The window of single files, without a project (`light_ui`).
    light: bool,
    /// The Export / Import Settings dialog.
    transfer: Option<settings_transfer_ui::Transfer>,
    /// What can be done about the last run that failed.
    run_help: run_help_ui::RunHelp,
    shortcut_hints: shortcut_hints_ui::Hints,
    trainer: shortcut_hints_ui::Trainer,
    startup: startup_ui::Startup,
    stacks: stacks_ui::Stacks,
    /// The menu item being run was clicked, not chosen with Enter.
    menu_clicked: bool,
    project_colors: project_color_ui::ProjectColors,
    taskbar: taskbar_ui::Taskbar,
    started: Instant,
}

/// An icon button of the title bar: 28 px square, hover background with radius 5.
/// Minimize, maximize / restore and close at the right end of the toolbar, drawn like
/// Windows 11's. Windows itself handles them (the areas answer WM_NCHITTEST with HTMINBUTTON
/// and the like), so Snap Layouts show on hovering maximize.
fn caption_buttons(maximized: bool) -> impl IntoElement {
    let glyph = |c: gpui::Hsla| div().size(px(10.)).flex().items_center().justify_center().text_color(c);
    // `occlude`: the click must not reach the window's root, whose focus handling would mark
    // it handled, and GPUI then never passes it on to Windows as a caption button press.
    let button = |id: &'static str, area: gpui::WindowControlArea| {
        div().id(id).occlude().w(px(46.)).h_full().flex().items_center().justify_center().window_control_area(area)
    };
    let fg = Theme::text_muted();
    let square = |size: f32| div().size(px(size)).border_1().border_color(fg);
    div()
        .h_full()
        .flex()
        .child(
            button("caption-min", gpui::WindowControlArea::Min).hover(|s| s.bg(Theme::hover_row())).child(glyph(fg).child(div().w(px(10.)).h(px(1.)).bg(fg))),
        )
        .child(button("caption-max", gpui::WindowControlArea::Max).hover(|s| s.bg(Theme::hover_row())).child(if maximized {
            // Restore: two overlapping squares.
            glyph(fg)
                .relative()
                .child(div().absolute().top(px(-2.)).left(px(2.)).child(square(8.)))
                .child(div().absolute().top(px(0.)).left(px(0.)).bg(if crate::theme::floating() { Theme::frame() } else { Theme::panel() }).child(square(8.)))
        } else {
            glyph(fg).child(square(10.))
        }))
        .child(
            button("caption-close", gpui::WindowControlArea::Close)
                .hover(|s| s.bg(gpui::rgb(0xc42b1c)))
                .group("caption-close")
                .child(crate::icons::ui_icon("x", 15., fg).group_hover("caption-close", |s| s.text_color(gpui::white()))),
        )
}

fn title_button(id: &'static str, icon: &'static str, color: gpui::Hsla, tip: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .w(px(28.))
        .h(ui_px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .cursor_pointer()
        .hover(|s| s.bg(Theme::hover_row()))
        .active(|s| s.bg(Theme::press()))
        .tooltip(move |_, cx| {
            // "Search Everywhere  Double Shift": the keys after the two spaces stay as they are.
            let text = match tip.split_once("  ") {
                Some((text, keys)) => format!("{}  {keys}", tr(text)),
                None => tr(tip).to_string(),
            };
            cx.new(|_| Tip(text.into())).into()
        })
        .child(crate::icons::ui_icon(icon, 16., color))
}

impl Workspace {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Before anything of the project starts (interpreter discovery, Git, linters).
        let light = root == light_ui::light_root();
        let trust_balloon = platform::trust::restricted() && !light;
        budget_probe::mark("workspace_new");
        // The size and state of the window for the next start (see window_state.rs).
        cx.observe_window_bounds(window, |_, window, _| crate::window_state::remember(window)).detach();
        // Read from the files: in a worktree `.git` is one that points elsewhere.
        let repo = if light { None } else { git::Repo::find(&root) };
        let branch = repo.as_ref().and_then(|r| r.head_name());
        let (runs, choice, imported_runs) = run_ui::Runs::new(&root);
        let env = Self::new_env(&root, choice, window, cx);
        budget_probe::mark("runs");
        if imported_runs > 0 {
            cx.defer_in(window, move |this: &mut Self, _, cx| {
                this.show_toast(trf("Imported {n} run configuration(s) from .idea", &[("n", &imported_runs.to_string())]), false, cx)
            });
        }
        cx.defer_in(window, move |this: &mut Self, _, cx| {
            if light {
                return;
            }
            this.remember_pyproject(cx);
            this.start_interpreter_discovery(cx);
            // The symbol index saved last time: Search Everywhere works before the walk ends.
            this.index_in_background(cx);
        });
        if std::env::var_os("LITEBRISK_IDE_BUDGET").is_some() {
            cx.defer_in(window, |this: &mut Self, window, cx| this.budget_probe(window, cx));
        }
        budget_probe::mark("smoke_hooks");
        let mut tree = ProjectTree::new(&root);
        tree.add_root(tr(scratch_ui::ROOT_NAME), &scratch_ui::scratch_dir());
        budget_probe::mark("tree");
        let focus = cx.focus_handle();
        let tree_focus = cx.focus_handle();

        // Index files off the UI thread.
        let scan_root = root.clone();
        let task = cx.background_executor().spawn(async move { FileList::scan(&scan_root) });
        cx.spawn(async move |this, cx| {
            let list = task.await;
            let n = list.files.len();
            let _ = this.update(cx, |this, cx| {
                this.files = Some(Arc::new(list));
                this.env_recheck_open(cx);
                this.index_in_background(cx);
                // The Endpoints stripe button shows only in a web project; the scan reads
                // the Python files of this list.
                this.scan_web_from(this.files.clone(), None, cx);
                this.status = trf("Indexed {n} files in {time}", &[("n", &n.to_string()), ("time", &format!("{:.0?}", this.started.elapsed()))]);
                this.refresh_popup_in(cx);
                if this.find.open {
                    this.schedule_search(cx);
                }
                cx.notify();
            });
        })
        .detach();

        // Autosave when the window loses focus.
        cx.observe_window_activation(window, |this: &mut Self, window, cx| {
            this.window_active = window.is_window_active();
            if !window.is_window_active() {
                this.save_all(cx);
                this.remember_session();
                crate::my_day::action();
                crate::my_day::left();
                cx.background_executor().spawn(async { crate::my_day::save() }).detach();
            } else {
                this.session_goes_on();
                this.check_clipboard_link(cx);
                // Back from another app: pick up external edits and git changes.
                this.reload_editors(cx);
                this.refresh_git(cx);
                this.poll_disk_now(window, cx);
                this.release_progress(cx);
                this.reload_project_colors(cx);
            }
        })
        .detach();
        // The data sources are read when the database is first used (`db_model`).
        let db = db_ui::Db::new(cx);
        // A project window starts with no plots: the last session's go.
        let _ = std::fs::remove_dir_all(run::plots::plots_dir(&root));
        // `.git` is looked for on disk; git confirms it in the background.
        let pulls = pr_ui::Pulls::new(&root, cx);
        let tours = tours_ui::Tours::new(&root, cx);
        let git = repo.map(|repo| git_ui::Git::new(repo, cx));
        let vcs = (git.is_some() || branch.is_some()).then(|| {
            let v = vcs_model::VcsModel::new(branch, cx);
            v.update(cx, |m, _| m.git = git);
            v
        });
        budget_probe::mark("git");
        if !light {
            cx.defer_in(window, |this: &mut Self, _, cx| this.start_git(cx));
        }
        // The Tools menu has their submenu in a project that has them.
        cx.defer_in(window, |this: &mut Self, _, cx| this.migrations_look(cx));

        window.focus(&tree_focus);
        let saved_bookmarks = bookmarks_ui::load(&root);
        let (debug, debugs) = debug::create(&root, window, cx);
        budget_probe::mark("bookmarks_debug");
        cx.defer_in(window, |this: &mut Self, window, cx| this.start_disk_poll(window, cx));
        cx.defer_in(window, |this: &mut Self, window, cx| this.start_recovery(window, cx));
        if !crate::smoke::active() || crate::smoke::on("LITEBRISK_IDE_SMOKE_UNTITLED") {
            cx.defer_in(window, |this: &mut Self, window, cx| this.recover_on_start(window, cx));
        } else {
            cx.defer_in(window, |this: &mut Self, window, cx| this.restore_notes(window, cx));
        }
        cx.defer_in(window, |this: &mut Self, window, cx| this.start_memory_trim(window, cx));
        cx.defer_in(window, |this: &mut Self, _, cx| this.watch_power(cx));
        cx.defer_in(window, |this: &mut Self, _, cx| this.update_on_start(cx));
        cx.defer_in(window, move |this: &mut Self, window, cx| {
            if light {
                return;
            }
            this.support_on_start(cx);
            this.load_shortcut_hints(cx);
            this.startup_tasks(window, cx);
            this.welcome_back_on_start(cx);
            if window.is_window_active() {
                this.check_clipboard_link(cx);
            }
        });
        // Closing the window saves everything first, without asking.
        let me = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_, cx| {
            let close = |this: &mut Self, cx: &mut Context<Self>| {
                let done = this.save_all_for_quit(cx);
                if !done {
                    this.close_after_saving(cx);
                }
                done
            };
            me.update(cx, close).unwrap_or(true)
        });
        #[cfg(feature = "smoke")]
        smoke::schedule(window, cx);
        cx.defer_in(window, |this: &mut Self, _, cx| this.update_taskbar_recent(cx));
        Self {
            project_colors: project_color_ui::ProjectColors::new(&root),
            taskbar: taskbar_ui::Taskbar::new(window),
            root,
            runs,
            env,
            env_view: Default::default(),
            problems: problems_ui::Problems::new(cx),
            spell: Default::default(),
            refactor: Default::default(),
            patch_files: Vec::new(),
            lsp: lsp_ui::Lsp::new(),
            nav: lsp_ui::Nav::default(),
            places: places_ui::Places::default(),
            symbols: project_ui::Symbols::default(),
            text_index: Default::default(),
            menu: None,
            file_op: None,
            import: None,
            project_pending: None,
            folder_picker: None,
            rebase_dialog: None,
            clone_dialog: None,
            flow: git_flow_ui::GitFlow::new(window),
            clipboard_link: Default::default(),
            project_setup: Default::default(),
            welcome_back: Default::default(),
            file_job: Default::default(),
            deploy: Default::default(),
            sql_runs: Default::default(),
            form: None,
            query_history: None,
            db_reports: Default::default(),
            migrations: Default::default(),
            diagrams: Vec::new(),
            project_map: None,
            remote_files: Default::default(),
            new_project: None,
            seq: None,
            json_classes: None,
            ts_client: None,
            changes: Default::default(),
            share_dialog: None,
            doc_card: None,
            doc_tab: None,
            speed: None,
            structural: None,
            building: building::Building::default(),
            quality: Default::default(),
            color_picker: None,
            regex: None,
            debug_code: None,
            regex_sample: String::new(),
            versions_asked: Default::default(),
            doc_style: Default::default(),
            configs: Default::default(),
            vulns: Default::default(),
            enum_dialog: None,
            inspections: Default::default(),
            tree,
            tree_selected: Some(0),
            tree_scroll: UniformListScrollHandle::new(),
            popup_scroll: UniformListScrollHandle::new(),
            tree_bar: Default::default(),
            structure_view: Default::default(),
            files: None,
            tabs: Vec::new(),
            tab_scroll: [gpui::ScrollHandle::new(), gpui::ScrollHandle::new()],
            tab_seen: Default::default(),
            active: None,
            vcs,
            toast: None,
            toast_gen: 0,
            find: find_ui::Find::new(),
            db,
            plots: plots_ui::Plots::new(cx),
            services: services_ui::Services { selected: None, focus: cx.focus_handle() },
            companions: Default::default(),
            big: Default::default(),
            #[cfg(feature = "smoke")]
            ruff_at_once: false,
            http: Default::default(),
            net: Default::default(),
            requests: None,
            compare: Default::default(),
            docker: Default::default(),
            debug,
            debugs,
            pyc: None,
            last_value: 0,
            path_format: None,
            chains: Vec::new(),
            live: Default::default(),
            cell_code: Default::default(),
            fixture_types: Default::default(),
            key_capture: None,
            keymap_gen: crate::keymap_store::generation(),
            ra_history: Vec::new(),
            coverage: coverage_ui::Coverage::new(cx),
            cov_pending: None,
            install_offer: None,
            trust_balloon,
            update: Default::default(),
            about: false,
            picture: None,
            support_balloon: false,
            balloons: Default::default(),
            profile: profile_ui::Profiler::new(cx),
            prof_pending: None,
            call_graph: None,
            log_source: None,
            types_run: None,
            fragment: None,
            before: None,
            before_members: Default::default(),
            before_passed: None,
            last_url: None,
            test_marks: Default::default(),
            test_failures: Default::default(),
            packages: None,
            todo: todo_ui::Todo::new(cx),
            tours,
            duplicates: None,
            pulls,
            web: Default::default(),
            endpoints: web_ui::Endpoints::new(cx),
            debug_edit: None,
            recent: Vec::new(),
            bookmarks: saved_bookmarks,
            marks_window: bookmarks_window::BookmarksWindow::new(cx),
            removed_bookmark: None,
            structure: Vec::new(),
            crumb_dir: (PathBuf::new(), String::new()),
            split: None,
            closed: Vec::new(),
            pinned: Default::default(),
            splits: Default::default(),
            dir_stamps: Default::default(),
            window_active: true,
            left: (!light).then_some(LeftTool::Project),
            bottom: None,
            popup: None,
            terminal: None,
            memory: Default::default(),
            resolver: KeyResolver::new(crate::keymap_store::effective()),
            focus,
            tree_focus,
            shift_alone: false,
            ctrl_tap: None,
            ctrl_alone: false,
            ctrl_clone: false,
            settings_dialog: None,
            theme_switch: None,
            first_run: None,
            status: tr("Indexing…").into(),
            status_log: Default::default(),
            reindex_gen: 0,
            reindex_full: None,
            terminal_start: None,
            code_vision: Default::default(),
            auto_test: Default::default(),
            zen: None,
            layout_renamed: None,
            look: Default::default(),
            recent_actions: Default::default(),
            comfort: Default::default(),
            light,
            hub: Default::default(),
            transfer: None,
            run_help: Default::default(),
            shortcut_hints: Default::default(),
            trainer: Default::default(),
            startup: Default::default(),
            stacks: Default::default(),
            menu_clicked: false,
            started: Instant::now(),
        }
    }

    fn project_name(&self) -> String {
        self.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| self.root.display().to_string())
    }

    fn active_editor(&self) -> Option<&Entity<Editor>> {
        match self.active.and_then(|i| self.tabs.get(i)) {
            // Under the history slider the file is not to be edited.
            Some(Tab::Editor(e)) if self.slider_over(e).is_none() => Some(e),
            _ => None,
        }
    }

    fn editors(&self) -> impl Iterator<Item = &Entity<Editor>> {
        self.all_tabs().filter_map(|t| match t {
            Tab::Editor(e) => Some(e),
            _ => None,
        })
    }

    /// Every editor that holds a file: the editor tabs, and the editors live diffs opened for
    /// files without a tab (the diff saves those). Saving, quitting and the disk poll cover all.
    fn file_editors(&self, cx: &App) -> Vec<Entity<Editor>> {
        let owned = self.all_tabs().filter_map(|t| if let Tab::Diff(d) = t { d.read(cx).owned_editor() } else { None });
        self.editors().cloned().chain(owned).collect()
    }

    /// Why closing `ed` now would lose edits, after `saved` was its attempt to save: a write
    /// error or a conflict with the disk. None when nothing would be lost.
    fn unsaved_reason(ed: &Editor, saved: &std::io::Result<bool>) -> Option<String> {
        if !(ed.buffer.is_dirty() && ed.read_error.is_none() && ed.path.is_some()) {
            return None;
        }
        Some(match (saved, ed.conflict_hint()) {
            (Err(err), _) => trf("Cannot save {file}: {err}", &[("file", &ed.title()), ("err", &err.to_string())]),
            (Ok(_), Some(hint)) => trf("{file} has unsaved changes, and {hint}", &[("file", &ed.title()), ("hint", hint)]),
            (Ok(_), None) => trf("{file} could not be saved", &[("file", &ed.title())]),
        })
    }

    /// The editor that has keyboard focus: the active tab or the commit message field.
    fn focused_editor(&self, window: &Window, cx: &App) -> Option<Entity<Editor>> {
        if let Some(e) = self.active_editor() {
            if e.read(cx).focus_handle(cx).is_focused(window) {
                return Some(e.clone());
            }
            if let Some(f) = e.read(cx).find_field_focused(window, cx) {
                return Some(f);
            }
        }
        if let Some(f) = self.big_field(window, cx) {
            return Some(f);
        }
        // The editable side of a live diff, the result of a merge.
        let tab_editor = match self.active.and_then(|i| self.tabs.get(i)) {
            Some(Tab::Diff(d)) => d.read(cx).live_editor(),
            Some(Tab::Merge(m)) => Some(m.read(cx).editor()),
            Some(Tab::Notebook(v)) => v.read(cx).focused_editor(window, cx),
            Some(Tab::Graph(v)) => Some(v.read(cx).search_field().clone()),
            _ => None,
        };
        {
            if let Some(e) = tab_editor {
                if e.read(cx).focus_handle(cx).is_focused(window) {
                    return Some(e);
                }
                if let Some(f) = e.read(cx).find_field_focused(window, cx) {
                    return Some(f);
                }
            }
        }
        let git_fields = self.git(cx).map(|g| [g.message.clone(), g.filter.field.clone()]).into_iter().flatten();
        let console = self.pyc.as_ref().map(|p| p.input.clone());
        let table = self.active_table(cx).map(|v| v.read(cx).filter_field().clone());
        let translations = self.shown_translations(cx).map(|v| v.read(cx).fields()).into_iter().flatten();
        let tree = self.shown_tree(cx).map(|v| v.read(cx).fields()).into_iter().flatten();
        let sample = self.active_template().and_then(|v| v.read(cx).data_field());
        let packages = self.packages.as_ref().map(|p| p.fields()).into_iter().flatten();
        let pulls = self.pulls.fields(cx);
        let json = self.json_classes.as_ref().map(|d| d.fields()).into_iter().flatten();
        let speed = self.speed.as_ref().map(|d| d.fields()).into_iter().flatten();
        let structural = self.structural.as_ref().map(|d| d.fields()).into_iter().flatten();
        // Without its fields here a dialog's Backspace does nothing and its Ctrl+V goes to the open file.
        let sequence = self.seq.as_ref().map(|d| d.fields()).into_iter().flatten();
        let clone = self.clone_dialog.as_ref().map(|d| d.fields().map(Entity::clone)).into_iter().flatten();
        let project = self.new_project.as_ref().map(|d| d.fields()).into_iter().flatten();
        let rebase = self.rebase_dialog.as_ref().map(|d| d.message_field());
        let enums = self.enum_dialog.as_ref().map(|d| d.fields()).into_iter().flatten();
        let color = self.color_picker.as_ref().map(|d| d.text.clone());
        let regex = self.regex.as_ref().map(|d| d.fields()).into_iter().flatten();
        let flow = self.flow_fields();
        let share = self.share_dialog.as_ref().map(|d| d.message.clone());
        let deploy = self.deploy.dialog.as_ref().map(|d| d.fields().map(Entity::clone)).into_iter().flatten();
        let folders = match self.active.and_then(|i| self.tabs.get(i)) {
            Some(Tab::Folders(v)) => vec![v.read(cx).filter_field().clone()],
            Some(Tab::Remote(v)) => v.read(cx).fields().map(Entity::clone).to_vec(),
            Some(Tab::Archive(v)) => vec![v.read(cx).field().clone()],
            _ => Vec::new(),
        };
        let dialogs = json.chain(speed).chain(structural).chain(sequence).chain(share).chain(clone).chain(project).chain(rebase).chain(self.look_fields()).chain(deploy).chain(folders).chain(self.sql_runs.fields()).chain(flow);
        let dialogs = dialogs.chain(self.hub_fields(cx)).chain(self.marks_window.fields()).chain(self.tours.fields(cx)).chain(color).chain(regex).chain(enums).chain(self.net_fields(cx));
        let dialogs = dialogs.chain(self.form_fields()).chain(self.query_history.as_ref().map(|h| h.field())).chain(self.inspections_field()).chain(self.endpoints.field(cx)).chain(self.building.fields());
        let api = self.active_api(cx).map(|v| v.read(cx).fields(cx)).into_iter().flatten();
        let dialogs = dialogs.chain(self.ts_client.as_ref().map(|d| d.fields()).into_iter().flatten()).chain(api);
        git_fields.chain(console).chain(table).chain(translations).chain(tree).chain(sample).chain(packages).chain(pulls).chain(dialogs).find(|m| m.read(cx).focus_handle(cx).is_focused(window))
    }

    /// Save All before the window closes. False (stay open) when an editor still has edits
    /// that could not be written: a conflict with the disk or a write error. Quitting then
    /// would lose them, as closing that tab would.
    pub(crate) fn save_all_for_quit(&mut self, cx: &mut Context<Self>) -> bool {
        // Replace All in Files writes files in the background: quitting would stop it halfway.
        if self.find.replace_running() {
            self.show_toast(tr("Replace All in Files is still running: wait for it, or cancel it in the status bar, then close").into(), true, cx);
            cx.notify();
            return false;
        }
        if self.file_job_running() {
            self.show_toast(tr("Files are still being copied: wait for it, or cancel it, then close").into(), true, cx);
            self.file_job_show(cx);
            return false;
        }
        self.save_all(cx);
        if !self.big_may_quit(cx) {
            cx.notify();
            return false;
        }
        let stuck = self.file_editors(cx).into_iter().find(|e| {
            let ed = e.read(cx);
            ed.buffer.is_dirty() && ed.read_error.is_none() && ed.path.is_some()
        });
        let Some(e) = stuck else {
            // Everything is on disk: the crash copies of this window would only bring back
            // older text at the next start.
            crate::recovery::forget_all();
            self.remember_session();
            return true;
        };
        // A write error gets the banner too (Save Again or Discard).
        let saved = if e.read(cx).disk_conflict.is_none() { e.update(cx, |e, _| e.save_for_close()) } else { Ok(false) };
        let Some(msg) = Self::unsaved_reason(e.read(cx), &saved) else {
            // Written this time: look at the others.
            return self.save_all_for_quit(cx);
        };
        self.show_toast(msg, true, cx);
        cx.notify();
        false
    }

    fn save_all(&mut self, cx: &mut Context<Self>) {
        self.commit_translations(cx);
        self.actions_on_save(cx);
        let mut saved = 0;
        let mut saved_paths = Vec::new();
        let mut problem = None;
        for t in self.file_editors(cx) {
            t.update(cx, |e, cx| {
                match e.save() {
                    Ok(true) => {
                        saved += 1;
                        saved_paths.extend(e.path.clone());
                    }
                    Ok(false) => {}
                    Err(err) => problem = Some(trf("Cannot save {file}: {err}", &[("file", &e.title()), ("err", &err.to_string())])),
                }
                if let Some(n) = e.encoding_note.take() {
                    problem = Some(format!("{}: {n}", e.title()));
                }
                if e.disk_conflict.is_some() {
                    cx.notify();
                }
            });
        }
        let (notebooks, nb_problem) = self.save_notebooks(cx);
        saved += notebooks.len();
        saved_paths.extend(notebooks);
        if let Some(p) = problem.or(nb_problem) {
            self.status = p.clone();
            self.show_toast(p, true, cx);
        }
        self.pyproject_saved(&saved_paths, cx);
        self.web_files_saved(&saved_paths, cx);
        self.disk_files_saved(&saved_paths, cx);
        self.env_files_saved(&saved_paths, cx);
        self.tours_saved(&saved_paths, cx);
        self.mock_files_saved(&saved_paths, cx);
        self.live_pages_saved(&saved_paths, cx);
        self.text_files_saved(&saved_paths, cx);
        self.deploy_files_saved(&saved_paths, cx);
        self.remote_files_saved(&saved_paths, cx);
        if !saved_paths.is_empty() {
            self.code_vision_saved(cx);
        }
        self.auto_test_saved(&saved_paths, cx);
        self.todo_files_saved(saved_paths, cx);
        if saved > 0 {
            self.persist_bookmarks(cx);
            self.status = trf("Saved {n} file(s)", &[("n", &saved.to_string())]);
            self.refresh_git(cx);
            if self.bottom == Some(BottomTool::Problems) && self.problems.tab == problems_ui::ProblemsTab::Project {
                self.check_project(cx);
            }
        }
    }

    fn reload_editors(&mut self, cx: &mut Context<Self>) {
        for e in self.file_editors(cx) {
            e.update(cx, |e, cx| {
                if e.reload_from_disk() {
                    cx.notify();
                }
            });
        }
    }

    pub fn open_file(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.save_all(cx);
        if notebook_ui::is_notebook(path) {
            self.open_notebook(path, window, cx);
            return;
        }
        if self.open_non_text(path, window, cx) {
            return;
        }
        let path = path.to_path_buf();
        self.recent.retain(|p| *p != path);
        self.recent.insert(0, path.clone());
        self.recent.truncate(50);
        if let Some(i) = self.tabs.iter().position(|t| Self::tab_path(t, cx).as_deref() == Some(path.as_path())) {
            self.active = Some(i);
        } else if self.activate_in_other_pane(&path, window, cx) || self.open_big(&path, window, cx) {
        } else {
            let ed = cx.new(|cx| Editor::open(&path, cx));
            self.load_vcs_base(ed.clone(), cx);
            self.watch_editor(&ed, window, cx);
            self.attach_companion(&ed, window, cx);
            self.adopt_bookmarks(&ed, cx);
            self.adopt_breakpoints(&ed, cx);
            ed.update(cx, |e, _| e.collapse_imports());
            // Read-only text (undecodable bytes): say why typing does nothing.
            if let Some(err) = ed.read(cx).read_error.clone().filter(|_| ed.read(cx).buffer.len_chars() > 0) {
                self.show_toast(format!("{}: {err}", ed.read(cx).title()), true, cx);
            }
            if ed.read(cx).is_big() {
                let msg = trf(
                    "Large file ({n} lines): inlay hints are off; fold markers and completion words update lazily",
                    &[("n", &ed.read(cx).buffer.len_lines().to_string())],
                );
                self.status = msg.clone();
                self.show_toast(msg, false, cx);
            }
            self.offer_json(&ed, cx);
            self.add_tab(Tab::Editor(ed));
            self.enforce_tab_limit(window, cx);
        }
        self.focus_editor(window, cx);
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        window.set_window_title(&if self.light { format!("{name} - Litebrisk IDE") } else { format!("{} – {name} - Litebrisk IDE", self.project_name()) });
        cx.notify();
    }

    fn active_graph(&self) -> Option<&Entity<crate::graph_view::GraphView>> {
        match self.active.and_then(|i| self.tabs.get(i)) {
            Some(Tab::Graph(v)) => Some(v),
            _ => None,
        }
    }

    fn add_tab(&mut self, tab: Tab) {
        let insert_at = self.active.map(|i| i + 1).unwrap_or(self.tabs.len()).min(self.tabs.len()).max(self.pinned_count());
        self.tabs.insert(insert_at, tab);
        self.active = Some(insert_at);
    }

    fn close_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i >= self.tabs.len() {
            return;
        }
        if !self.big_may_close(i, cx) {
            return;
        }
        // A live diff's own editor is written when the diff closes, like a tab's, and the diff
        // stays open when it cannot be (its banner offers Reload or Keep Mine).
        let own = match &self.tabs[i] {
            Tab::Diff(d) => d.read(cx).owned_editor(),
            Tab::Editor(e) => Some(e.clone()),
            _ => None,
        };
        if let Some(e) = own {
            let saved = e.update(cx, |e, _| e.save_for_close());
            if let Some(msg) = Self::unsaved_reason(e.read(cx), &saved) {
                // Not written (conflict with the disk, or an error): closing would lose the edits.
                self.active = Some(i);
                self.show_toast(msg, true, cx);
                cx.notify();
                return;
            }
        }
        if let Tab::Notebook(v) = self.tabs[i].clone() {
            if let Err(msg) = v.update(cx, |v, cx| v.save(cx)) {
                self.active = Some(i);
                self.show_toast(msg, true, cx);
                cx.notify();
                return;
            }
            self.remember_closed(v.read(cx).path.clone());
        }
        if let Tab::Editor(e) = self.tabs[i].clone() {
            if let Some(p) = e.read(cx).path.clone() {
                self.ty_close(&p);
                let kept = if notes_ui::is_note(&p) { self.note_closed(p) } else { Some(p) };
                if let Some(p) = kept {
                    self.remember_closed(p);
                }
            }
            self.stash_bookmarks(&e, cx);
            self.stash_breakpoints(&e, cx);
        } else if let Some(p) = Self::tab_path(&self.tabs[i], cx) {
            self.remember_closed(p);
        }
        self.tabs.remove(i);
        if self.tabs.is_empty() && self.split.is_some() {
            // The group is empty: the other one takes the whole area.
            self.collapse_empty_pane();
            self.focus_editor(window, cx);
            cx.notify();
            return;
        }
        self.active = if self.tabs.is_empty() { None } else { Some(i.min(self.tabs.len() - 1)) };
        if self.active.is_some() {
            self.focus_editor(window, cx);
        } else {
            window.focus(&self.tree_focus);
        }
        cx.notify();
    }

    /// A popup closed without acting: back to where it was opened from. File operations
    /// (Rename, Copy, Move, Delete, New) come from the Project tree; the editor otherwise, or
    /// the tree when no file is open.
    fn focus_after_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.file_op.take().is_some() || self.active.is_none() {
            window.focus(&self.tree_focus);
        } else {
            self.focus_editor(window, cx);
        }
    }

    fn focus_editor(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.active.and_then(|i| self.tabs.get(i)) {
            // A file shown as a table takes the keys there, not in the text that is not in view.
            if let Some(v) = self.active_table(cx) {
                v.read(cx).focus(window, cx);
                return;
            }
            if let Some(v) = self.shown_translations(cx) {
                v.read(cx).focus(window, cx);
                return;
            }
            if let Some(v) = self.shown_tree(cx) {
                v.read(cx).focus(window, cx);
                return;
            }
            let f = match t {
                Tab::Editor(e) => self.slider_over(e).map_or_else(|| t.focus(cx), |s| s.read(cx).focus_handle(cx)),
                _ => t.focus(cx),
            };
            window.focus(&f);
        }
    }

    fn toggle_left(&mut self, tool: LeftTool, window: &mut Window, cx: &mut Context<Self>) {
        if self.left == Some(tool) && (tool != LeftTool::Project || self.tree_focus.is_focused(window)) {
            self.left = None;
            self.focus_editor(window, cx);
        } else {
            self.left = Some(tool);
            match tool {
                LeftTool::Project => window.focus(&self.tree_focus),
                LeftTool::Bookmarks => self.bookmarks_shown(window, cx),
                LeftTool::Tours => self.tours_shown(window, cx),
                _ => {}
            }
        }
    }

    fn terminal_focused(&self, window: &Window, cx: &App) -> bool {
        self.terminal.as_ref().is_some_and(|t| t.read(cx).focus_handle(cx).is_focused(window))
    }

    /// Alt+F12: open+focus; if open but unfocused, focus; if focused, hide.
    pub(super) fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bottom == Some(BottomTool::Terminal) && self.terminal_focused(window, cx) {
            self.bottom = None;
            self.focus_editor(window, cx);
            return;
        }
        let root = self.root.clone();
        let term = match &self.terminal {
            Some(t) if !t.read(cx).is_empty() => t.clone(),
            _ => {
                let activation = self.terminal_activation(cx);
                let dir = self.terminal_start.take();
                let t = cx.new(|cx| TerminalPanel::new_in(root, activation, dir, cx));
                // Hide the tool window when the last shell exits.
                cx.observe(&t, |this: &mut Self, t, cx| {
                    if t.read(cx).is_empty() && this.bottom == Some(BottomTool::Terminal) {
                        this.bottom = None;
                        this.terminal = None;
                        cx.notify();
                    }
                })
                .detach();
                cx.subscribe_in(&t, window, |this: &mut Self, _, ev, window, cx| this.open_output_link(ev, window, cx)).detach();
                self.terminal = Some(t.clone());
                t
            }
        };
        self.bottom = Some(BottomTool::Terminal);
        let f = term.read(cx).focus_handle(cx);
        window.focus(&f);
    }

    /// Open In → Terminal: a shell in `dir`, in a new tab when the Terminal is open already.
    pub(super) fn open_terminal_in(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        match self.terminal.clone().filter(|t| !t.read(cx).is_empty()) {
            Some(t) => {
                t.update(cx, |t, cx| {
                    t.new_tab_in(dir);
                    cx.notify();
                });
                self.bottom = Some(BottomTool::Terminal);
                window.focus(&t.read(cx).focus_handle(cx));
            }
            None => {
                self.terminal_start = Some(dir);
                self.bottom = None;
                self.toggle_terminal(window, cx);
            }
        }
        cx.notify();
    }

    fn toggle_bottom(&mut self, tool: BottomTool, window: &mut Window, cx: &mut Context<Self>) {
        if tool == BottomTool::Terminal {
            return self.toggle_terminal(window, cx);
        }
        if self.bottom == Some(tool) {
            self.bottom = None;
            self.focus_editor(window, cx);
        } else {
            self.bottom = Some(tool);
        }
    }

    // --- Key routing ---------------------------------------------------------

    fn contexts(&self, window: &Window, cx: &App) -> Vec<KeyContext> {
        if let Some(e) = self.focused_editor(window, cx) {
            if e.read(cx).is_sql() {
                vec![KeyContext::SqlConsole, KeyContext::Editor]
            } else {
                vec![KeyContext::Editor]
            }
        } else if self.big_focused(window, cx) {
            vec![KeyContext::Editor]
        } else if self.db.focus.is_focused(window) {
            vec![KeyContext::DatabaseView, KeyContext::ToolWindow]
        } else if self.plots.focus.is_focused(window) {
            vec![KeyContext::ToolWindow]
        } else if self.focused_grid(window, cx).is_some() {
            vec![KeyContext::DataGrid]
        } else if self.tree_focus.is_focused(window) {
            vec![KeyContext::ProjectView, KeyContext::ToolWindow]
        } else if self.commit_focused(window, cx) {
            vec![KeyContext::CommitView, KeyContext::ToolWindow]
        } else if self.git(cx).is_some_and(|g| g.log_focus.is_focused(window)) {
            vec![KeyContext::GitLog, KeyContext::ToolWindow]
        } else if self.find_window_focused(window) {
            vec![KeyContext::FindView, KeyContext::ToolWindow]
        } else if self.problems_focused(window) {
            vec![KeyContext::ProblemsView, KeyContext::ToolWindow]
        } else if self.active_diff(window, cx).is_some() {
            vec![KeyContext::DiffView]
        } else {
            vec![]
        }
    }

    fn active_diff(&self, window: &Window, cx: &App) -> Option<Entity<DiffView>> {
        match self.active.and_then(|i| self.tabs.get(i)) {
            Some(Tab::Diff(d)) if d.read(cx).focus_handle(cx).is_focused(window) => Some(d.clone()),
            _ => None,
        }
    }

    /// The active merge tab while focus is anywhere in it (its result editor too).
    pub(super) fn merge_in_focus(&self, window: &Window, cx: &App) -> Option<Entity<MergeView>> {
        match self.active.and_then(|i| self.tabs.get(i)) {
            Some(Tab::Merge(m)) if m.read(cx).focus_handle(cx).contains_focused(window, cx) => Some(m.clone()),
            _ => None,
        }
    }

    /// The active diff tab while focus is anywhere in it (its live editor too): F7 / F4.
    pub(super) fn diff_in_focus(&self, window: &Window, cx: &App) -> Option<Entity<DiffView>> {
        match self.active.and_then(|i| self.tabs.get(i)) {
            Some(Tab::Diff(d)) if d.read(cx).focus_handle(cx).contains_focused(window, cx) => Some(d.clone()),
            _ => None,
        }
    }

    fn on_key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        crate::paint_now::request(window);
        self.sync_keymap();
        self.note_key(&e.keystroke, window, cx);
        self.shortcut_hint_typing();
        self.count_action(cx);
        if self.key_capture.is_some() {
            self.key_capture_key(e, window, cx);
            cx.stop_propagation();
            return;
        }
        self.shift_alone = false;
        self.ctrl_alone = false;
        self.ctrl_tap = None;
        if self.ctrl_clone && self.popup.is_none() && matches!(e.keystroke.key.as_str(), "up" | "down") {
            let m = e.keystroke.modifiers;
            if m.control && !m.shift && !m.alt && !m.platform {
                if let Some(ed) = self.focused_editor(window, cx) {
                    let a = if e.keystroke.key == "up" { Action::CloneCaretAbove } else { Action::CloneCaretBelow };
                    ed.update(cx, |ed, cx| ed.perform(a, window, cx));
                    cx.stop_propagation();
                    return;
                }
            }
        }
        // Before Services: a dialog without fields has its focus.
        if self.popup.is_none() && self.menu.is_none() && self.net_dialog_key(e, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.bottom == Some(BottomTool::Services) && self.services_key(e, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.menu.is_some() {
            if !e.keystroke.modifiers.modified() || e.keystroke.key == "escape" {
                self.menu_key(e, window, cx);
                cx.stop_propagation();
                return;
            }
            self.menu = None;
        }
        if self.look_key(e, window, cx) || self.comfort_key(e, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.first_run.is_some() {
            self.first_run_key(e, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.theme_switch.is_some() {
            self.theme_switch_key(e, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.memory_list_open() {
            self.memory_list_key(e, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.db.dialog_open(cx) {
            self.db_dialog_key(e, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.git_dialog_open(cx) {
            self.git_dialog_key(e, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.building_key(e, window, cx) {
            cx.stop_propagation();
            return;
        }
        // The form of a script is open over the configurations.
        if self.runs.dialog.is_some() && self.building.form.is_none() {
            self.run_dialog_key(e, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.debug.read(cx).chooser.is_some() {
            self.chooser_key(e, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.debugs.breakpoints.read(cx).dialog.is_some() {
            self.bp_dialog_key(e, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.popup.is_none() && self.plots.focus.is_focused(window) && self.plots_key(e, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.folder_picker.is_some() {
            self.picker_key(e, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.file_job_key(e, window, cx) || self.deploy_config_key(e, window, cx) || self.inspections_key(e, window, cx) || self.flow_key(e, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.rebase_key(e, window, cx) || self.clone_key(e, window, cx) || self.new_project_key(e, window, cx) || self.sql_run_key(e, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.form_key(e, window, cx) || self.query_history_key(e, window, cx) || self.db_report_key(e, window, cx) || self.migrations_key(e, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.project_setup_key(e, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.transfer_open() {
            self.transfer_key(e, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.update.dialog_open() {
            self.update_dialog_key(e, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.picture.is_some() {
            self.picture_key(e, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.about {
            self.about_key(e, cx);
            cx.stop_propagation();
            return;
        }
        if self.settings_dialog.is_some() && self.popup.is_none() {
            self.settings_key(e, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.find.open {
            self.find_key(e, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.popup.is_some() {
            self.popup_key(e, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.history_slider_key(e, window, cx) {
            cx.stop_propagation();
            return;
        }
        if self.share_error_key(e, window, cx) || (!keys::convert(&e.keystroke).is_modifier_only() && self.doc_commands_key(e, window, cx)) {
            cx.stop_propagation();
            return;
        }
        if self.popup.is_none() && self.debug_key(e, window, cx) {
            cx.stop_propagation();
            return;
        }
        let stroke = keys::convert(&e.keystroke);
        if stroke.is_modifier_only() {
            return;
        }
        if self.popup.is_none() && self.bookmark_jump_key(&e.keystroke, window, cx) {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.terminal_focused(window, cx) {
            let t = self.terminal.clone();
            self.terminal_key(t, &[KeyContext::Terminal], e, stroke, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.run_panel_focused(window, cx) {
            let t = self.runs.panel.clone();
            self.terminal_key(t, &[KeyContext::RunConsole, KeyContext::Terminal], e, stroke, window, cx);
            cx.stop_propagation();
            return;
        }
        if self.sequence_key(e, window, cx)
            || self.json_classes_key(e, window, cx)
            || self.changes_key(e, window, cx)
            || self.ts_client_key(e, window, cx)
            || self.speed_key(e, window, cx)
            || self.structural_key(e, window, cx)
            || self.color_picker_key(e, window, cx)
            || self.regex_key(e, window, cx)
            || self.debug_code_key(e, window, cx)
            || self.enum_key(e, window, cx)
            || self.net_key(e, window, cx)
            || self.python_console_key(e, window, cx)
            || self.packages_key(e, window, cx)
            || self.todo_key(e, window, cx)
            || self.hub_key(e, window, cx)
            || self.bookmarks_key(e, window, cx)
            || self.tours_key(e, window, cx)
            || self.endpoints_key(e, window, cx)
            || self.active_table(cx).is_some_and(|v| v.update(cx, |v, cx| v.filter_key(&e.keystroke, window, cx)))
            || self.translations_key(e, window, cx)
            || self.data_tree_key(e, window, cx)
            || self.api_key(e, window, cx)
            || self.active_graph().cloned().is_some_and(|v| v.update(cx, |v, cx| v.key(&e.keystroke, window, cx)))
        {
            cx.stop_propagation();
            return;
        }
        if self.git_pre_key(e, window, cx) || self.notebook_key(e, window, cx) || self.big_key(e, window, cx) {
            cx.stop_propagation();
            return;
        }
        // The search bar handles Enter, Esc, F3, Tab and its toggles typed in its fields.
        if let Some(ed) = self.active_editor().cloned() {
            if ed.read(cx).find_field_focused(window, cx).is_some() && ed.update(cx, |ed, cx| ed.find_key(&e.keystroke, window, cx)) {
                cx.stop_propagation();
                return;
            }
        }
        // The completion list takes arrows, Enter, Tab and Esc while it is open.
        let m = &e.keystroke.modifiers;
        if !(m.control || m.alt || m.shift || m.platform) {
            if let Some(ed) = self.focused_editor(window, cx).filter(|ed| ed.read(cx).completion_open()) {
                let key = e.keystroke.key.clone();
                if ed.update(cx, |ed, cx| ed.completion_key(&key, cx)) {
                    cx.stop_propagation();
                    return;
                }
            }
        }
        if self.vim_key(e, window, cx) {
            cx.stop_propagation();
            return;
        }
        let ctx = self.contexts(window, cx);
        match self.resolver.key_down(stroke, &ctx) {
            Resolution::Action(a) => {
                cx.stop_propagation();
                self.shortcut_used(a, false, cx);
                self.dispatch(a, window, cx);
            }
            Resolution::Pending => {
                self.note_chord();
                cx.stop_propagation()
            }
            Resolution::Unhandled => {
                let handled = match ctx.first() {
                    Some(&KeyContext::ProjectView) => self.tree_key(&e.keystroke.key, window, cx),
                    Some(&KeyContext::CommitView) => self.commit_key(&e.keystroke, window, cx),
                    Some(&KeyContext::GitLog) => self.log_key(&e.keystroke, window, cx),
                    Some(&KeyContext::FindView) => self.find_window_key(&e.keystroke, window, cx),
                    Some(&KeyContext::ProblemsView) => self.problems_key(&e.keystroke, window, cx),
                    Some(&KeyContext::DatabaseView) => self.db_tree_key(&e.keystroke, window, cx),
                    Some(&KeyContext::DataGrid) => match self.focused_grid(window, cx) {
                        Some(g) => g.update(cx, |g, cx| g.key(&e.keystroke, window, cx)),
                        None => false,
                    },
                    _ => false,
                };
                if handled {
                    cx.stop_propagation();
                }
                // Otherwise the key goes on to the focused view, and the platform turns it into
                // text for an input handler (control characters, as from an unbound Ctrl+key,
                // are dropped there).
            }
        }
    }

    /// "Override IDE shortcuts" mode: the shell gets the keys, except a short list of
    /// IDE actions (tool windows, Find Action, run/debug). Esc returns to the editor unless a
    /// full-screen app (vim, less, htop) is running.
    fn terminal_key(
        &mut self,
        term: Option<Entity<TerminalPanel>>,
        ctx: &[KeyContext],
        e: &KeyDownEvent,
        stroke: keymap::Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use Action as A;
        const IDE_ACTIONS: &[Action] = &[
            A::ToggleProjectWindow,
            A::ToggleBookmarksWindow,
            A::ToggleFindWindow,
            A::ToggleRunWindow,
            A::ToggleDebugWindow,
            A::ToggleProblemsWindow,
            A::ToggleStructureWindow,
            A::ToggleServicesWindow,
            A::ToggleGitWindow,
            A::ToggleCommitWindow,
            A::ToggleTerminalWindow,
            A::HideAllToolWindows,
            A::RestoreCurrentLayout,
            A::HideActiveToolWindow,
            A::FindAction,
            A::Settings,
            A::Run,
            A::Debug,
            A::RunContext,
            A::DebugContext,
            A::Stop,
            A::FindInFiles,
            A::SaveAll,
            A::ToggleDatabaseWindow,
            A::TogglePlotsWindow,
            A::Rerun,
            A::RepeatFailure,
            A::SelectRunConfiguration,
            A::TogglePythonConsole,
            A::TogglePythonPackages,
            A::ToggleTodoWindow,
            A::ToggleEndpointsWindow,
        ];
        let Some(term) = term else { return };
        let k = &e.keystroke;
        let plain_esc = k.key == "escape" && !k.modifiers.shift && !k.modifiers.control && !k.modifiers.alt;
        if plain_esc && !term.read(cx).alt_screen() && !term.read(cx).search_open() {
            self.focus_editor(window, cx);
            cx.notify();
            return;
        }
        if let Resolution::Action(a) = self.resolver.key_down(stroke, ctx) {
            if IDE_ACTIONS.contains(&a) {
                self.shortcut_used(a, false, cx);
                self.dispatch(a, window, cx);
                return;
            }
        }
        self.resolver.cancel();
        term.update(cx, |t, cx| t.key(k, cx));
    }

    fn on_modifiers(&mut self, e: &ModifiersChangedEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = e.modifiers;
        if self.track_ctrl(m) {
            // Ctrl tapped twice with nothing in between: Run Anything.
            self.shortcut_used(Action::RunAnything, true, cx);
            self.dispatch(Action::RunAnything, window, cx);
            return;
        }
        let only_shift = m.shift && !m.control && !m.alt && !m.platform;
        if only_shift {
            self.shift_alone = true;
        } else if !m.shift && !m.control && !m.alt && !m.platform && self.shift_alone {
            self.shift_alone = false;
            if let Resolution::Action(a) = self.resolver.modifier_tapped("shift", Instant::now()) {
                self.shortcut_used(a, true, cx);
                self.dispatch(a, window, cx);
            }
        } else {
            self.shift_alone = false;
        }
    }

    fn dispatch(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        use Action as A;
        if crate::stall::enabled() {
            crate::stall::note(format!("action {action:?}"));
        }
        self.recent_actions.note(action);
        if self.light_refuses(action) {
            cx.notify();
            return;
        }
        if self.big_action(action, window, cx) {
            cx.notify();
            return;
        }
        // Before code insight: Shift+F6 in the Project view renames the file, not a symbol.
        if self.file_action(action, window, cx) {
            cx.notify();
            return;
        }
        if self.refactor_action(action, window, cx) {
            cx.notify();
            return;
        }
        if self.vcs_dialog_action(action, window, cx) {
            cx.notify();
            return;
        }
        if self.lsp_action(action, window, cx) {
            cx.notify();
            return;
        }
        if self.compare_action(action, window, cx)
            || self.deploy_action(action, window, cx)
            || self.http_action(action, cx)
            || self.net_action(action, window, cx)
            || self.translations_action(action, window, cx)
            || self.tree_action(action, window, cx)
        {
            cx.notify();
            return;
        }
        if matches!(action, A::SearchEverywhere | A::GotoFile | A::GotoClass | A::GotoSymbol) {
            self.ensure_symbols(cx);
        }
        match action {
            A::SearchEverywhere => self.open_popup(PopupKind::SearchEverywhere(SeTab::All)),
            A::GotoFile => self.open_popup(PopupKind::SearchEverywhere(SeTab::Files)),
            A::GotoClass => self.open_popup(PopupKind::SearchEverywhere(SeTab::Classes)),
            A::GotoSymbol => self.open_popup(PopupKind::SearchEverywhere(SeTab::Symbols)),
            A::OpenProject => self.project_cmd(project_ui::ProjectCmd::Open, window, cx),
            A::OpenFile => self.open_file_dialog(window, cx),
            A::MainMenu => {
                let entries = self.main_menu_entries(cx);
                self.open_menu(gpui::point(px(8.), px(40.)), entries, cx);
            }
            A::NewProject => self.project_cmd(project_ui::ProjectCmd::New, window, cx),
            A::RecentProjects => self.open_popup(PopupKind::Projects),
            A::Keymap => self.open_popup(PopupKind::Keymap),
            A::CheckForUpdates => self.check_for_updates(true, cx),
            A::WhatsNew => self.whats_new(cx),
            A::About => self.open_about(cx),
            A::FirstRunSetup => self.open_first_run(window, cx),
            A::SupportProject => self.open_support(),
            A::FindAction => self.open_popup(PopupKind::FindAction),
            A::RepeatLastAction => self.repeat_last_action(window, cx),
            A::RecentFiles => self.open_popup(PopupKind::RecentFiles),
            A::GotoLine if self.active.is_some() => self.open_goto_line(cx),
            A::InsertSequence => self.open_sequence(window, cx),
            A::CheckRegex => self.open_regex(window, cx),
            A::PasteJsonAsClasses => self.open_json_classes(window, cx),
            A::CreateEntity => self.create_entity(window, cx),
            A::ConvertSelection => self.open_convert(window, cx),
            A::ConvertDataFormat => self.open_convert_format(window, cx),
            A::ToggleProjectWindow => self.toggle_left(LeftTool::Project, window, cx),
            A::ToggleCommitWindow => {
                self.toggle_left(LeftTool::Commit, window, cx);
                if self.left == Some(LeftTool::Commit) {
                    window.focus(&self.commit_focus(cx));
                    self.refresh_git(cx);
                }
            }
            A::Commit
            | A::Push
            | A::UpdateProject
            | A::VcsQuickList
            | A::Branches
            | A::ShowDiff
            | A::RollbackChanges
            | A::Annotate
            | A::CopyGitHubLink
            | A::ResolveConflicts
            | A::StashChanges
            | A::UnstashChanges
            | A::ShelveChanges
            | A::UnshelveChanges
            | A::CreatePatch
            | A::ApplyPatch
            | A::ShowFileHistory
            | A::CompareWithBranch
            | A::Fetch => self.git_action(action, window, cx),
            A::ToggleStructureWindow => self.toggle_left(LeftTool::Structure, window, cx),
            A::ToggleBookmarksWindow => self.toggle_left(LeftTool::Bookmarks, window, cx),
            A::ToggleToursWindow => self.toggle_left(LeftTool::Tours, window, cx),
            A::RunAnything => self.open_run_anything(cx),
            A::ToggleTerminalWindow => self.toggle_bottom(BottomTool::Terminal, window, cx),
            A::ToggleRunWindow | A::Run | A::RunContext | A::Rerun | A::RepeatFailure | A::SelectRunConfiguration | A::EditRunConfigurations => {
                self.run_action(action, window, cx)
            }
            A::ShowCallGraph => self.show_call_graph(window, cx),
            A::SaveErrorSnapshot => self.take_error_snapshot(window, cx),
            A::FindLogSource => self.find_source_of_line(window, cx),
            A::ShareError => self.share_error(window, cx),
            A::CreateCrashTest => self.create_crash_test(window, cx),
            A::OpenRunServer => self.open_run_server(cx),
            A::AnalyzeStackTrace => self.analyze_stack_trace(window, cx),
            A::TestChanges => self.tests_for_changes(Default::default(), window, cx),
            A::RepeatTest => self.repeat_test(window, cx),
            A::SlowImports => self.slow_imports(window, cx),
            A::FindMemoryLeaks => self.memory_search(window, cx),
            A::SlowTests => self.slow_tests(window, cx),
            A::BuildExecutable => self.build_executable(window, cx),
            A::ReleaseVersion => self.release_version(window, cx),
            A::StartTogether => self.suggest_together(cx),
            A::TestPythons => self.test_pythons(window, cx),
            A::CompareSpeed => self.compare_speed(window, cx),
            A::RunWithForm => self.run_with_form(window, cx),
            A::FindUnusedCode => self.open_report(quality_ui::Report::Unused, window, cx),
            A::TypeCoverage => self.open_report(quality_ui::Report::Typed, window, cx),
            A::CodeComplexity => self.open_report(quality_ui::Report::Complexity, window, cx),
            A::HotSpots => self.open_report(quality_ui::Report::HotSpots, window, cx),
            A::ImportCycles => self.open_report(quality_ui::Report::Cycles, window, cx),
            A::CollectTypes => self.collect_types(window, cx),
            A::UpgradePython => self.open_report(quality_ui::Report::Upgrade, window, cx),
            A::CheckDeployment => self.open_report(quality_ui::Report::Deploy, window, cx),
            A::ToggleDebugWindow => self.toggle_bottom(BottomTool::Debug, window, cx),
            A::ToggleProblemsWindow => self.toggle_problems(window, cx),
            A::NextError | A::PreviousError => self.goto_problem(action == A::NextError, window, cx),
            A::ShowIntentionActions => self.show_intentions(window, cx),
            A::SurroundWith | A::InsertLiveTemplate => self.template_action(action, window, cx),
            A::Unwrap => self.unwrap_action(window, cx),
            A::Generate => self.generate_action(window, cx),
            A::OverrideMethods | A::ImplementMethods => self.override_methods(action == A::ImplementMethods, window, cx),
            A::ToggleGitWindow => {
                self.toggle_bottom(BottomTool::Git, window, cx);
                if self.bottom == Some(BottomTool::Git) {
                    if let Some(g) = self.git(cx) {
                        window.focus(&g.log_focus);
                    }
                    self.refresh_git_now(cx);
                }
            }
            A::TogglePythonConsole => self.toggle_python_console(window, cx),
            A::RunCell => self.run_cell(cx),
            A::ExecuteSelection => self.execute_selection(cx),
            A::ShowLineValue => self.show_line_value(window, cx),
            A::ShowChainSteps => self.show_chain_steps(window, cx),
            A::LiveResults => self.toggle_live(cx),
            A::TogglePythonPackages => self.toggle_python_packages(window, cx),
            A::ShowProjectDiagram => self.show_project_diagram(window, cx),
            A::SyncPythonEnvironment => match run::pyproj::detect(&self.root) {
                Some(m) => self.sync_env(m, cx),
                None => {
                    let msg = tr("The project uses neither uv nor Poetry: no uv.lock, poetry.lock, [tool.uv] or [tool.poetry]").to_string();
                    self.status = msg.clone();
                    self.show_toast(msg, false, cx);
                }
            },
            A::SetUpProject => self.open_project_setup(window, cx),
            A::CheckRequirements => self.open_requirements_check(window, cx),
            A::LocateDuplicates => self.locate_duplicates(window, cx),
            A::Inspections => self.open_inspections(window, cx),
            A::ToggleTodoWindow => self.toggle_todo_window(window, cx),
            A::TogglePullRequestsWindow => self.toggle_pull_requests(window, cx),
            A::ViewPullRequests => self.view_pull_requests(window, cx),
            A::ViewActions => self.show_hub(hub::HubTab::Actions, window, cx),
            A::ViewIssues => self.show_hub(hub::HubTab::Issues, window, cx),
            A::OpenTask => self.open_tasks(cx),
            A::CreateIssue => self.issue_from_code(window, cx),
            A::CreatePullRequest => self.create_pull_request(window, cx),
            A::ToggleEndpointsWindow => self.toggle_endpoints_window(window, cx),
            A::GotoRelated => self.goto_related(window, cx),
            A::GotoTest => self.goto_test(window, cx),
            A::CreateTest => self.create_test(window, cx),
            A::ToggleCoverageWindow => self.toggle_coverage_window(window, cx),
            A::RunWithCoverage => self.run_with_coverage(window, cx),
            A::Profile => self.profile_run(window, cx),
            A::ToggleProfilerWindow => self.toggle_profiler_window(window, cx),
            A::RefreshPythonPackages | A::InstallPythonPackage | A::UninstallPythonPackage => self.python_packages_action(action, window, cx),
            A::RerunPythonConsole | A::StopPythonConsole | A::ClearPythonConsole => self.python_console_action(action, window, cx),
            A::ToggleServicesWindow => self.toggle_services_window(window, cx),
            A::TogglePlotsWindow => self.toggle_plots(window, cx),
            A::ToggleDatabaseWindow
            | A::NewDataSource
            | A::DataSourceProperties
            | A::OpenQueryConsole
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
            | A::GenerateSampleData
            | A::ExecuteQuery => self.db_action(action, window, cx),
            A::ShowMigrations => self.show_migrations(window, cx),
            A::AlembicTask => self.migration_task(true, window, cx),
            A::ManageTask => self.migration_task(false, window, cx),
            A::Stop if self.db.running(cx).is_some() => {
                if let Some(c) = self.db.running(cx) {
                    c.start(|| ());
                }
                self.status = tr("Cancelling the running statement…").into();
            }
            A::Stop if self.stop_targets_debug(window, cx) => {
                self.debug_action(action, window, cx);
            }
            A::Stop => self.run_action(action, window, cx),
            A::Copy if self.focused_grid(window, cx).is_some() => {
                if let Some(g) = self.focused_grid(window, cx) {
                    g.update(cx, |g, cx| g.copy(cx));
                }
            }
            A::Find if self.active_table(cx).is_some() => {
                if let Some(v) = self.active_table(cx) {
                    window.focus(&v.read(cx).filter_field().read(cx).focus_handle(cx));
                }
            }
            A::Find if self.active_graph().is_some() => {
                if let Some(v) = self.active_graph() {
                    window.focus(&v.read(cx).search_field().read(cx).focus_handle(cx));
                }
            }
            A::ToggleCsvTable => self.toggle_csv_table(window, cx),
            A::MarkdownTableActions => self.table_actions(window, cx),
            A::ToggleTranslationsTable => self.toggle_translations(window, cx),
            A::ToggleDataTree => self.toggle_tree(window, cx),
            A::ToggleTemplatePreview => self.toggle_template_preview(window, cx),
            A::Print | A::ExportToHtml | A::ExportToPdf | A::ExportNotebookToHtml | A::ExportNotebookToMarkdown | A::ExportNotebookToPython => {
                self.export_action(action, window, cx)
            }
            A::Undo | A::Redo | A::Cut | A::Paste | A::CommentLine if self.active_table(cx).is_some() && self.focused_editor(window, cx).is_none() => {
                self.status = tr("The table is for viewing: Enter goes to the cell in the text").into();
            }
            A::ToggleFindWindow => self.toggle_find_window(window, cx),
            A::PasteFromHistory if self.focused_editor(window, cx).is_some() => self.open_popup(PopupKind::PasteHistory),
            A::ShowLocalHistory => self.show_local_history(cx),
            A::ShowTimeLine => self.open_history_slider(window, cx),
            A::PutLabel => self.start_put_label(),
            A::ShowThreads => self.show_threads(window, cx),
            A::SaveLayoutAsNew => self.ask_layout_name(),
            A::RestoreCurrentLayout => self.restore_current_layout(window, cx),
            A::NewScratchFile => self.start_new_scratch(cx),
            A::RecentLocations => self.recent_locations(cx),
            A::LastEditLocation => self.last_edit_location(window, cx),
            A::ToggleBreakpoint
            | A::PrintUntilEnd
            | A::ViewBreakpoints
            | A::Debug
            | A::DebugContext
            | A::Resume
            | A::StepOver
            | A::StepInto
            | A::StepOut
            | A::RunToCursor
            | A::StepIntoMyCode
            | A::ForceStepOver
            | A::ForceRunToCursor
            | A::EvaluateExpression
            | A::PauseProgram
            | A::RerunDebug
            | A::StopAllDebugSessions
            | A::AddToWatches
            | A::MuteBreakpoints
            | A::SmartStepInto
            | A::AttachToProcess
            | A::SetNextStatement => {
                self.debug_action(action, window, cx);
            }
            A::ToggleBookmark
            | A::ToggleBookmarkWithMnemonic
            | A::ShowBookmarks
            | A::EditBookmark
            | A::RestoreBookmark
            | A::ExportBookmarks
            | A::FileStructurePopup => {
                self.bookmark_action(action, window, cx);
            }
            A::NewTour | A::AddTourStep | A::TourNext | A::TourBack | A::EndTour => {
                self.tour_action(action, window, cx);
            }
            A::CloseOtherTabs
            | A::CloseAllTabs
            | A::CloseTabsToRight
            | A::CloseTabsToLeft
            | A::ReopenClosedTab
            | A::PinTab
            | A::SplitVertically
            | A::SplitHorizontally
            | A::Unsplit
            | A::MoveToOppositeGroup
            | A::NextSplitter => {
                self.tab_action(action, window, cx);
            }
            A::ReformatCode | A::OptimizeImports | A::CodeCleanup => self.format_action(action, window, cx),
            A::InspectCode => self.inspect_code(window, cx),
            A::VulnerableDependencies => {
                self.bottom = Some(BottomTool::Problems);
                self.set_problems_tab(problems_ui::ProblemsTab::Vulnerable, window, cx);
            }
            A::FindInFiles => self.open_find(false, window, cx),
            A::ReplaceInFiles => self.open_find(true, window, cx),
            A::SearchStructurally => self.open_structural(false, window, cx),
            A::ReplaceStructurally => self.open_structural(true, window, cx),
            A::HideAllToolWindows => {
                if self.left.is_some() || self.bottom.is_some() || self.db.open || self.plots.open {
                    self.left = None;
                    self.bottom = None;
                    self.db.open = false;
                    self.plots.open = false;
                } else {
                    self.left = Some(LeftTool::Project);
                }
                self.focus_editor(window, cx);
            }
            A::HideActiveToolWindow => {
                if self.terminal_focused(window, cx) || self.run_panel_focused(window, cx) {
                    self.bottom = None;
                } else if self.db.focus.is_focused(window) {
                    self.db.open = false;
                } else if self.plots.focus.is_focused(window) {
                    self.plots.open = false;
                } else if self.tree_focus.is_focused(window)
                    || self.commit_focused(window, cx)
                    || self.git(cx).is_some_and(|g| g.message.read(cx).focus_handle(cx).is_focused(window))
                {
                    self.left = None;
                } else {
                    self.bottom = None;
                }
                self.focus_editor(window, cx);
            }
            A::FocusEditor => self.focus_editor(window, cx),
            A::NewUntitled => self.new_untitled(window, cx),
            A::SaveAs => self.save_as(window, cx),
            A::OpenFolderAsProject => self.open_folder_as_project(cx),
            // Saving gives a file without a name one.
            A::SaveAll if self.active_note(cx).is_some() => self.save_as(window, cx),
            A::SaveAll => {
                self.save_all(cx);
                self.save_big(cx);
                if self.status.is_empty() {
                    self.status = tr("All files are up to date").into();
                }
            }
            A::CloseTab => {
                if let Some(i) = self.active {
                    self.close_tab(i, window, cx);
                }
            }
            A::NextTab | A::PreviousTab => {
                if let Some(i) = self.active {
                    let n = self.tabs.len();
                    self.save_all(cx);
                    self.active = Some(if action == A::NextTab { (i + 1) % n } else { (i + n - 1) % n });
                    self.focus_editor(window, cx);
                }
            }
            A::SelectIn => {
                if let Some(p) = self.active_path(cx).map(Path::to_path_buf) {
                    self.left = Some(LeftTool::Project);
                    if let Some(id) = self.tree.reveal(&p) {
                        self.tree_selected = Some(id);
                        if let Some(ix) = self.tree.rows().iter().position(|r| r.id == id) {
                            self.tree_scroll.scroll_to_item(ix, gpui::ScrollStrategy::Center);
                        }
                    }
                    window.focus(&self.tree_focus);
                }
            }
            A::ToggleSoftWrap => {
                if let Some(ed) = self.active_editor().cloned() {
                    ed.update(cx, |e, cx| {
                        e.toggle_soft_wrap();
                        cx.notify();
                    });
                }
            }
            A::Settings
            | A::IncreaseFontSize
            | A::DecreaseFontSize
            | A::ResetFontSize
            | A::QuickSwitchTheme
            | A::ZoomInIde
            | A::ZoomOutIde
            | A::ResetIdeZoom => {
                self.settings_action(action, window, cx);
            }
            // Enter / F4 in the Project view are bound to this action, so the resolver takes
            // them before `tree_key` sees the key.
            A::MemoryUse => self.toggle_memory_list(window, cx),
            A::OpenSelected if self.tree_focus.is_focused(window) => {
                self.tree_key("enter", window, cx);
            }
            A::NewElement => self.new_element_menu(window, cx),
            A::ToggleDistractionFreeMode => self.toggle_zen(zen_ui::Mode::DistractionFree, window, cx),
            A::ToggleZenMode => self.toggle_zen(zen_ui::Mode::Zen, window, cx),
            A::TogglePresentationMode => self.toggle_zen(zen_ui::Mode::Presentation, window, cx),
            A::ToggleShownShortcuts => self.toggle_shown_shortcuts(cx),
            A::MyProductivity => self.open_my_day(window, cx),
            A::ThemeFromPicture => self.open_picture_theme(None, window, cx),
            A::ExportSettings => self.export_settings(cx),
            A::UndoReplaceInFiles => self.undo_replace_in_files(cx),
            A::FileEncoding => self.open_encoding(window, cx),
            A::ImportSettings => self.import_settings(cx),
            A::CopyCodeAsPicture => self.open_picture(window, cx),
            A::CleanScreenshot => self.open_clean_shot(window, cx),
            A::PowerSaveMode => self.toggle_power_saving(cx),
            A::CopyPath => self.copy_current_path(window, cx),
            A::ReloadFromDisk => self.reload_all_from_disk(window, cx),
            A::ProjectStructure => {
                self.open_settings_page("project.structure", window);
            }
            A::ToggleVimMode => self.toggle_vim_mode(window),
            A::ToggleFocusMode => self.toggle_focus_mode(window),
            A::PinFragment => self.pin_fragment(window, cx),
            A::ExplainCode => self.explain_code(window, cx),
            A::ToggleTestFailures => self.toggle_setting(action, |s| &mut s.test_failures, window),
            A::ToggleDocCommands => self.toggle_setting(action, |s| &mut s.doc_commands, window),
            A::ToggleExplainErrors => self.toggle_setting(action, |s| &mut s.explain_errors, window),
            A::ToggleServerLinks => self.toggle_setting(action, |s| &mut s.server_links, window),
            A::ToggleSoundWhenDone => self.toggle_setting(action, |s| &mut s.sound_when_done, window),
            A::Undo if self.undo_replace_here(window, cx) || self.undo_refactor(window, cx) => {}
            _ => {
                // Edit › Lines means the file in its Find field too: the query for Keep / Delete
                // Lines Matching Find is typed there.
                let searched = self.active_editor().filter(|e| crate::editor::lines::line_op(action).is_some() && e.read(cx).find_field_focused(window, cx).is_some());
                let target = searched.cloned().or_else(|| self.focused_editor(window, cx)).or_else(|| {
                    matches!(action, A::Undo | A::Redo | A::Copy | A::Paste | A::SelectAll | A::CommentLine | A::ShowWhitespaces)
                        .then(|| self.active_editor().cloned())
                        .flatten()
                });
                let handled = match target {
                    Some(ed) => {
                        let done = ed.update(cx, |e, cx| e.perform(action, window, cx));
                        if action == A::Paste {
                            self.offer_json(&ed, cx);
                        }
                        done
                    }
                    None => false,
                };
                if !handled {
                    let sc = self.resolver.keymap().shortcut_label(action).map(|s| format!(" ({s})")).unwrap_or_default();
                    self.status = trf("{action}{shortcut} — not implemented yet", &[("action", tr(action.info().title)), ("shortcut", &sc)]);
                }
            }
        }
        cx.notify();
    }

    // --- Project tree ----------------------------------------------------------

    fn tree_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let rows: Vec<_> = self.tree.rows().to_vec();
        let cur = self.tree_selected.and_then(|id| rows.iter().position(|r| r.id == id)).unwrap_or(0);
        let id = rows.get(cur).map(|r| r.id).unwrap_or(0);
        match key {
            "up" => self.tree_selected = rows.get(cur.saturating_sub(1)).map(|r| r.id),
            "down" => self.tree_selected = rows.get((cur + 1).min(rows.len().saturating_sub(1))).map(|r| r.id),
            "right" => {
                if self.tree.nodes[id].is_dir {
                    if self.tree.nodes[id].expanded {
                        self.tree_selected = rows.get(cur + 1).map(|r| r.id).or(Some(id));
                    } else {
                        self.tree.expand(id);
                    }
                }
            }
            "left" => {
                if self.tree.nodes[id].is_dir && self.tree.nodes[id].expanded {
                    self.tree.collapse(id);
                } else if let Some(p) = self.tree.nodes[id].parent {
                    self.tree_selected = Some(p);
                }
            }
            "enter" | "f4" => {
                if self.tree.nodes[id].is_dir {
                    self.tree.toggle(id);
                } else {
                    let p = self.tree.nodes[id].path.clone();
                    self.open_file(&p, window, cx);
                }
            }
            _ => return false,
        }
        if let Some(sel) = self.tree_selected {
            if let Some(ix) = self.tree.rows().iter().position(|r| r.id == sel) {
                self.tree_scroll.scroll_to_item(ix, gpui::ScrollStrategy::Top);
            }
        }
        cx.notify();
        true
    }

    /// A press on a tree row: select at once; a double press opens or toggles; a press on the
    /// chevron toggles.
    fn tree_press(&mut self, id: NodeId, clicks: usize, chevron: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.tree_selected = Some(id);
        window.focus(&self.tree_focus);
        let double = clicks >= 2;
        if self.tree.nodes[id].is_dir {
            if double || chevron {
                self.tree.toggle(id);
            }
        } else if double {
            let p = self.tree.nodes[id].path.clone();
            self.open_file(&p, window, cx);
        }
        cx.notify();
    }

    // --- Popups ----------------------------------------------------------------

    fn open_popup(&mut self, kind: PopupKind) {
        // In an open Search Everywhere another tab's shortcut switches to that tab; the same
        // shortcut again goes to the next tab.
        if let (Some(p), PopupKind::SearchEverywhere(want)) = (&mut self.popup, kind) {
            if let PopupKind::SearchEverywhere(t) = p.kind {
                p.kind = PopupKind::SearchEverywhere(if want == t { t.next() } else { want });
                p.selected = 0;
                self.refresh_popup();
                return;
            }
        }
        self.popup = Some(Popup { kind, query: String::new(), selected: 0, items: Vec::new() });
        self.refresh_popup();
    }

    /// Clicking a Search Everywhere tab or pressing Tab in it.
    fn set_se_tab(&mut self, tab: SeTab) {
        if let Some(p) = self.popup.as_mut() {
            p.kind = PopupKind::SearchEverywhere(tab);
            p.selected = 0;
            self.refresh_popup();
        }
    }

    /// The settings with `q` in their name: each opens its page.
    fn setting_items(&self, q: &str, limit: usize) -> Vec<PopupItem> {
        let q = q.to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let found = settings_ui::all_rows().filter(|(r, _)| r.label.to_lowercase().contains(&q) || tr(r.label).to_lowercase().contains(&q)).take(limit);
        let item = |(r, page): (&'static settings_ui::Row, String)| PopupItem {
            label: tr(r.label).into(),
            detail: trf("Settings › {page}", &[("page", &page)]),
            hint: String::new(),
            target: Target::Setting(r.id),
        };
        found.map(item).collect()
    }

    fn action_items(&self, q: &str, limit: usize) -> Vec<PopupItem> {
        let ql = q.to_lowercase();
        let mut scored: Vec<(i32, Action)> = ALL_ACTIONS
            .iter()
            .filter_map(|&a| {
                if ql.is_empty() {
                    return Some((0, a));
                }
                // The title in the interface language, or the English one: both find it.
                let english = self.action_title(a);
                let shown = i18n::tr(english).to_lowercase();
                let english = english.to_lowercase();
                action_score(&shown, &ql).max(action_score(&english, &ql)).map(|s| (s, a))
            })
            .collect();
        scored.sort_by_key(|s| std::cmp::Reverse((s.0, self.recent_actions.rank(s.1))));
        let km = self.resolver.keymap();
        // An action and the tool window of the same name ("Run") are one row; the second's
        // shortcut joins the first's.
        let mut out: Vec<PopupItem> = Vec::new();
        for (_, a) in scored {
            let info = a.info();
            let title = i18n::tr(self.action_title(a));
            // Without a query the list begins with the last actions, marked as such.
            let recent = ql.is_empty() && self.recent_actions.rank(a) > 0;
            let group = if recent { trf("Recent · {group}", &[("group", tr(info.group))]) } else { tr(info.group).to_string() };
            let group = group.as_str();
            let hint = km.shortcut_label(a).unwrap_or_default();
            if let Some(same) = out.iter_mut().find(|i| i.label == title) {
                if !hint.is_empty() && !same.hint.contains(&hint) {
                    same.hint = if same.hint.is_empty() { hint } else { format!("{}  {hint}", same.hint) };
                }
                if !same.detail.contains(group) {
                    same.detail = format!("{} · {group}", same.detail);
                }
                continue;
            }
            if out.len() == limit {
                break;
            }
            out.push(PopupItem { label: title.to_string(), detail: group.to_string(), hint, target: Target::Action(a) });
        }
        out
    }

    fn file_items(&self, q: &str, limit: usize) -> Vec<PopupItem> {
        let Some(files) = &self.files else { return Vec::new() };
        if q.is_empty() {
            return self.recent.iter().take(limit).map(|p| self.file_item(p)).collect();
        }
        files.search_narrowing(q, limit).into_iter().map(|(i, _)| self.file_item(&files.abs(i))).collect()
    }

    fn file_item(&self, p: &Path) -> PopupItem {
        let rel = p.strip_prefix(&self.root).unwrap_or(p);
        let dir = rel.parent().map(|d| d.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        PopupItem {
            label: p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            detail: dir,
            hint: String::new(),
            target: Target::File(p.to_path_buf()),
        }
    }

    fn refresh_popup(&mut self) {
        let Some(p) = &self.popup else { return };
        let q = p.query.clone();
        let kind = p.kind;
        let items = match kind {
            PopupKind::SearchEverywhere(SeTab::All) => {
                // A URL path (`/items`) finds the routes first.
                let mut v = self.endpoint_items(&q, 10);
                let (symbols_first, symbols) = self.symbol_items_all(&q, 5, 8);
                v.extend(symbols_first);
                v.extend(self.file_items(&q, 30));
                if !q.is_empty() {
                    v.extend(symbols);
                    v.extend(self.action_items(&q, 8));
                }
                v
            }
            PopupKind::SearchEverywhere(SeTab::Classes) => self.symbol_items(&q, true, 50),
            PopupKind::SearchEverywhere(SeTab::Symbols) => {
                let mut v = self.endpoint_items(&q, 20);
                v.extend(self.symbol_items(&q, false, 50));
                v
            }
            PopupKind::SearchEverywhere(SeTab::Files) => self.file_items(&q, 50),
            PopupKind::Projects => self.project_items(&q),
            PopupKind::OpenWhere => self.open_where_items(&q),
            PopupKind::FileName | PopupKind::FileDelete => self.file_op_items(&q),
            PopupKind::Import => self.import_items(),
            PopupKind::Support => Self::support_items(),
            PopupKind::FileStructure | PopupKind::Bookmarks | PopupKind::LocalHistory | PopupKind::Tasks => self.structure_items(&q),
            PopupKind::BookmarkMnemonic => self.mnemonic_items(&q),
            PopupKind::PasteHistory => clip_items(&q),
            PopupKind::BreakpointCondition => self.condition_items(&q),
            PopupKind::SearchEverywhere(SeTab::Actions) | PopupKind::FindAction => {
                let mut v = self.action_items(&q, 50);
                v.extend(self.setting_items(&q, 20));
                v
            }
            PopupKind::RecentFiles => {
                let ql = q.to_lowercase();
                self.recent
                    .iter()
                    .skip(if q.is_empty() && self.recent.len() > 1 { 1 } else { 0 }) // Ctrl+E then Enter = previous file
                    .filter(|p| p.to_string_lossy().to_lowercase().contains(&ql))
                    .map(|p| self.file_item(p))
                    .collect()
            }
            // A path in JSON, XML, YAML and TOML.
            PopupKind::GotoLine if !self.path_items(&q).is_empty() => self.path_items(&q),
            PopupKind::GotoLine => {
                // `line`, `line:column` or `:column`.
                let mut parts = q.splitn(2, ':').map(|s| s.trim().parse::<usize>().ok());
                let (line, col) = (parts.next().flatten(), parts.next().flatten());
                match (line, col) {
                    (l, Some(c)) => {
                        let label = match l {
                            Some(l) => trf("Go to line {line}, column {column}", &[("line", &l.to_string()), ("column", &c.to_string())]),
                            None => trf("Go to column {column}", &[("column", &c.to_string())]),
                        };
                        vec![PopupItem {
                            label,
                            detail: String::new(),
                            hint: String::new(),
                            target: Target::LineCol(l.map(|l| l.saturating_sub(1)), c.saturating_sub(1)),
                        }]
                    }
                    (Some(l), None) => vec![PopupItem {
                        label: trf("Go to line {line}", &[("line", &l.to_string())]),
                        detail: String::new(),
                        hint: String::new(),
                        target: Target::Line(l.saturating_sub(1)),
                    }],
                    _ => Vec::new(),
                }
            }
            k @ (PopupKind::VcsOperations | PopupKind::Confirm) => self.git_popup_items(k, &q, None),
            // Rows read from the VCS model: `refresh_popup_in` builds them.
            PopupKind::Branches | PopupKind::NewBranch | PopupKind::BackgroundTasks => return,
            k @ (PopupKind::RunConfigs(_) | PopupKind::Interpreters) => self.run_popup_items(k, &q),
            PopupKind::AddInterpreter => self.add_interpreter_items(&q),
            PopupKind::SshHosts => self.ssh_host_items(&q),
            PopupKind::DockerConnections => self.docker_connection_items(&q),
            PopupKind::DockerContainers => self.docker_container_items(&q),
            // They need the app: `refresh_popup_in`.
            PopupKind::RequestUser(_) => return,
            PopupKind::Keymap => self.keymap_items(&q),
            PopupKind::KeymapAction(a) => self.keymap_action_items(a),
            PopupKind::SshPythons => self.ssh_python_items(&q),
            PopupKind::RunAnything => self.run_anything_items(&q),
            PopupKind::Intentions => self.intention_items(&q),
            PopupKind::Rename => self.rename_items(&q),
            PopupKind::Signature => self.signature_items(&q),
            PopupKind::MoveTo => self.move_items(&q),
            PopupKind::CreatePatch => self.create_patch_items(&q),
            PopupKind::ApplyPatch => self.apply_patch_items(&q),
            k @ (PopupKind::PullUp | PopupKind::PushDown | PopupKind::ExtractSuperclass | PopupKind::CopyClass) => self.class_items(k, &q),
            PopupKind::FolderCrumb => self.folder_items(&q),
            PopupKind::PutLabel => self.put_label_items(&q),
            PopupKind::LayoutName => self.layout_name_items(&q),
            PopupKind::NewScratch | PopupKind::RecentLocations => self.structure_items(&q),
            PopupKind::StatusHistory => self.status_history_items(&q),
            PopupKind::TabList => self.structure_items(&q),
            PopupKind::CompareWith => self.compare_with_items(&q),
        };
        let p = self.popup.as_mut().unwrap();
        p.items = items;
        p.selected = p.selected.min(p.items.len().saturating_sub(1));
    }

    pub(super) fn popup_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let Some(p) = self.popup.as_mut() else { return };
        // VCS Operations: 1–9 run the numbered row.
        let plain = !k.modifiers.control && !k.modifiers.alt && !k.modifiers.shift && !k.modifiers.platform;
        if p.kind == PopupKind::VcsOperations && p.query.is_empty() && plain {
            if let Some(n) = k.key.parse::<usize>().ok().filter(|n| (1..=9).contains(n) && *n <= p.items.len()) {
                p.selected = n - 1;
                let enter = KeyDownEvent { keystroke: gpui::Keystroke::parse("enter").unwrap(), is_held: false };
                return self.popup_key(&enter, window, cx);
            }
        }
        match k.key.as_str() {
            "escape" => {
                self.popup = None;
                self.focus_after_popup(window, cx);
            }
            "up" => {
                p.selected = p.selected.saturating_sub(1);
                self.popup_scroll.scroll_to_item(p.selected, gpui::ScrollStrategy::Top);
            }
            "down" => {
                p.selected = (p.selected + 1).min(p.items.len().saturating_sub(1));
                self.popup_scroll.scroll_to_item(p.selected, gpui::ScrollStrategy::Top);
            }
            // Branches popup: → shows the actions of the selected branch.
            "right" if p.kind == PopupKind::Branches => {
                if let Some(Target::Branch(b)) = p.items.get(p.selected).map(|i| i.target.clone()) {
                    self.open_branch_actions(&b, cx);
                }
            }
            "right" | "left" if p.kind == PopupKind::FolderCrumb => {
                let right = k.key == "right";
                self.folder_crumb_step(right);
                cx.notify();
            }
            "tab" => {
                if let PopupKind::SearchEverywhere(t) = p.kind {
                    self.set_se_tab(t.next());
                }
            }
            "enter" => {
                let target = p.items.get(p.selected).map(|i| i.target.clone());
                if let (true, Some(Target::History(path, at))) = (k.modifiers.control, target.clone()) {
                    self.popup = None;
                    self.history_revert(path, at, window, cx);
                    cx.notify();
                    return;
                }
                if let Some(Target::Dir(_)) = target {
                    self.folder_crumb_step(true);
                    cx.notify();
                    return;
                }
                if let Some(Target::Note | Target::Heading) = target {
                    return;
                }
                self.popup = None;
                match target {
                    Some(Target::File(path)) => self.open_file(&path, window, cx),
                    Some(Target::CompareWith(path)) => self.compare_pick(path, window, cx),
                    Some(Target::Action(a)) => {
                        self.focus_editor(window, cx);
                        self.dispatch(a, window, cx);
                    }
                    Some(Target::Setting(id)) => self.settings_show_row(id, window, cx),
                    Some(Target::DataPath(steps)) => self.go_to_data_path(&steps, window, cx),
                    Some(Target::LineCol(l, c)) if self.big_go_to(l, c, cx) => self.focus_editor(window, cx),
                    Some(Target::Line(l)) if self.big_go_to(Some(l), 0, cx) => self.focus_editor(window, cx),
                    Some(Target::LineCol(l, c)) => {
                        let here = self.active_editor().and_then(|e| {
                            let e = e.read(cx);
                            Some((e.path.clone()?, e.caret_line_col().0))
                        });
                        if let Some((path, cur)) = here {
                            self.navigate_to(lsp_ui::NavPos { path, line: l.unwrap_or(cur), col: c }, window, cx);
                        }
                        self.focus_editor(window, cx);
                    }
                    Some(Target::Line(l)) => {
                        if let Some(ed) = self.active_editor().cloned() {
                            ed.update(cx, |e, cx| e.go_to_line(l, cx));
                        }
                        self.focus_editor(window, cx);
                    }
                    Some(Target::Branch(b)) => {
                        self.focus_editor(window, cx);
                        self.checkout(b, cx);
                    }
                    Some(Target::NewBranch) => {
                        self.open_popup(PopupKind::NewBranch);
                        self.refresh_popup_in(cx);
                    }
                    Some(Target::Confirm(p)) => {
                        self.focus_editor(window, cx);
                        self.run_pending(p, cx);
                    }
                    Some(Target::Cancel) => self.focus_after_popup(window, cx),
                    Some(Target::Note | Target::Heading) => {}
                    Some(Target::StopAndRerun(c)) => self.stop_and_rerun(*c, window, cx),
                    Some(Target::RepeatRequest { row, id, debug }) => {
                        self.focus_after_popup(window, cx);
                        self.repeat_confirmed(row, id, debug, cx);
                    }
                    Some(Target::RequestUser(row, user)) => {
                        self.focus_after_popup(window, cx);
                        self.set_request_user(row, user, cx);
                    }
                    Some(Target::FindRequestUser(row, like)) => self.find_request_user(row, like, cx),
                    Some(Target::StopPortHolder(p, port)) => {
                        self.focus_after_popup(window, cx);
                        self.stop_port_holder(p, port, window, cx);
                    }
                    Some(Target::Extract(a, d)) => {
                        self.focus_after_popup(window, cx);
                        self.extract_archive(a, d, cx);
                    }
                    Some(Target::OpenInSystem(p)) => {
                        self.focus_after_popup(window, cx);
                        self.open_in_system_app(&p, cx);
                    }
                    Some(t @ (Target::RunConfig(..) | Target::EditRunConfigs | Target::SaveRunConfig(_) | Target::Interpreter(_))) => {
                        self.run_popup_pick(t, window, cx)
                    }
                    Some(Target::AddInterpreter) => {
                        self.open_env_popup(PopupKind::AddInterpreter, cx);
                        cx.notify();
                    }
                    Some(Target::AddSsh) => {
                        self.open_popup(PopupKind::SshHosts);
                        cx.notify();
                    }
                    Some(Target::SshHost(h)) => self.ssh_pick_host(h, window, cx),
                    Some(Target::AddDocker) => self.docker_interpreter_start(cx),
                    Some(Target::DockerPython(h)) => self.ssh_pick_host(h, window, cx),
                    Some(Target::DockerUp(i, via, rebuild)) => self.docker_up(i, via, rebuild, window, cx),
                    Some(Target::DockerConnect(spec)) => self.docker_add_connection(spec, window, cx),
                    Some(Target::SshPython(h, p, v)) => self.ssh_pick_python(h, p, v, window, cx),
                    Some(Target::SshUse(uri)) => self.ssh_use(uri, window, cx),
                    Some(
                        t @ (Target::KeymapPick(_)
                        | Target::KeymapAdd(_)
                        | Target::KeymapRemove(..)
                        | Target::KeymapReset(_)
                        | Target::KeymapResetAll
                        | Target::KeymapImport),
                    ) => self.keymap_pick(t, window, cx),
                    Some(Target::RunAnything(line)) => {
                        self.popup = None;
                        self.run_anything(line, window, cx);
                    }
                    Some(Target::CreateVenv(base)) => {
                        self.popup = None;
                        self.create_venv(base, cx);
                        self.focus_editor(window, cx);
                    }
                    Some(Target::SetupStep(step)) => {
                        self.popup = None;
                        self.run_setup_step(*step, window, cx);
                    }
                    Some(Target::SyncEnv(m)) => {
                        self.popup = None;
                        self.sync_env(m, cx);
                        self.focus_editor(window, cx);
                    }
                    Some(Target::Intention(i)) => self.apply_intent(*i, window, cx),
                    Some(Target::Rename(n)) => self.apply_rename(n, window, cx),
                    Some(Target::Project(c)) => {
                        self.focus_editor(window, cx);
                        self.project_cmd(c, window, cx);
                    }
                    Some(Target::Symbol(path, line, col, _)) => self.open_symbol(path, line, col, window, cx),
                    Some(Target::FileDo(t)) => self.run_file_op(t, window, cx),
                    Some(Target::Import(replace)) => self.run_import(replace, window, cx),
                    Some(Target::ReadCode(copy)) => self.run_data_code(copy, window, cx),
                    Some(Target::Url(url)) => {
                        let _ = crate::links::open_url(cx, url);
                    }
                    Some(Target::Bookmark(id)) => self.open_bookmark(id, window, cx),
                    Some(Target::WorkTask(t)) => self.pick_task(t, window, cx),
                    Some(Target::Mnemonic(c)) => self.pick_mnemonic(c, window, cx),
                    Some(Target::History(path, at)) => self.history_diff(path, at, window, cx),
                    Some(Target::PutLabel(name)) => {
                        self.put_label(name, cx);
                        self.focus_editor(window, cx);
                    }
                    Some(Target::LayoutName(name)) => {
                        self.focus_editor(window, cx);
                        self.layout_named(&name, window, cx);
                    }
                    Some(Target::NewScratch(ext)) => self.create_scratch(ext, window, cx),
                    Some(Target::Place(path, line, col)) => {
                        self.navigate_to(lsp_ui::NavPos { path, line, col }, window, cx);
                        self.focus_editor(window, cx);
                    }
                    Some(t @ (Target::BpCondition(_) | Target::BpLog(_) | Target::BpPrint(_) | Target::BpRemove)) => self.pick_condition(t, window, cx),
                    Some(Target::Clip(i)) => {
                        self.focus_editor(window, cx);
                        if let (Some(t), Some(ed)) = (crate::editor::clipboard_history().get(i).cloned(), self.active_editor().cloned()) {
                            ed.update(cx, |e, cx| e.paste_text(&t, cx));
                        }
                    }
                    Some(Target::Tab(i)) => {
                        if i < self.tabs.len() {
                            self.save_all(cx);
                            self.active = Some(i);
                        }
                        self.focus_editor(window, cx);
                    }
                    Some(Target::Dir(_) | Target::Task) | None => self.focus_editor(window, cx),
                }
            }
            "backspace" if p.kind.is_choice() => {}
            "backspace" => {
                if k.modifiers.control {
                    p.query.clear();
                } else {
                    p.query.pop();
                }
                p.selected = 0;
                self.refresh_popup_in(cx);
            }
            _ if p.kind.is_choice() => {}
            _ => {
                if !(k.modifiers.control || k.modifiers.alt || k.modifiers.platform) {
                    if let Some(ch) = crate::keys::typed_text(k) {
                        if !ch.chars().any(|c| c.is_control()) {
                            p.query.push_str(ch);
                            p.selected = 0;
                            self.refresh_popup_in(cx);
                        }
                    }
                } else if k.modifiers.control && !k.modifiers.alt && k.key == "v" {
                    // Paste: the clipboard's first line (a path copied from Explorer, a name).
                    if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        let line = t.lines().next().unwrap_or_default().trim().trim_matches('"');
                        p.query.push_str(line);
                        p.selected = 0;
                        self.refresh_popup_in(cx);
                    }
                } else if k.modifiers.control && k.key == "e" && p.kind == PopupKind::RecentFiles {
                    p.selected = (p.selected + 1).min(p.items.len().saturating_sub(1));
                } else {
                    // Re-pressing the opening shortcut (e.g. Ctrl+Shift+N) cycles tabs.
                    let stroke = keys::convert(k);
                    if let Resolution::Action(a) = self.resolver.key_down(stroke, &[]) {
                        if matches!(a, Action::GotoFile | Action::GotoClass | Action::GotoSymbol | Action::SearchEverywhere) {
                            self.dispatch(a, window, cx);
                        }
                    }
                }
            }
        }
        cx.notify();
    }

    // --- Rendering -------------------------------------------------------------

    /// Hides the tool window on one side and gives the editor the focus.
    fn hide_tool_window(&mut self, side: ToolSide, window: &mut Window, cx: &mut Context<Self>) {
        match side {
            ToolSide::Left => self.left = None,
            ToolSide::Bottom => self.bottom = None,
            ToolSide::Right => {
                self.db.open = false;
                self.plots.open = false;
            }
        }
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// A narrow column on a tool window's edge with its "Hide" button (—), as in a
    /// tool window header.
    fn hide_column(&self, side: ToolSide, cx: &mut Context<Self>) -> impl IntoElement {
        let id = match side {
            ToolSide::Left => "hide-left",
            ToolSide::Bottom => "hide-bottom",
            ToolSide::Right => "hide-right",
        };
        let top = (crate::ui_kit::header_h() - 24. * crate::theme::ui_scale()) / 2.;
        div().w(ui_px(30.)).h_full().flex_shrink_0().flex().flex_col().items_center().pt(px(top)).child(
            crate::ui_kit::header_action(id)
                .tooltip(|_, cx| cx.new(|_| Tip(format!("{}  Shift+Esc", tr("Hide")).into())).into())
                .child(crate::icons::ui_icon("minus", 14., Theme::text_muted()))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| this.hide_tool_window(side, window, cx))),
        )
    }

    /// The top bar. On Windows it is also the title bar: its empty space drags the window
    /// (a double click maximizes, Snap works) and it ends with the caption buttons.
    fn render_toolbar(&self, maximized: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let caption = cfg!(windows);
        // A toolbar widget: text plus a small dimmed chevron, vertically centered.
        let chip = |id: &'static str, lead: Option<&'static str>, text: String| {
            div()
                .id(id)
                .h(ui_px(28.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(5.))
                .hover(|s| s.bg(Theme::hover_row()))
                .active(|s| s.bg(Theme::press()))
                .cursor_pointer()
                .when_some(lead, |d, n| d.child(crate::icons::ui_icon(n, 14., Theme::text_muted())))
                .child(text)
                .child(crate::icons::ui_icon("chevron-down", 12., Theme::text_muted()))
        };
        // `occlude` for the same reason as the caption buttons: dragging and double-click to
        // maximize are Windows' own handling of the press.
        let drag = || div().h_full().when(caption, |d| d.occlude().window_control_area(gpui::WindowControlArea::Drag));
        // Long project, branch and configuration names are cut with "…", so on a laptop
        // screen they never push Run, Debug and the window buttons off the title bar.
        let size = 13. * crate::theme::ui_scale();
        let (project, branch, config) = (
            fit_text(cx, &self.project_name(), size, 180.),
            fit_text(cx, &self.branch_label(cx), size, 180.),
            fit_text(cx, &self.run_widget_label(), size, 200.),
        );
        div()
            .h(ui_px(40.))
            .flex()
            .items_center()
            .pl(px(10.))
            .pr(px(if caption { 0. } else { 10. }))
            .gap(px(6.))
            .bg(if crate::theme::floating() { Theme::frame() } else { Theme::panel() })
            .when(!crate::theme::floating(), |d| d.border_b_1().border_color(Theme::border()))
            .text_size(ui_px(13.))
            .text_color(Theme::text())
            // The main menu.
            .child(
                div()
                    .id("tb-main-menu")
                    .w(px(28.))
                    .h(ui_px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .hover(|s| s.bg(Theme::hover_row()))
                    .active(|s| s.bg(Theme::press()))
                    .tooltip(|_, cx| cx.new(|_| Tip(tr("Main Menu").into())).into())
                    .child(crate::icons::ui_icon("menu", 16., Theme::text_muted()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, w, cx| {
                            cx.stop_propagation();
                            this.dispatch_clicked(Action::MainMenu, w, cx);
                        }),
                    ),
            )
            .when(self.light, |d| d.children(self.light_button(cx)))
            .when(!self.light, |d| d.child(self.title_badge().id("tb-badge").on_mouse_down(MouseButton::Right, cx.listener(Self::title_badge_menu)))
            .child(chip("tb-project", None, project).on_mouse_down(MouseButton::Right, cx.listener(Self::title_badge_menu)).on_click(cx.listener(
                |this, _, _, cx| {
                    this.open_popup(PopupKind::Projects);
                    cx.notify();
                },
            )))
            .child(chip("tb-branch", Some("git-branch"), branch).on_click(cx.listener(|this, _, w, cx| this.dispatch_clicked(Action::Branches, w, cx))))
            .children(self.branch_mark(cx)))
            .child(drag().flex_1())
            .when(!self.light, |d| d
            .child(chip("tb-config", None, config).on_click(cx.listener(|this, _, _, cx| {
                this.reload_runs(cx);
                this.open_popup(PopupKind::RunConfigs(false));
                cx.notify();
            })))
            .child(title_button("tb-run", "play", Theme::run_icon(), "Run").on_click(cx.listener(|this, _, w, cx| this.dispatch_clicked(Action::Run, w, cx))))
            .child(title_button("tb-debug", "bug", Theme::run_icon(), "Debug").on_click(cx.listener(|this, _, w, cx| this.dispatch_clicked(Action::Debug, w, cx))))
            .child(
                title_button("tb-search", "search", Theme::text_muted(), "Search Everywhere  Double Shift")
                    .on_click(cx.listener(|this, _, w, cx| this.dispatch_clicked(Action::SearchEverywhere, w, cx))),
            )
)
            .children(self.render_update_pill(cx).map(|p| div().pl(px(6.)).child(p)))
            .when(caption, |d| d.child(drag().w(px(10.))).child(caption_buttons(maximized)))
    }

    fn panel_header(title: &str) -> impl IntoElement {
        crate::ui_kit::tool_header().child(crate::ui_kit::tool_title(tr(title).to_string()))
    }

    fn render_project(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let n = self.tree.rows().len();
        div()
            .id("project-panel")
            .key_context("ProjectView")
            .track_focus(&self.tree_focus)
            .flex()
            .flex_col()
            .size_full()
            .child(Self::panel_header("Project"))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        uniform_list(
                            "project-tree",
                            n,
                            cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                                let focused = this.tree_focus.is_focused(window);
                                let rows: Vec<_> = this.tree.rows()[range].to_vec();
                                rows.into_iter()
                                    .map(|r| {
                                        let node = &this.tree.nodes[r.id];
                                        let selected = this.tree_row_selected(r.id);
                                        let chevron = crate::icons::tree_arrow(node.is_dir, node.expanded, Theme::text_muted());
                                        let (icon, icon_color) = match this.tree.mark(r.id) {
                                            Some(project::Mark::Sources) => ("ft:dir-src", Theme::text_muted()),
                                            Some(project::Mark::Tests) => ("ft:dir-test", Theme::text_muted()),
                                            Some(project::Mark::Excluded) => ("ft:dir-ex", Theme::text_muted()),
                                            None => file_icon(&node.name, node.is_dir),
                                        };
                                        let open = this.active_path(cx) == Some(node.path.as_path());
                                        let vcs = if node.is_dir { None } else { this.file_status(&node.path, cx).map(git_ui::status_color) };
                                        let name_color = if node.excluded {
                                            Theme::excluded()
                                        } else if let Some(c) = vcs {
                                            c
                                        } else if open {
                                            Theme::modified()
                                        } else {
                                            Theme::text()
                                        };
                                        let id = r.id;
                                        let drop_dir = if node.is_dir { Some(node.path.clone()) } else { node.path.parent().map(PathBuf::from) };
                                        // The root shows where the project lives, shortened; the full
                                        // path is in the tooltip.
                                        let place = (r.id == 0).then(|| (short_dir(node.path.parent().unwrap_or(&node.path)), node.path.display().to_string()));
                                        div()
                                            .id(("row", r.id))
                                            .h(ui_px(24.))
                                            .flex()
                                            .items_center()
                                            .pl(px(8. + r.depth as f32 * 16.))
                                            .gap(px(4.))
                                            .text_size(ui_px(13.))
                                            .w_full()
                                            .when(selected, |d| d.bg(if focused { Theme::selection_row() } else { Theme::hover_row() }))
                                            .when(!selected, |d| d.hover(|s| s.bg(Theme::hover_row())))
                                            // Files from the file manager: a folder takes them in (and lights up
                                            // while they are over it), a file passes them to its folder.
                                            .when(node.is_dir, |d| {
                                                d.drag_over::<gpui::ExternalPaths>(|s, _, _, _| s.bg(Theme::accent().opacity(0.22)))
                                            })
                                            .when_some(drop_dir, |d, dir| {
                                                d.on_drop(cx.listener(move |this, p: &gpui::ExternalPaths, _, cx| this.drop_files(p.paths(), dir.clone(), cx)))
                                            })
                                            .on_mouse_down(
                                                gpui::MouseButton::Left,
                                                cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                                                    if this.compare_tree_click(id, &e.modifiers, cx) {
                                                        window.focus(&this.tree_focus);
                                                        return;
                                                    }
                                                    this.tree_press(id, e.click_count, false, window, cx)
                                                }),
                                            )
                                            .on_mouse_down(
                                                gpui::MouseButton::Right,
                                                cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                                                    cx.stop_propagation();
                                                    this.tree_menu(id, e.position, window, cx);
                                                }),
                                            )
                                            .child(
                                                div()
                                                    .w(px(12.))
                                                    .text_color(Theme::text_muted())
                                                    .hover(|s| s.text_color(Theme::text()))
                                                    .on_mouse_down(
                                                        gpui::MouseButton::Left,
                                                        cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                                                            cx.stop_propagation();
                                                            this.tree_press(id, e.click_count, true, window, cx);
                                                        }),
                                                    )
                                                    .child(chevron),
                                            )
                                            .child(div().w(ui_px(16.)).flex().items_center().child(crate::icons::glyph(icon, 14., icon_color)))
                                            .child(div().text_color(name_color).whitespace_nowrap().child(node.name.clone()))
                                            .when_some(this.coverage.note(&node.path, cx), |d, c| {
                                                d.child(div().pl(px(4.)).text_size(ui_px(11.5)).whitespace_nowrap().text_color(Theme::text_dim()).child(c))
                                            })
                                            .when_some(place, |d, (short, full)| {
                                                d.child(
                                                    div().pl(px(6.)).min_w_0().overflow_hidden().whitespace_nowrap().text_color(Theme::text_dim()).child(short),
                                                )
                                                .tooltip(move |_, cx| cx.new(|_| Tip(full.clone().into())).into())
                                            })
                                    })
                                    .collect()
                            }),
                        )
                        .track_scroll(self.tree_scroll.clone())
                        .flex_1()
                        // Below the last row: the project root's menu.
                        .on_mouse_down(
                            gpui::MouseButton::Right,
                            cx.listener(|this, e: &gpui::MouseDownEvent, window, cx| this.tree_menu(0, e.position, window, cx)),
                        ),
                    )
                    .child(crate::scrollbar::scrollbar(crate::scrollbar::Source::list(&self.tree_scroll), self.tree_bar.clone())),
            )
    }

    /// The active editor notified: repaint Structure when its caret moved to another line, so
    /// the highlighted item follows it.
    pub(super) fn structure_follow_caret(&mut self, ed: &Entity<Editor>, cx: &mut Context<Self>) {
        if self.left != Some(LeftTool::Structure) || self.active_editor() != Some(ed) {
            return;
        }
        let line = ed.read(cx).caret_line_col().0;
        if self.structure_view.caret != Some(line) {
            self.structure_view.caret = Some(line);
            cx.notify();
        }
    }

    /// Structure (Alt+7): the file's classes and functions. The item around the caret is
    /// highlighted and scrolled into view as the caret moves (Autoscroll from Source).
    fn render_structure(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let ed = self.active_editor().cloned();
        let (items, chain) = ed.as_ref().map(|e| e.update(cx, |e, _| e.caret_scope_view())).unwrap_or_default();
        let current = chain.last().copied();
        if current != self.structure_view.follow {
            // A uniform_list keeps the request until its next layout, the first one included.
            if let Some(i) = current {
                self.structure_view.scroll.scroll_to_item(i, gpui::ScrollStrategy::Top);
            }
            self.structure_view.follow = current;
        }
        // Virtualized: only the rows in view are built (a generated module has thousands of
        // definitions); the outline itself is cached per buffer version.
        let n = items.len();
        let list = uniform_list(
            "structure-list",
            n,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                let ed = this.active_editor().cloned();
                let (items, chain) = ed.as_ref().map(|e| e.update(cx, |e, _| e.caret_scope_view())).unwrap_or_default();
                let current = chain.last().copied();
                range.filter_map(|i| items.get(i).cloned().map(|it| (i, it))).map(|(i, it)| Self::structure_row(i, it, current, ed.clone(), cx)).collect()
            }),
        )
        .size_full()
        .track_scroll(self.structure_view.scroll.clone());
        div().id("structure").flex().flex_col().size_full().child(Self::panel_header("Structure")).child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(list)
                .child(crate::scrollbar::scrollbar(crate::scrollbar::Source::list(&self.structure_view.scroll), self.structure_view.bar.clone())),
        )
    }

    fn structure_row(i: usize, it: syntax::OutlineItem, current: Option<usize>, ed: Option<Entity<Editor>>, cx: &mut Context<Self>) -> gpui::AnyElement {
        {
            let (glyph, color) = match it.kind {
                syntax::OutlineKind::Class => ("C", Theme::hues().blue),
                syntax::OutlineKind::Function => ("f", Theme::hues().orange),
                syntax::OutlineKind::Method => ("m", Theme::hues().copper),
                syntax::OutlineKind::Variable => ("v", Theme::hues().purple),
            };
            let ed = ed.clone();
            let line = it.line;
            div()
                .id(("outline", i))
                .h(ui_px(24.))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(6.))
                .pl(px(12. + it.depth as f32 * 16.))
                .text_size(ui_px(13.))
                .when(current == Some(i), |d| d.bg(Theme::selection_row()))
                .hover(|s| s.bg(Theme::hover_row()))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(ed) = &ed {
                        ed.update(cx, |e, cx| e.go_to_line(line, cx));
                    }
                    this.focus_editor(window, cx);
                }))
                .child(
                    div()
                        .w(px(16.))
                        .h(ui_px(16.))
                        .rounded(px(8.))
                        .bg(color)
                        .text_color(Theme::bg())
                        .text_size(ui_px(10.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(glyph),
                )
                .child(it.name)
                .into_any_element()
        }
    }

    fn render_placeholder(title: &str, body: &str) -> gpui::AnyElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(Self::panel_header(title))
            .map(|d| {
                if crate::theme::floating() {
                    d.child(crate::ui_kit::empty_state("list-todo", body.to_string()))
                } else {
                    d.child(div().px(px(12.)).text_size(ui_px(13.)).text_color(Theme::text_muted()).child(body.to_string()))
                }
            })
            .into_any_element()
    }

    fn render_tabs(&self, tabs: &[Tab], current: Option<usize>, focused: bool, second: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let scroll = self.tab_scroll[second as usize].clone();
        // A tab that became active (opened, picked by Ctrl+E, Ctrl+Tab...) scrolls into view;
        // otherwise the strip stays where the user scrolled it.
        let seen = (current, tabs.len());
        if self.tab_seen[second as usize].get() != seen {
            if let Some(i) = current {
                scroll.scroll_to_item(i);
            }
            // Before the strip's first layout GPUI cannot scroll it yet: try again next frame.
            if scroll.bounds().size.width > px(0.) {
                self.tab_seen[second as usize].set(seen);
            } else {
                cx.notify();
            }
        }
        let wheel = scroll.clone();
        let floating = crate::theme::floating();
        let rows = settings::tab_rows();
        // Some tabs do not fit (as of the last layout): the ▾ list at the strip's end.
        let overflow = !rows && scroll.max_offset().width > px(0.5);
        let strip = div()
            .id(("tabs", second as usize))
            .flex_1()
            .min_w_0()
            .flex()
            .map(|d| {
                if rows {
                    d.flex_wrap().min_h(ui_px(36.)).when(floating, |d| d.py(px(4.)).gap_y(px(2.)))
                } else {
                    d.h(ui_px(36.)).overflow_x_scroll().track_scroll(&scroll)
                }
            })
            .items_end()
            // A plain mouse wheel scrolls the strip sideways.
            .on_scroll_wheel(move |e, window, cx| {
                let d = e.delta.pixel_delta(px(20.));
                if d.x == px(0.) && d.y != px(0.) {
                    let max = wheel.max_offset().width;
                    let mut o = wheel.offset();
                    o.x = (o.x + d.y).clamp(-max, px(0.));
                    wheel.set_offset(o);
                    window.refresh();
                    cx.stop_propagation();
                }
            })
            .when(floating, |d| d.px(px(4.)))
            .children(tabs.iter().enumerate().map(|(i, t)| {
                let active = current == Some(i);
                let (title, icon, color, name_color, dirty) = match t {
                    Tab::Editor(e) => {
                        let ed = e.read(cx);
                        let title = ed.title();
                        // A file at a revision: the icon of its name ("x.py (1a2b3c4d)").
                        let name = ed.revision.as_ref().map(|r| r.0.rsplit('/').next().unwrap_or(&r.0).to_string());
                        let (icon, color) = file_icon(name.as_deref().unwrap_or(&title), false);
                        let vcs = ed.path.as_deref().and_then(|p| self.file_status(p, cx)).map(git_ui::status_color);
                        let vcs = if ed.disk_conflict.is_some() { Some(Theme::hues().yellow) } else { vcs };
                        (title, icon, color, vcs, ed.buffer.is_dirty())
                    }
                    Tab::Diff(d) => (d.read(cx).title.clone(), "⇆", Theme::file_modified(), None, false),
                    Tab::Grid(g) => (g.read(cx).title.clone(), "▦", Theme::hues().blue, None, false),
                    Tab::Data(v) => (v.read(cx).title.clone(), "▦", Theme::hues().sand, None, false),
                    Tab::Folders(v) => (v.read(cx).title.clone(), "⇆", Theme::file_modified(), None, false),
                    Tab::Remote(v) => (v.read(cx).title.clone(), "▤", Theme::hues().blue, None, false),
                    Tab::Archive(v) => (v.read(cx).title.clone(), "ft:archive", Theme::text_muted(), None, false),
                    Tab::Page(p) => (p.title.to_string(), p.icon, Theme::hues().sand, None, false),
                    Tab::Merge(m) => (m.read(cx).title.clone(), "⇆", Theme::error(), None, false),
                    Tab::Tree(v) => (v.read(cx).title.clone(), "{", Theme::hues().sand, None, false),
                    Tab::Chain(v) => (v.read(cx).title.clone(), "▦", Theme::hues().sand, None, false),
                    Tab::Compare(v) => (v.read(cx).title.clone(), "⇆", Theme::file_modified(), None, false),
                    Tab::Graph(v) => (v.read(cx).title.clone(), "⊟", Theme::hues().blue, None, false),
                    Tab::Api(v) => (v.read(cx).title(), "⊞", Theme::hues().blue, None, false),
                    Tab::Image(_) | Tab::Document(_) => {
                        let title = match t {
                            Tab::Image(v) => v.read(cx).title.clone(),
                            Tab::Document(v) => v.read(cx).title.clone(),
                            _ => String::new(),
                        };
                        let (icon, color) = file_icon(&title, false);
                        (title, icon, color, None, false)
                    }
                    Tab::Notebook(v) => {
                        let v = v.read(cx);
                        let (icon, color) = file_icon(&v.title, false);
                        let vcs = self.file_status(&v.path, cx).map(git_ui::status_color);
                        (v.title.clone(), icon, color, vcs, v.is_dirty(cx))
                    }
                    Tab::Big(v) => {
                        let v = v.read(cx);
                        let (icon, color) = file_icon(&v.title, false);
                        let vcs = self.file_status(&v.path, cx).map(git_ui::status_color);
                        (v.title.clone(), icon, color, vcs, v.dirty())
                    }
                    Tab::Hex(v) => {
                        let title = v.read(cx).title.clone();
                        let (icon, color) = file_icon(&title, false);
                        (title, icon, color, None, false)
                    }
                };
                let name_color = name_color.unwrap_or(if active { Theme::text() } else { Theme::text_muted() });
                let pinned = self.pinned.contains(&t.entity_id());
                let dragged = tabs_ui::DraggedTab { ix: i, second, title: title.clone().into() };
                let tab = div()
                    .id(("tab", i))
                    .h(ui_px(if floating { 34. } else { 36. }))
                    .group("tab")
                    .flex_shrink_0()
                    // Long names are cut with an ellipsis, so one tab cannot
                    // take the whole strip.
                    .max_w(px(260.))
                    .whitespace_nowrap()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(12.))
                    .text_size(ui_px(13.))
                    .text_color(if active { Theme::text() } else { Theme::text_muted() })
                    // The active tab: a 2 px underline (accent while its group has focus); the
                    // others none, a background on hover.
                    .border_b_2()
                    .border_color(if !active {
                        gpui::transparent_black()
                    } else if focused {
                        Theme::accent()
                    } else {
                        Theme::text_dim()
                    })
                    .when(active && !floating, |d| d.bg(Theme::editor_bg()))
                    .when(!active, |d| d.hover(|s| s.bg(Theme::hover_row())))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.focus_pane(second, window, cx);
                            if this.active != Some(i) {
                                this.save_all(cx);
                                this.active = Some(i);
                            }
                            this.focus_editor(window, cx);
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, window, cx| {
                            this.focus_pane(second, window, cx);
                            this.close_tab(i, window, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.tab_menu(second, i, e.position, window, cx);
                        }),
                    )
                    .child(div().flex_shrink_0().flex().items_center().child(crate::icons::glyph(icon, 14., color)))
                    .child(div().min_w_0().overflow_hidden().one_line().text_color(name_color).child(title))
                    .when(dirty, |d| d.child(crate::icons::dot(6., Theme::text_muted())))
                    .when(pinned, |d| {
                        d.child(
                            div()
                                .id(("tab-pin", i))
                                .flex_shrink_0()
                                .w(px(16.))
                                .h(ui_px(16.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.))
                                .text_size(ui_px(11.))
                                .text_color(Theme::accent())
                                .hover(|s| s.bg(Theme::press()))
                                .tooltip(|_, cx| cx.new(|_| Tip(tr("Unpin Tab").into())).into())
                                .child("⚲")
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.focus_pane(second, window, cx);
                                    this.active = Some(i);
                                    this.tab_action(Action::PinTab, window, cx);
                                })),
                        )
                    })
                    .when(!pinned, |d| {
                        d.child(
                            div()
                                .id(("tab-close", i))
                                .flex_shrink_0()
                                .w(px(16.))
                                .h(ui_px(16.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.))
                                .text_color(Theme::text_dim())
                                .hover(|s| s.bg(Theme::press()))
                                .group("close-x")
                                // Shown on the active tab and under the pointer.
                                .when(!active, |d| d.opacity(0.).group_hover("tab", |s| s.opacity(1.)))
                                .child(crate::icons::close_x("close-x", 12.))
                                // The press must not also activate the tab underneath.
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.focus_pane(second, window, cx);
                                    this.close_tab(i, window, cx);
                                })),
                        )
                    });
                // Drag to reorder. The drag lives on a wrapper: the pill's fade-in wraps an
                // active tab in an animation element, which changes the tab's element id path
                // on the press that activates it (GPUI would forget the pending drag).
                div()
                    .id(("tab-dnd", i))
                    .flex_shrink_0()
                    .rounded(px(6.))
                    .on_drag(dragged, |d, _, _, cx| cx.new(|_| d.clone()))
                    .drag_over::<tabs_ui::DraggedTab>(|s, _, _, _| s.bg(Theme::hover_row()))
                    .on_drop(cx.listener(move |this, d: &tabs_ui::DraggedTab, window, cx| this.move_tab(d, i, second, window, cx)))
                    .child(tab)
            }));
        div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .when(!floating, |d| d.bg(Theme::panel_alt()).border_b_1().border_color(Theme::divider()))
            .when(floating, |d| d.bg(Theme::editor_bg()))
            .child(strip)
            .when(overflow, |d| {
                d.child(
                    div()
                        .id(("tabs-more", second as usize))
                        .flex_shrink_0()
                        .mx(px(4.))
                        .size(ui_px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(5.))
                        .cursor_pointer()
                        .hover(|s| s.bg(Theme::hover_row()))
                        .tooltip(|_, cx| cx.new(|_| Tip(tr("Show Hidden Tabs").into())).into())
                        .child(crate::icons::ui_icon("chevron-down", 14., Theme::text_muted()))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.focus_pane(second, window, cx);
                            this.structure = this.tab_list_items(cx);
                            this.open_popup(PopupKind::TabList);
                            if let (Some(a), Some(p)) = (this.active, this.popup.as_mut()) {
                                p.selected = p.items.iter().position(|it| matches!(it.target, Target::Tab(t) if t == a)).unwrap_or(0);
                            }
                            cx.notify();
                        })),
                )
            })
    }

    fn render_welcome(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // A two-column grid: labels right-aligned, shortcuts left-aligned, equal rows.
        let km = self.resolver.keymap();
        let items = [
            (tr("Search Everywhere"), Action::SearchEverywhere),
            (tr("Go to File"), Action::GotoFile),
            (tr("Recent Files"), Action::RecentFiles),
            (tr("Find Action"), Action::FindAction),
            (tr("Project View"), Action::ToggleProjectWindow),
            (tr("Terminal"), Action::ToggleTerminalWindow),
        ];
        let cell = || div().h(ui_px(30.)).flex().items_center();
        let back = self.render_welcome_back(cx);
        let hints = back.is_none().then(|| {
            div()
                .flex()
                .gap(px(18.))
                .child(div().flex().flex_col().items_end().children(items.iter().map(|(label, _)| cell().text_color(Theme::text_muted()).child(*label))))
                .child(div().flex().flex_col().items_start().children(items.iter().map(|(_, a)| {
                    cell().child(
                        div()
                            .px(px(6.))
                            .h(ui_px(20.))
                            .flex()
                            .items_center()
                            .rounded(px(4.))
                            .bg(Theme::hover_row())
                            .text_color(Theme::accent())
                            .text_size(ui_px(12.))
                            .child(km.shortcut_label(*a).unwrap_or_default()),
                    )
                })))
        });
        div()
            .size_full()
            // Under a tall tool window the hints are cut, not drawn over the title bar.
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .flex_col()
            .gap(px(14.))
            .bg(Theme::editor_bg())
            .font_family(ui_font())
            .text_size(ui_px(13.))
            .when(crate::theme::floating(), |d| d.gap(px(20.)))
            .when(crate::theme::floating() && hints.is_some(), |d| d.child(crate::icons::ui_icon("file-text", 40., Theme::text_dim().opacity(0.6))))
            // The card takes the place of the hints: both do not fit beside a tool window.
            .children(back)
            .children(hints)
            .children(self.render_clipboard_link(cx))
            .child(
                div()
                    .id("welcome-clone")
                    .px(px(8.))
                    .h(ui_px(26.))
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .text_color(Theme::accent())
                    .hover(|s| s.bg(Theme::hover_row()))
                    .child(tr("Get from Version Control…"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_clone_dialog(window, cx))),
            )
    }

    fn render_status(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        if crate::theme::floating() {
            return self.render_status_floating(cx);
        }
        let big = self.active_big().map(|v| v.read(cx).status_labels());
        let enc = self.active_editor().map(|e| e.read(cx).encoding_label()).unwrap_or_default();
        let indent = self.active_editor().map(|e| e.read(cx).indent_label()).unwrap_or_default();
        let selected = self.active_editor().cloned().map(|e| e.update(cx, |e, cx| e.selection_label(cx))).unwrap_or_default();
        let (pos, eol, lang) = match self.active_editor() {
            Some(e) => {
                let e = e.read(cx);
                let (l, c) = e.caret_line_col();
                let eol = match e.buffer.line_ending {
                    text::LineEnding::Lf => "LF",
                    text::LineEnding::CrLf => "CRLF",
                };
                let pos = format!("{}:{}{}", l + 1, c + 1, if e.column_mode() { format!("  {}", tr("Column")) } else { String::new() });
                (e.caret_column().filter(|_| self.active_table(cx).is_none()).map_or(pos.clone(), |c| format!("{c}    {pos}")), eol, e.language_name())
            }
            None => (String::new(), "", ""),
        };
        let crumbs = match self.active_path(cx) {
            Some(p) => {
                p.strip_prefix(&self.root).map(|p| format!("{} › {}", self.project_name(), p.to_string_lossy().replace(['\\', '/'], " › "))).unwrap_or_default()
            }
            None if self.active_editor().is_some() => String::new(),
            None => self.project_name(),
        };
        let item = |s: String| div().px(px(8.)).child(s);
        div()
            .h(ui_px(26.))
            .flex()
            .items_center()
            .px(px(8.))
            .bg(if crate::theme::floating() { Theme::frame() } else { Theme::panel() })
            .when(!crate::theme::floating(), |d| d.border_t_1().border_color(Theme::border()))
            .text_size(ui_px(12.))
            .text_color(Theme::text_muted())
            .when(!crate::theme::floating(), |d| d.child(div().child(crumbs)).children(self.classic_data_path(cx)))
            .child(div().flex_1())
            .children(self.render_replace_progress(cx))
            .child(div().px(px(8.)).min_w_0().child(self.status_message(cx)))
            .children(self.vim_status(cx).map(|s| item(s).flex_shrink_0().whitespace_nowrap()))
            .children(big.into_iter().flatten().map(item))
            .children(self.schema_widget(cx).map(|w| w.px(px(8.))))
            .when(!pos.is_empty(), |d| {
                d.when(!selected.is_empty(), |d| d.child(item(selected))).child(item(pos)).child(item(eol.into())).child(item(enc).id("sb-enc").cursor_pointer().on_click(cx.listener(|this, _, window, cx| this.open_encoding(window, cx)))).child(item(indent)).when(lang != "Python", |d| d.child(item(lang.into())))
            })
            // A file without a project has no interpreter, and none is looked for.
            .when(!self.light, |d| d.child(
                div()
                    .id("sb-interpreter")
                    .px(px(8.))
                    .rounded(px(4.))
                    .hover(|s| s.bg(Theme::hover_row()))
                    .cursor_pointer()
                    .child(self.interpreter_label(cx))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_env_popup(PopupKind::Interpreters, cx);
                        cx.notify();
                    })),
            ))
            .children(self.memory_figure(cx).map(|m| {
                div()
                    .id("sb-memory")
                    .px(px(8.))
                    .rounded(px(4.))
                    .hover(|s| s.bg(Theme::hover_row()))
                    .cursor_pointer()
                    .child(m)
                    .when(!self.memory_list_open(), |d| {
                        d.tooltip(|_, cx| cx.new(|_| Tip(tr("Memory used by Litebrisk IDE and what it started").into())).into())
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_memory_list(window, cx)))
            }))
            .into_any_element()
    }

    fn render_popup(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let p = self.popup.as_ref()?;
        let (title, placeholder) = match p.kind {
            PopupKind::SearchEverywhere(_) => ("", tr("Type / to see commands")),
            PopupKind::FindAction => (tr("Actions"), tr("Enter action name")),
            PopupKind::RecentFiles => (tr("Recent Files"), tr("Type to filter")),
            PopupKind::GotoLine if self.active_tree(cx).is_some() => (tr("Go to Line:Column"), tr("[Line] [:column], or a path: $.items[3].name")),
            PopupKind::GotoLine => (tr("Go to Line:Column"), tr("[Line] [:column]")),
            PopupKind::Branches => (tr("Git Branches"), tr("Search branches")),
            PopupKind::NewBranch => (tr("Create New Branch"), tr("New branch name")),
            PopupKind::VcsOperations => (tr("VCS Operations"), tr("Type to filter")),
            PopupKind::Confirm => (tr("Confirm"), ""),
            PopupKind::RunConfigs(true) => (tr("Run"), tr("Type to filter")),
            PopupKind::RunConfigs(false) => (tr("Run Configurations"), tr("Type to filter")),
            PopupKind::Interpreters => (tr("Python Interpreter"), tr("Type to filter")),
            PopupKind::AddInterpreter => (tr("Add Interpreter"), tr("A new virtual environment in the project from this Python")),
            PopupKind::SshHosts => (tr("Add SSH Interpreter"), tr("Host from ~/.ssh/config, or user@host[:port]")),
            PopupKind::DockerConnections => (tr("Add Docker Connection"), tr("Docker Desktop, Podman, or a host with Docker over ssh")),
            PopupKind::RequestUser(_) => (tr("Sign In as a User"), tr("User of the site")),
            PopupKind::DockerContainers => (tr("Add Docker Interpreter"), tr("A running container with Python")),
            PopupKind::Keymap => (tr("Keymap"), tr("Filter by action or by shortcut (ctrl+d)")),
            PopupKind::KeymapAction(_) => (tr("Keymap"), tr("Shortcuts of this action")),
            PopupKind::SshPythons if self.env_view.ssh_found.as_ref().is_some_and(|(h, _)| run::ssh::container_of(h).is_some()) => {
                (tr("Add Docker Interpreter"), tr("Python in the container"))
            }
            PopupKind::SshPythons if self.env_view.ssh_found.as_ref().is_some_and(|(h, _)| run::wsl::distro_of(h).is_some()) => {
                (tr("Add WSL Interpreter"), tr("Python in the distribution"))
            }
            PopupKind::SshPythons => (tr("Add SSH Interpreter"), tr("Python on the host")),
            PopupKind::RunAnything => (tr("Run Anything"), tr("python x.py, pytest …, pip install …, a configuration or any command")),
            PopupKind::Intentions => (self.problems.intents_title.unwrap_or(tr("Context Actions")), tr("Type to filter")),
            PopupKind::Rename => (tr("Rename"), tr("New name")),
            PopupKind::Signature => (tr("Change Signature"), tr("Parameters, as in the def: new ones need a default (x=1)")),
            PopupKind::MoveTo => (tr("Move"), tr("To module (a path in the project)")),
            PopupKind::PullUp => (tr("Pull Members Up"), tr("Members to move, separated by commas")),
            PopupKind::PushDown => (tr("Push Members Down"), tr("Members to move, separated by commas")),
            PopupKind::ExtractSuperclass => (tr("Extract Superclass"), tr("Name: members to move (Base: a, b)")),
            PopupKind::CopyClass => (tr("Copy Class"), tr("Name of the copy")),
            PopupKind::CreatePatch => (tr("Create Patch"), tr("File to save it to (in the project), or the clipboard")),
            PopupKind::ApplyPatch => (tr("Apply Patch"), tr("Patch file (in the project), or the clipboard")),
            PopupKind::Projects => (tr("Projects"), tr("Type to filter")),
            PopupKind::OpenWhere => (tr("Open Project"), tr("Type to filter")),
            PopupKind::FileStructure => (tr("File Structure"), tr("Type to filter")),
            PopupKind::BackgroundTasks => (tr("Background Tasks"), tr("Type to filter")),
            PopupKind::StatusHistory => (tr("Recent Messages"), tr("Type to filter")),
            PopupKind::TabList => (tr("Open Tabs"), tr("Type to filter · hidden tabs are marked")),
            PopupKind::CompareWith => (tr("Compare With"), tr("Type a file name")),
            PopupKind::FolderCrumb => (self.crumb_dir.1.as_str(), tr("Type to filter · → opens a folder · ← goes up")),
            PopupKind::Bookmarks => (tr("Bookmarks"), tr("Type to filter")),
            PopupKind::Tasks => (tr("Open Task"), tr("Type to filter")),
            PopupKind::BookmarkMnemonic => (tr("Add Bookmark with Mnemonic"), tr("Type a digit or letter, then Enter")),
            PopupKind::PasteHistory => (tr("Paste from History"), tr("Type to filter")),
            PopupKind::LocalHistory => (tr("Local History"), tr("Enter: show diff · Ctrl+Enter: revert or restore")),
            PopupKind::PutLabel => (tr("Put Label"), tr("Label name")),
            PopupKind::LayoutName => (tr("Layouts"), tr("Layout name")),
            PopupKind::NewScratch => (tr("New Scratch File"), tr("Type to filter languages")),
            PopupKind::RecentLocations => (
                if self.places.changed_only { tr("Recent Locations (changed only)") } else { tr("Recent Locations") },
                tr("Type to filter · Ctrl+Shift+E: changed only"),
            ),
            PopupKind::BreakpointCondition => (tr("Breakpoint Condition"), tr("Python expression, e.g. i == 3")),
            PopupKind::FileName | PopupKind::FileDelete => match &self.file_op {
                Some(op) => (op.title(), op.placeholder()),
                None => ("", ""),
            },
            PopupKind::Import if self.import.as_ref().is_some_and(|i| i.code.is_some()) => (tr("Dropped File"), ""),
            PopupKind::Import => (tr("Copy into Project"), ""),
            PopupKind::Support => (tr("Support Litebrisk IDE"), ""),
        };
        let tabs = match p.kind {
            PopupKind::SearchEverywhere(t) => Some(t),
            _ => None,
        };
        // The filter field: not on a question with fixed answers, and on a short pick list only
        // once something is typed.
        let field = !p.kind.is_choice() && !(p.kind.filters_on_demand() && p.query.is_empty() && p.items.len() <= PopupKind::SHORT_LIST);
        let indexing = match p.kind {
            PopupKind::SearchEverywhere(SeTab::Classes | SeTab::Symbols) => self.symbols_indexing(),
            PopupKind::SearchEverywhere(_) => self.files.is_none(),
            _ => false,
        };
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .justify_center()
                // Without this the row stretches the popup to its max height.
                .items_start()
                .pt(px(90.))
                .occlude()
                .child(
                    div()
                        .id("popup")
                        // A click outside the popup closes it; the backdrop keeps the
                        // click from reaching what is underneath.
                        .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                            this.popup = None;
                            this.focus_editor(window, cx);
                            cx.notify();
                        }))
                        .w(px(680.))
                        .max_h(ui_px(520.))
                        .max_w(gpui::relative(0.95))
                        .max_h(gpui::relative(0.85))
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
                        .when_some(tabs, |d, t| {
                            d.child(
                                div()
                                    .flex()
                                    .gap(px(4.))
                                    .px(px(10.))
                                    .pt(px(8.))
                                    .children(SeTab::ORDER.iter().enumerate().map(|(i, &tab)| {
                                        div()
                                            .id(("se-tab", i))
                                            .px(px(10.))
                                            .py(px(4.))
                                            .rounded(px(5.))
                                            .cursor_pointer()
                                            .when(tab == t, |d| d.bg(Theme::selection_row()))
                                            .when(tab != t, |d| d.hover(|s| s.bg(Theme::hover_row())))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.set_se_tab(tab);
                                                cx.notify();
                                            }))
                                            .child(tab.title())
                                    }))
                                    .child(div().flex_1())
                                    .child(div().text_color(Theme::text_dim()).text_size(ui_px(11.)).child(tr("Tab to switch"))),
                            )
                        })
                        .when(!title.is_empty(), |d| {
                            // Local History: the time line of the selected row's file.
                            let more = match p.items.get(p.selected).map(|i| &i.target) {
                                Some(Target::History(path, _)) => Some(self.show_history_more(path.clone(), cx)),
                                _ => None,
                            };
                            let title = div().flex_1().font_weight(gpui::FontWeight::SEMIBOLD).child(title.to_string());
                            d.child(div().px(px(14.)).pt(px(10.)).flex().items_center().child(title).children(more))
                        })
                        .when(!field, |d| d.child(div().h(px(6.))))
                        .when(field, |d| {
                            d.child(
                            div()
                                .m(px(10.))
                                .px(px(10.))
                                .h(ui_px(32.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(Theme::accent())
                                .bg(Theme::bg())
                                .child(crate::icons::ui_icon("search", 14., Theme::text_muted()))
                                .child(if p.query.is_empty() {
                                    div().text_color(Theme::text_dim()).child(placeholder).into_any_element()
                                } else {
                                    div().flex().child(p.query.clone()).child(div().w(px(1.5)).h(ui_px(16.)).bg(Theme::caret())).into_any_element()
                                }),
                            )
                        })
                        .child(
                            div()
                                .id("popup-list")
                                .flex()
                                .flex_col()
                                .overflow_y_scroll()
                                .pb(px(6.))
                                .when(indexing, |d| d.child(div().px(px(14.)).py(px(6.)).text_color(Theme::text_muted()).child(tr("Indexing…"))))
                                .when(p.items.is_empty() && !indexing && !p.query.is_empty(), |d| {
                                    d.child(div().px(px(14.)).py(px(6.)).text_color(Theme::text_muted()).child(tr("Nothing found")))
                                })
                                .when(
                                    p.items.is_empty()
                                        && !indexing
                                        && p.query.is_empty()
                                        && matches!(p.kind, PopupKind::SearchEverywhere(SeTab::Classes | SeTab::Symbols)),
                                    |d| {
                                        d.child(
                                            div()
                                                .px(px(14.))
                                                .py(px(6.))
                                                .text_color(Theme::text_dim())
                                                .child(tr("Type a name: a prefix, or word starts like gcw for get_current_window")),
                                        )
                                    },
                                )
                                .child(
                                    uniform_list(
                                        "popup-items",
                                        p.items.len(),
                                        cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                                            let Some(p) = this.popup.as_ref() else { return Vec::new() };
                                            let selected = p.selected;
                                            // VCS Operations, unfiltered: numbered rows (1–9 run them) in groups.
                                            let vcs = p.kind == PopupKind::VcsOperations && p.query.is_empty();
                                            let items: Vec<(usize, PopupItem)> = range.filter_map(|i| p.items.get(i).map(|it| (i, it.clone()))).collect();
                                            items
                                                .into_iter()
                                                .map(|(i, it)| {
                                                    let look = RowLook {
                                                        number: vcs.then(|| if i < 9 { format!("{}", i + 1) } else { String::new() }),
                                                        group_start: vcs && VCS_GROUP_STARTS.contains(&i),
                                                        badge: match &it.target {
                                                            Target::Project(project_ui::ProjectCmd::Go(p, _)) => this.project_row_color(p),
                                                            _ => None,
                                                        },
                                                    };
                                                    Self::popup_row(i, &it, selected, look, cx)
                                                })
                                                .collect()
                                        }),
                                    )
                                    .track_scroll(self.popup_scroll.clone())
                                    // Rows are drawn only where visible: hundreds of branches or
                                    // packages no longer rebuild every row on each frame.
                                    .h(ui_px(POPUP_ROW_H * p.items.len().min(POPUP_ROWS_SHOWN) as f32)),
                                ),
                        ),
                ),
        )
    }

    fn popup_row(i: usize, it: &PopupItem, selected: usize, look: RowLook, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let (icon, color) = match &it.target {
            Target::File(_) => file_icon(&it.label, false),
            Target::Dir(_) => file_icon(&it.label, true),
            Target::Action(_) => ("⚡", Theme::hues().olive),
            Target::Setting(_) => ("⚙", Theme::text_muted()),
            Target::Line(_) | Target::LineCol(..) | Target::DataPath(_) => ("↧", Theme::text_muted()),
            Target::Branch(b) if b.current => ("★", Theme::hues().orange),
            Target::Branch(b) if b.remote => ("☁", Theme::text_muted()),
            Target::Branch(_) => ("⎇", Theme::text_muted()),
            Target::NewBranch => ("+", Theme::text_muted()),
            Target::Confirm(_) => ("✓", Theme::file_added()),
            Target::Cancel => ("×", Theme::text_muted()),
            Target::Note => ("✗", Theme::error()),
            Target::Heading => ("", Theme::text_muted()),
            Target::Task => ("◷", Theme::accent()),
            Target::Tab(_) | Target::CompareWith(_) => file_icon(&it.label, false),
            Target::RunConfig(None, _) => ("▤", Theme::text_muted()),
            Target::RunConfig(Some(_), _) | Target::StopAndRerun(_) => ("▶", Theme::hues().green),
            Target::RepeatRequest { .. } => ("↻", Theme::hues().green),
            Target::RequestUser(..) => ("◆", Theme::hues().steel),
            Target::FindRequestUser(..) => ("⌕", Theme::text_muted()),
            Target::StopPortHolder(..) => ("■", Theme::error()),
            Target::Extract(..) => ("ft:archive", Theme::text_muted()),
            Target::OpenInSystem(_) => ("↗", Theme::text_muted()),
            Target::EditRunConfigs => ("✎", Theme::text_muted()),
            Target::SaveRunConfig(_) => ("⎙", Theme::text_muted()),
            Target::Interpreter(_) => ("◆", Theme::hues().steel),
            Target::AddInterpreter | Target::CreateVenv(_) | Target::SetupStep(_) | Target::SyncEnv(_) | Target::AddSsh | Target::AddDocker => ("+", Theme::hues().steel),
            Target::SshHost(h) if run::wsl::distro_of(h).is_some() => ("+", Theme::hues().steel),
            Target::SshUse(_) | Target::SshHost(_) | Target::SshPython(..) => ("◆", Theme::hues().steel),
            Target::DockerConnect(_) | Target::DockerPython(_) | Target::DockerUp(..) => ("+", gpui::rgb(0x2496ed).into()),
            Target::KeymapPick(_)
            | Target::KeymapAdd(_)
            | Target::KeymapRemove(..)
            | Target::KeymapReset(_)
            | Target::KeymapResetAll
            | Target::KeymapImport => ("⌨", Theme::text_muted()),
            Target::RunAnything(_) => ("▶", Theme::hues().green),
            Target::Intention(_) => ("✦", Theme::hues().yellow),
            Target::Rename(_) => ("✎", Theme::hues().steel),
            Target::Project(project_ui::ProjectCmd::New) => ("+", Theme::text_muted()),
            Target::Project(project_ui::ProjectCmd::Open) => ("▰", Theme::hues().slate),
            Target::Project(_) => ("▣", Theme::hues().steel),
            Target::Symbol(_, _, _, syntax::OutlineKind::Class) => ("C", Theme::hues().steel),
            Target::Symbol(_, _, _, syntax::OutlineKind::Method) => ("m", Theme::hues().orange),
            Target::Symbol(_, _, _, syntax::OutlineKind::Variable) => ("v", Theme::hues().purple),
            Target::Symbol(..) => ("ƒ", Theme::hues().violet),
            Target::FileDo(_) | Target::Import(_) | Target::ReadCode(_) => ("✓", Theme::file_added()),
            Target::Url(_) => ("↗", Theme::accent()),
            Target::Bookmark(..) | Target::Mnemonic(_) => ("▮", Theme::bookmark()),
            Target::WorkTask(hub::tasks::TaskPick::Open(_)) => ("⎇", Theme::text_muted()),
            Target::WorkTask(hub::tasks::TaskPick::AllIssues) => ("▤", Theme::text_muted()),
            Target::WorkTask(_) => ("+", Theme::text_muted()),
            Target::Clip(_) => ("¶", Theme::text_muted()),
            Target::History(..) => ("◷", Theme::text_muted()),
            Target::PutLabel(_) => ("▮", Theme::bookmark()),
            Target::LayoutName(_) => ("▣", Theme::text_muted()),
            Target::NewScratch(_) => ("✎", Theme::text_muted()),
            Target::Place(..) => ("◷", Theme::text_muted()),
            Target::BpCondition(_) | Target::BpRemove => ("●", Theme::breakpoint()),
            Target::BpLog(_) | Target::BpPrint(_) => ("●", Theme::warning()),
        };
        let branch_target = match &it.target {
            Target::Branch(b) => Some(b.clone()),
            _ => None,
        };
        let branch = branch_target.is_some();
        // A branch row has no room to spare: "tracks …" is shown only
        // when it fits whole next to the name (otherwise in the tooltip).
        let room = 680. - 12. - 16. - 16. - 84. - 3. * 8.;
        let show_detail = !branch || text_width(cx, &it.label, 13.) + text_width(cx, &it.detail, 12.) <= room;
        let label = if branch { fit_text(cx, &it.label, 13., room) } else { it.label.to_string() };
        // A question is read whole: a long path in it leaves room for the note after it.
        let question = matches!(it.target, Target::Confirm(_) | Target::FileDo(_));
        let (label_w, detail_w) = if question { (text_width(cx, &it.label, 13.), text_width(cx, &it.detail, 12.)) } else { (0., 0.) };
        let cut = label_w + detail_w > room;
        let (label, detail) = if cut {
            let detail_w = detail_w.min(room / 2.);
            (fit_text(cx, &label, 13., room - detail_w), fit_text(cx, &it.detail, 12., detail_w))
        } else {
            (label, it.detail.clone())
        };
        let tip: Option<SharedString> = if let Target::Interpreter(p) = &it.target { Some(p.display().to_string().into()) } else { None };
        let tip: Option<SharedString> = tip.or_else(|| {
            (branch || cut).then(|| {
                if it.detail.is_empty() {
                    it.label.to_string()
                } else {
                    format!(
                        "{}
{}",
                        it.label, it.detail
                    )
                }
                .into()
            })
        });
        // uniform_list sizes an item to its content: the row spans the list's width through a
        // full-width wrapper (its padding is the row's side margin).
        let row = div()
            .id(("item", i))
            .w_full()
            .h(ui_px(28.))
            .flex_shrink_0()
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .whitespace_nowrap()
            .overflow_hidden()
            .rounded(px(5.))
            .when_some(tip, |d, t| d.tooltip(move |_, cx| cx.new(|_| Tip(t.clone())).into()))
            .when(i == selected, |d| d.bg(Theme::selection_row()))
            .when(!(i == selected), |d| d.hover(|s| s.bg(Theme::hover_row())))
            .cursor_pointer()
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if let Some(p) = this.popup.as_mut() {
                    if p.selected != i {
                        p.selected = i;
                        cx.notify();
                    }
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(p) = this.popup.as_mut() {
                    p.selected = i;
                }
                let ev = KeyDownEvent { keystroke: gpui::Keystroke::parse("enter").unwrap(), is_held: false };
                this.popup_key(&ev, window, cx);
            }))
            .when_some(branch_target.clone(), |d, b| {
                d.on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, _, _, cx| {
                        this.open_branch_actions(&b, cx);
                        cx.notify();
                    }),
                )
            })
            .when_some(if let Target::Project(project_ui::ProjectCmd::Go(p, true)) = &it.target { Some(p.clone()) } else { None }, |d, p| {
                d.on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| this.recent_project_menu(&p, e.position, cx)))
            })
            // Fixed slots: the icon and the hint keep their size, the label
            // shrinks with an ellipsis, and the detail only takes what is
            // left (it goes first when the label is long).
            .child(match (look.number, look.badge) {
                (None, Some(c)) => project_color_ui::badge(&it.label, c, 16., 8.),
                (Some(n), _) => div()
                    .w(ui_px(16.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_family(crate::theme::mono_font())
                    .text_size(ui_px(12.))
                    .text_color(Theme::text_dim())
                    .child(n),
                (None, None) => div().w(ui_px(16.)).flex_shrink_0().flex().items_center().justify_center().child(crate::icons::glyph(icon, 14., color)),
            })
            .child(div().min_w_0().flex_shrink().overflow_hidden().one_line().child(label))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .one_line()
                    .text_color(Theme::text_dim())
                    .text_size(ui_px(12.))
                    .when(show_detail, |d| d.child(detail)),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(2.))
                    .text_color(Theme::text_muted())
                    .text_size(ui_px(12.))
                    .when(branch, |d| d.w(px(84.)).font_family(crate::theme::mono_font()))
                    .child(it.hint.clone())
                    // A branch's → opens its actions (as the Right key does), not a checkout.
                    .when_some(branch_target, |d, b| {
                        d.child(div().id(("branch-actions", i)).px(px(3.)).rounded(px(3.)).hover(|s| s.bg(Theme::hover_row())).child("→").on_click(
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.open_branch_actions(&b, cx);
                                cx.notify();
                            }),
                        ))
                    }),
            );
        // A group's first row gets a line above it, inside the row (uniform_list rows keep one
        // height).
        div()
            .id(("item-wrap", i))
            .relative()
            .w_full()
            .px(px(6.))
            .child(row)
            .when(look.group_start, |d| d.child(div().absolute().top_0().left(px(14.)).right(px(14.)).h(px(1.)).bg(Theme::divider())))
    }
}

/// How a popup row is drawn besides its item.
#[derive(Default)]
struct RowLook {
    /// In the icon slot instead of the icon (VCS Operations: "1"…"9", or empty).
    number: Option<String>,
    /// A line above the row: a new group starts.
    group_start: bool,
    /// A project's badge in the icon slot, in this color.
    badge: Option<gpui::Hsla>,
}

/// VCS Operations: where its groups start (Commit…Fetch | Branches…Rollback | Annotate…
/// Compare | Resolve…Unstash | the tool windows) of the Alt+` list.
const VCS_GROUP_STARTS: [usize; 4] = [4, 7, 10, 13];

/// The width of `text` in the UI font at `size` px (for layouts that must not clip).
fn text_width(cx: &App, text: &str, size: f32) -> f32 {
    let ts = cx.text_system();
    let id = ts.resolve_font(&gpui::font(ui_font()));
    text.chars().map(|c| ts.advance(id, px(size), c).map(|a| f32::from(a.width)).unwrap_or(size * 0.55)).sum()
}

/// `text` cut with "…" to fit `room` px (GPUI clips a shrunk flex item without an ellipsis).
fn fit_text(cx: &App, text: &str, size: f32, room: f32) -> String {
    if text_width(cx, text, size) <= room {
        return text.to_string();
    }
    let budget = room - text_width(cx, "…", size);
    let mut w = 0.;
    let mut out = String::new();
    for c in text.chars() {
        w += text_width(cx, c.encode_utf8(&mut [0; 4]), size);
        if w > budget {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}

const POPUP_ROW_H: f32 = 28.;
/// Rows the popup shows before it scrolls.
const POPUP_ROWS_SHOWN: usize = 14;

/// Text glyph icons (our own, not JetBrains artwork).
/// A file's icon for `icons::glyph`: the file-type set ("ft:…", own colors; the color here
/// is only a fallback).
fn file_icon(name: &str, is_dir: bool) -> (&'static str, gpui::Hsla) {
    (crate::icons::file_kind(name, is_dir), Theme::text_muted())
}

pub(crate) struct Tip(pub SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(5.))
            .bg(Theme::panel_alt())
            .border_1()
            .border_color(Theme::divider())
            .text_size(ui_px(12.))
            .text_color(Theme::text())
            .child(self.0.clone())
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.track_status(cx);
        self.drop_closed_slider();
        crate::stall::note("Workspace render, layout or paint");
        budget_probe::on_render(window);
        // Text without a size of its own follows the UI scale too.
        window.set_rem_size(gpui::px(16. * crate::theme::ui_scale()));
        crate::stall::frame_begin();
        let _ws = crate::stall::span("ws.render");
        let viewport = window.viewport_size();
        let (left_tool, bottom_tool) = (self.left, self.bottom);
        let left_span = crate::stall::span("ws.left");
        let left: Option<gpui::AnyElement> = match self.left {
            Some(LeftTool::Project) => Some(self.render_project(cx).into_any_element()),
            Some(LeftTool::Structure) => Some(self.render_structure(cx).into_any_element()),
            Some(LeftTool::Commit) => Some(self.render_commit(cx)),
            Some(LeftTool::Bookmarks) => Some(self.render_bookmarks(window, cx)),
            Some(LeftTool::Tours) => Some(self.render_tours(cx)),
            None => None,
        };
        drop(left_span);
        self.splits.view = (f32::from(viewport.width), f32::from(viewport.height));
        let bottom_h = self.bottom.map(|b| self.bottom_height(b)).unwrap_or(240.);
        // Help with a failed run stands above the console it is about, when there is room.
        let help_lift = if self.bottom.is_some() && f32::from(window.viewport_size().height) - bottom_h > 240. { bottom_h } else { 0. };
        let (left_w, mut right_w) = (self.left_width(), self.right_width());
        if left.is_some() {
            right_w = self.right_beside(left_w, right_w);
        }
        let (split_l, split_b, split_r) = (self.splitter(ToolSide::Left, cx), self.splitter(ToolSide::Bottom, cx), self.splitter(ToolSide::Right, cx));
        let island_gap = || div().flex_none().w(px(crate::ui_kit::ISLAND_GAP));
        let right = if self.db.open {
            Some(self.render_database(cx))
        } else if self.plots.open {
            Some(self.render_plots(cx))
        } else {
            None
        };
        let bottom_span = crate::stall::span("ws.bottom");
        let bottom = self.bottom.map(|b| match (b, &self.terminal) {
            (BottomTool::Terminal, Some(t)) => t.clone().into_any_element(),
            (BottomTool::Run, _) if self.runs.panel.is_some() => self.runs.panel.clone().unwrap().into_any_element(),
            (BottomTool::Git, _) => self.render_git_log(cx),
            (BottomTool::Find, _) => self.render_find_window(cx),
            (BottomTool::Problems, _) => self.render_problems(window, cx),
            (BottomTool::Debug, _) => self.render_debug(cx),
            (BottomTool::Services, _) => self.render_services(cx),
            (BottomTool::PythonConsole, _) => self.render_python_console(window, cx),
            (BottomTool::Packages, _) => self.render_python_packages(window, cx),
            (BottomTool::Todo, _) => self.render_todo(),
            (BottomTool::PullRequests, _) => self.render_hub_window(),
            (BottomTool::Endpoints, _) => self.render_endpoints(),
            (BottomTool::Coverage, _) => self.render_coverage(),
            (BottomTool::Profiler, _) => self.render_profiler(window, cx),
            _ => Self::render_placeholder(b.title(), b.stage()),
        });
        drop(bottom_span);
        self.attach_pinned(cx);
        let center = self.render_editor_area(cx);
        let pinned = self.render_pinned(f32::from(viewport.height), cx);
        let floating = crate::theme::floating();

        div()
            .id("workspace")
            .key_context("Workspace")
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::on_key_down))
            .on_modifiers_changed(cx.listener(Self::on_modifiers))
            .on_drag_move(cx.listener(Self::split_drag_move))
            .capture_any_mouse_up(cx.listener(|this, _: &gpui::MouseUpEvent, _, _| this.split_drag_end()))
            .on_mouse_move(cx.listener(|this, _: &gpui::MouseMoveEvent, _, cx| this.count_action(cx)))
            // Files from the file manager dropped outside the Project view's rows: the project root.
            .on_drop(cx.listener(|this, p: &gpui::ExternalPaths, _, cx| this.drop_files(p.paths(), this.root.clone(), cx)))
            .size_full()
            .flex()
            .flex_col()
            .bg(if floating { Theme::frame() } else { Theme::bg() })
            .text_color(Theme::text())
            .font_family(ui_font())
            .when(!self.zen_bars_hidden(), |d| d.child(self.render_toolbar(window.is_maximized(), cx)))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .min_h_0()
                    .when(floating, |d| d.pb(px(crate::ui_kit::ISLAND_GAP)))
                    .when(!self.zen_on() && !self.light, |d| d.child(self.render_left_stripe(cx)))
                    .when(floating, |d| d.child(island_gap()))
                    // The gaps next to the editor are splitters (see `splitter_ui`).
                    .when_some(left, |d, panel| {
                        let p = div()
                            .w(px(left_w))
                            .h_full()
                            .flex_shrink_0()
                            .flex()
                            .bg(Theme::panel())
                            .child(div().flex_1().min_w_0().h_full().child(panel_in(
                                gpui::ElementId::Name(format!("panel-in-{left_tool:?}").into()),
                                ToolSide::Left,
                                panel,
                            )))
                            .child(self.hide_column(ToolSide::Left, cx));
                        d.child(if floating { crate::ui_kit::island(p) } else { p }).child(split_l)
                    })
                    .child(div().flex_1().min_w_0().flex().flex_col().children(pinned).child(center).when_some(bottom, |d, panel| {
                        let p = div()
                            .h(px(bottom_h))
                            .flex_shrink_0()
                            .flex()
                            .bg(Theme::panel())
                            .child(div().flex_1().min_w_0().h_full().child(panel_in(
                                gpui::ElementId::Name(format!("panel-in-{bottom_tool:?}").into()),
                                ToolSide::Bottom,
                                panel,
                            )))
                            .child(self.hide_column(ToolSide::Bottom, cx));
                        d.child(split_b).child(if floating { crate::ui_kit::island(p) } else { p })
                    }))
                    .when_some(right, |d, panel| {
                        let p = div()
                            .w(px(right_w))
                            .h_full()
                            .flex_shrink_0()
                            .flex()
                            .bg(Theme::panel())
                            .child(div().flex_1().min_w_0().h_full().child(panel_in("panel-in-database", ToolSide::Right, panel)))
                            .child(self.hide_column(ToolSide::Right, cx));
                        d.child(split_r).child(if floating { crate::ui_kit::island(p) } else { p })
                    })
                    .when(floating, |d| d.child(island_gap()))
                    .when(!self.zen_on() && !self.light, |d| d.child(self.render_right_stripe(cx))),
            )
            .children(self.split_cursor())
            .when(!self.zen_bars_hidden(), |d| d.child(self.render_status(cx)))
            .children(self.render_tour_card().map(|e| fade_in("tour-in", e, Enter::Toast)))
            .children(self.render_toast(cx).map(|e| fade_in("toast-in", e, Enter::Toast)))
            .children(self.render_balloon(help_lift, cx))
            .children(self.render_sequence(window, cx).map(|e| fade_in("seq-in", e, Enter::Popup)))
            .children(self.render_json_classes(window, cx).map(|e| fade_in("json-classes-in", e, Enter::Dialog)))
            .children(self.render_ts_client(window, cx).map(|e| fade_in("ts-client-in", e, Enter::Dialog)))
            .children(self.render_changes(cx).map(|e| fade_in("changes-in", e, Enter::Dialog)))
            .children(self.render_share_error(cx).map(|e| fade_in("share-error-in", e, Enter::Dialog)))
            .children(self.render_doc_commands(window.viewport_size(), cx))
            .children(self.render_speed(window, cx).map(|e| fade_in("compare-speed-in", e, Enter::Dialog)))
            .children(self.render_structural(window, cx).map(|e| fade_in("structural-in", e, Enter::Dialog)))
            .children(self.render_color_picker(window, cx).map(|e| fade_in("color-picker-in", e, Enter::Popup)))
            .children(self.render_regex(window, cx).map(|e| fade_in("regex-in", e, Enter::Dialog)))
            .children(self.render_debug_code(cx).map(|e| fade_in("debug-code-in", e, Enter::Dialog)))
            .children(self.render_enum_dialog(window, cx).map(|e| fade_in("enum-in", e, Enter::Dialog)))
            .children(self.render_net_dialog(window, cx).map(|e| fade_in("net-dialog-in", e, Enter::Dialog)))
            .children(self.render_find_popup(cx).map(|e| fade_in("find-in", e, Enter::Popup)))
            .children(self.render_ds_dialog(cx).map(|e| fade_in("ds-in", e, Enter::Dialog)))
            .children(self.render_settings(window, cx).map(|e| fade_in("settings-in", e, Enter::Dialog)))
            // Over the settings: some of their pages open one.
            .children(self.render_popup(cx).map(|e| fade_in("popup-in", e, Enter::Popup)))
            .children(self.render_transfer(cx).map(|e| fade_in("transfer-in", e, Enter::Dialog)))
            .children(self.render_update_dialog(cx).map(|e| fade_in("update-dialog-in", e, Enter::Dialog)))
            .children(self.render_picture(window, cx).map(|e| fade_in("picture-in", e, Enter::Dialog)))
            .children(self.render_about(cx).map(|e| fade_in("about-in", e, Enter::Dialog)))
            .children(self.render_folder_picker(cx).map(|e| fade_in("folder-picker-in", e, Enter::Dialog)))
            .children(self.render_key_capture())
            .children(self.render_bp_dialog(cx).map(|e| fade_in("bp-dialog-in", e, Enter::Dialog)))
            .children(self.render_chooser(cx))
            .children(self.render_run_dialog(cx).map(|e| fade_in("run-dialog-in", e, Enter::Dialog)))
            .children(self.render_building(window, cx).map(|e| fade_in("building-in", e, Enter::Dialog)))
            .children(self.render_git_dialog(cx).map(|e| fade_in("git-dialog-in", e, Enter::Dialog)))
            .children(self.render_rebase_dialog(cx).map(|e| fade_in("rebase-dialog-in", e, Enter::Dialog)))
            .children(self.render_clone_dialog(window, cx).map(|e| fade_in("clone-dialog-in", e, Enter::Dialog)))
            .children(self.render_sql_run(window, cx).map(|e| fade_in("sql-run-in", e, Enter::Dialog)))
            .children(self.render_flow_dialog(window, cx).map(|e| fade_in("git-flow-in", e, Enter::Dialog)))
            .children(self.render_query_history(window, cx).map(|e| fade_in("query-history-in", e, Enter::Dialog)))
            .children(self.render_form(window, cx).map(|e| fade_in("db-form-in", e, Enter::Dialog)))
            .children(self.render_new_project(window, cx).map(|e| fade_in("new-project-in", e, Enter::Dialog)))
            .children(self.render_project_setup(cx).map(|e| fade_in("project-setup-in", e, Enter::Dialog)))
            .children(self.render_deploy_config(window, cx).map(|e| fade_in("deploy-config-in", e, Enter::Dialog)))
            .children(self.render_inspections(window, cx).map(|e| fade_in("inspections-in", e, Enter::Dialog)))
            .children(self.render_file_job(window, cx).map(|e| fade_in("file-job-in", e, Enter::Dialog)))
            .children(self.render_theme_switch(cx).map(|e| fade_in("theme-switch-in", e, Enter::Popup)))
            .children(self.render_memory_list(cx).map(|e| fade_in("memory-list-in", e, Enter::Popup)))
            .children(self.render_first_run(cx).map(|e| fade_in("first-run-in", e, Enter::Dialog)))
            .children(self.render_look(window, cx))
            .children(self.render_comfort(window, cx))
            .children(self.render_menu(viewport, cx).map(|e| fade_in("menu-in", e, Enter::Menu)))
            .children(crate::stall::frame_probe())
    }
}

/// Which edge a tool window sits on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ToolSide {
    Left,
    Bottom,
    Right,
}

impl ToolSide {
    fn of(toggle: Action) -> ToolSide {
        match toggle {
            Action::ToggleProjectWindow | Action::ToggleCommitWindow | Action::ToggleStructureWindow | Action::ToggleBookmarksWindow | Action::ToggleToursWindow => ToolSide::Left,
            Action::ToggleDatabaseWindow | Action::TogglePlotsWindow => ToolSide::Right,
            _ => ToolSide::Bottom,
        }
    }
}

/// How well an action title matches a query, or None. A substring scores highest, more so
/// at the start of a word; otherwise every query letter must start a word or follow the
/// letter matched before it ("gtd" → Go To Declaration, "runcon" → Run Context
/// Configuration). Letters scattered inside words ("run" in "Surround With") do not count.
fn action_score(title: &str, q: &str) -> Option<i32> {
    let len = title.len() as i32;
    if let Some(p) = title.find(q) {
        let word_start = p == 0 || !title.as_bytes()[p - 1].is_ascii_alphanumeric();
        return Some(1000 + if word_start { 300 } else { 0 } - p as i32 * 10 - len);
    }
    let t: Vec<char> = title.chars().collect();
    let q: Vec<char> = q.chars().filter(|c| !c.is_whitespace()).collect();
    fn walk(t: &[char], q: &[char], ti: usize, qi: usize, prev: Option<usize>) -> bool {
        if qi == q.len() {
            return true;
        }
        (ti..t.len()).any(|i| {
            let starts = i == 0 || !t[i - 1].is_alphanumeric();
            let follows = prev == Some(i.wrapping_sub(1)) && i > 0;
            t[i] == q[qi] && (starts || follows) && walk(t, q, i + 1, qi + 1, Some(i))
        })
    }
    walk(&t, &q, 0, 0, None).then(|| 100 - len)
}

#[cfg(test)]
mod action_score_tests {
    use super::action_score;
    #[test]
    fn word_starts_only() {
        assert!(action_score("go to declaration", "gtd").is_some());
        assert!(action_score("run context configuration", "runcon").is_some());
        assert!(action_score("surround with", "run").is_none());
        assert!(action_score("focus editor", "user").is_none());
        assert!(action_score("run", "run") > action_score("rerun", "run"));
    }
}

/// A folder for display: the home folder as `~`, and the middle of a long path as `…`
/// (`~\…\Temp\litebrisk-ux`), so the end of the path, the part that tells folders apart, stays.
pub(crate) fn short_dir(p: &std::path::Path) -> String {
    const SEP: char = '\\';
    let full = p.display().to_string();
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let in_home = !home.is_empty() && full.get(..home.len()).is_some_and(|h| h.eq_ignore_ascii_case(&home)) && full[home.len()..].starts_with(SEP);
    let (head, rest) = if in_home {
        ("~".to_string(), full[home.len() + 1..].to_string())
    } else {
        match full.split_once(SEP) {
            Some((drive, rest)) => (drive.to_string(), rest.to_string()),
            None => return full,
        }
    };
    let parts: Vec<&str> = rest.split(SEP).filter(|s| !s.is_empty()).collect();
    let shown: Vec<&str> = if parts.len() <= 3 { parts } else { vec!["…", parts[parts.len() - 2], parts[parts.len() - 1]] };
    std::iter::once(head.as_str()).chain(shown).collect::<Vec<_>>().join("\\")
}

#[cfg(test)]
mod short_dir_tests {
    #[test]
    fn shortens_the_middle() {
        assert_eq!(super::short_dir(std::path::Path::new(r"D:\a\b")), r"D:\a\b");
        assert_eq!(super::short_dir(std::path::Path::new(r"D:\a\b\c\d\e")), r"D:\…\d\e");
    }
}

/// Width of the right tool window stripe.
const RIGHT_STRIPE_W: f32 = 40.;

/// Toasts and offers sit this far from the window's right edge: clear of the right stripe,
/// with the same 12 px gap they keep above the status bar.
pub(crate) fn toast_right() -> gpui::Pixels {
    px(RIGHT_STRIPE_W + 12.)
}

/// How an overlay comes in. Short enough never to hold up the next keystroke; the input goes
/// to it from the first frame.
#[derive(Clone, Copy)]
enum Enter {
    /// Context menus: quick, a small rise.
    Menu,
    /// Popups (Search Everywhere, Find Action, lists): a little longer and higher.
    Popup,
    /// Modal dialogs: the same rise, and the window behind dims.
    Dialog,
    /// Toasts and offers: the most rise.
    Toast,
}

/// Overlays (popups, menus, dialogs, toasts) fade in and settle the last pixels upward on an
/// ease-out curve. GPUI scales the shadow with the opacity, so the shadow eases in too.
/// Settings → Animations off: they appear at once.
fn fade_in(id: &'static str, e: impl IntoElement, kind: Enter) -> gpui::AnyElement {
    use gpui::{Animation, AnimationExt};
    let (ms, rise, dim) = match kind {
        Enter::Menu => (120, 4., 0.),
        Enter::Popup => (170, 8., 0.),
        Enter::Dialog => (190, 10., if settings::is_light() { 0.10 } else { 0.22 }),
        Enter::Toast => (200, 12., 0.),
    };
    let base = div().absolute().left_0().size_full().when(dim > 0., |d| d.bg(gpui::hsla(0., 0., 0., dim)));
    if !settings::animations() {
        return base.top_0().child(e).into_any_element();
    }
    base.child(e)
        .with_animation(id, Animation::new(std::time::Duration::from_millis(ms)).with_easing(gpui::ease_out_quint()), move |d, t| {
            d.opacity(t).top(px((1. - t) * rise))
        })
        .into_any_element()
}

/// A tool window comes in from its edge: it slides the last 14 px and fades in over the
/// panel's own background, while the editor takes its new size at once (it must not move
/// twice). Keyed by the tool, so switching Run → Terminal plays it again.
fn panel_in(id: impl Into<gpui::ElementId>, side: ToolSide, e: impl IntoElement) -> gpui::AnyElement {
    use gpui::{Animation, AnimationExt};
    if !settings::animations() {
        return div().size_full().child(e).into_any_element();
    }
    div()
        .size_full()
        .overflow_hidden()
        .child(div().relative().size_full().child(e).with_animation(
            id.into(),
            Animation::new(std::time::Duration::from_millis(180)).with_easing(gpui::ease_out_quint()),
            move |d, t| {
                let o = px((1. - t) * 14.);
                let d = d.opacity(t);
                match side {
                    ToolSide::Left => d.left(-o),
                    ToolSide::Right => d.left(o),
                    ToolSide::Bottom => d.top(o),
                }
            },
        ))
        .into_any_element()
}

impl Workspace {
    /// "Ctrl, Ctrl+Up/Down": the second Ctrl press within 400 ms of a lone Ctrl tap,
    /// held, turns Up/Down into Clone Caret.
    /// Track lone Ctrl taps; true on the release of a second quick tap with no key between.
    fn track_ctrl(&mut self, m: gpui::Modifiers) -> bool {
        let only_ctrl = m.control && !m.shift && !m.alt && !m.platform;
        if only_ctrl {
            if !self.ctrl_alone {
                self.ctrl_clone = self.ctrl_tap.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(400));
                self.ctrl_alone = true;
            }
        } else if !m.modified() && self.ctrl_alone {
            // Released without another key: a tap (unless it was the clone hold).
            let double = self.ctrl_clone;
            self.ctrl_tap = (!self.ctrl_clone).then(Instant::now);
            self.ctrl_alone = false;
            self.ctrl_clone = false;
            return double;
        } else {
            self.ctrl_alone = false;
            self.ctrl_tap = None;
            if !m.control {
                self.ctrl_clone = false;
            }
        }
        false
    }
}

fn clip_items(q: &str) -> Vec<PopupItem> {
    let ql = q.trim().to_lowercase();
    crate::editor::clipboard_history()
        .into_iter()
        .enumerate()
        .filter(|(_, t)| ql.is_empty() || t.to_lowercase().contains(&ql))
        .map(|(i, t)| {
            let first = t.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
            let n = t.trim_end_matches('\n').lines().count();
            PopupItem {
                label: first.chars().take(90).collect(),
                detail: if n > 1 { trf("{n} lines", &[("n", &n.to_string())]) } else { String::new() },
                hint: String::new(),
                target: Target::Clip(i),
            }
        })
        .collect()
}
