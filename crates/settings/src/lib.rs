//! User settings (Settings dialog, Ctrl+Alt+S): theme, editor font, size, line spacing and
//! inlay hints, smooth scrolling, the caret and sticky lines.
//! Stored in `<config dir>/settings.json`; read by painting code through cheap globals.

// `json!` recurses once for every few tokens, and the settings file is one big object.
#![recursion_limit = "512"]

pub mod transfer;
pub mod user_themes;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::RwLock;

pub const DEFAULT_FONT_SIZE: f32 = 13.5;
pub const MIN_FONT_SIZE: f32 = 8.0;
pub const MAX_FONT_SIZE: f32 = 40.0;
pub const DEFAULT_PRESENTATION_FONT_SIZE: f32 = 22.0;
/// Line height = font size × this × line spacing (13.5 → 20 px, as before).
const LINE_FACTOR: f32 = 20.0 / 13.5;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// The color theme: a `themes::Theme::id`. One this version does not know (settings of a
    /// newer version) is kept in the file and shown as the default theme.
    pub theme: String,
    pub editor_font: String,
    pub font_size: f32,
    pub line_spacing: f32,
    /// Inlay hints (inferred types, parameter names) in the editor.
    pub inlay_hints: bool,
    /// UI style: "Floating" (rounded panels on a darker frame) instead of "Classic".
    pub floating: bool,
    /// Editor Tabs: how many tabs a group keeps open; past it the least recently used
    /// unpinned, unmodified tab closes.
    pub tab_limit: u32,
    /// Database: rows per page of a result or a table's data.
    pub db_page_size: u32,
    /// Editor Tabs: "Show tabs in multiple rows" instead of one scrolling row.
    pub tab_rows: bool,
    /// Appearance: the UI font size (11–16); the whole UI scales with it (13 = 100%).
    pub ui_font_size: f32,
    /// View › Appearance › Zoom IDE (Ctrl+Alt+= / Ctrl+Alt+- / Ctrl+Alt+0): 1.0 = 100%.
    pub ui_zoom: f32,
    /// Tools › Actions on Save: Reformat code and Optimize imports, with ruff.
    pub reformat_on_save: bool,
    pub optimize_imports_on_save: bool,
    /// Editor › General › Scrolling: "Enable smooth scrolling".
    pub smooth_scrolling: bool,
    /// Editor › General › Appearance: "Caret blinking".
    pub caret_blinking: bool,
    /// The caret slides to its new place instead of jumping (off: it jumps).
    pub smooth_caret: bool,
    /// The taskbar button flashes when a long task ends while the window is not active.
    pub taskbar_flash: bool,
    /// The taskbar button shows how far a test run is.
    pub taskbar_progress: bool,
    /// The taskbar button's menu lists the recent projects.
    pub taskbar_recent: bool,
    /// Every project's badge has a color of its own.
    pub project_colors: bool,
    /// Editor › General › Sticky Lines: "Show sticky lines".
    pub sticky_lines: bool,
    /// Editor › Appearance: all but the function or class around the caret is dimmed.
    pub focus_mode: bool,
    /// Editor › Vim: the editors take Vim's commands.
    pub vim_mode: bool,
    /// `y`, `d` and `p` without a register name use the system clipboard.
    pub vim_clipboard: bool,
    /// Line numbers count from the caret's line.
    pub vim_relative_numbers: bool,
    /// Letters that leave insert mode like Esc.
    pub vim_escape: VimEscape,
    /// Ctrl+D, Ctrl+V, Ctrl+R... are Vim's in normal and visual mode, not the IDE's shortcuts.
    pub vim_ctrl_keys: bool,
    /// Editor › General › Appearance: "Show whitespaces" (the default for every editor).
    pub show_whitespaces: bool,
    /// Editor › General › Appearance: "Hide secrets" (API keys, tokens and passwords drawn
    /// blurred until the caret moves into them).
    pub hide_secrets: bool,
    /// Each column of a CSV or TSV file in a color of its own.
    pub csv_colors: bool,
    /// Mermaid blocks of a Markdown preview drawn as diagrams, not as their source.
    pub mermaid_diagrams: bool,
    /// Office documents, spreadsheets and Parquet files open in a read-only view of a tab, not
    /// in the system's app.
    pub documents_in_tabs: bool,
    /// Tab and Enter move between the cells of a Markdown table, its columns are lined up and
    /// have handles.
    pub markdown_tables: bool,
    /// Translation files can be shown as a table with a column for each language.
    pub translations_table: bool,
    /// Django and Jinja templates can be shown rendered with sample data.
    pub template_preview: bool,
    /// What Copy Code as Picture adds to the code: the file's name, the line numbers and a
    /// small "Litebrisk IDE".
    pub picture_title: bool,
    pub picture_numbers: bool,
    pub picture_signature: bool,
    /// Editor › Scrollbar: the vertical scrollbar as a map of the file (Visual Studio's map
    /// mode) instead of a plain bar, and the map's width.
    pub scrollbar_map: bool,
    pub scrollbar_map_width: MapWidth,
    /// Fewer background checks, no animations: on battery, always, never.
    pub power_saving: PowerSaving,
    /// Editor › General › Soft Wraps: "Soft-wrap these files" (`;`-separated masks).
    pub soft_wrap_files: String,
    /// "Use original line's indent for wrapped parts", plus this many columns.
    pub soft_wrap_indent: bool,
    pub soft_wrap_extra_indent: u32,
    /// Code Style › Python › Code Generation: "Line comment at first column" and
    /// "Add a space at line comment start" (both on by default).
    pub line_comment_first_column: bool,
    pub line_comment_space: bool,
    /// Appearance: popups, dialogs and tool windows ease in (off: they appear at once).
    pub animations: bool,
    /// System: look for a new Litebrisk IDE release every three hours.
    pub check_updates: bool,
    /// JavaScript: lint and format with Biome also in projects without `biome.json`.
    pub biome_everywhere: bool,
    /// Editor: underline misspelled words in comments and strings.
    pub spell_check: bool,
    /// Tools › Python Plots: matplotlib figures of runs go to the Plots tool window.
    pub python_plots: bool,
    /// Tools › Run: Python programs started here can be asked what their threads are doing.
    pub thread_stacks: bool,
    /// Tools › Run: the arguments of a call that failed are kept with the run, for a test of it.
    pub crash_tests: bool,
    /// Tools › Run: FastAPI, Django and Flask servers started here tell what they do with each request.
    pub server_requests: bool,
    /// Tools › Run: offer to install a missing module or to free a port when a run fails.
    pub run_help: bool,
    /// Tools › Projects: offer to set up a project that has no environment.
    pub project_setup: bool,
    /// Tools › Projects: the empty editor area shows what the last session here was about.
    pub welcome_back: bool,
    /// Tools › Projects: offer to clone the repository whose link is on the clipboard.
    pub clipboard_links: bool,
    /// Tools › Run: offer to run a failed program or test again and stop where it failed.
    pub repeat_failure: bool,
    /// The time of each function after its `def`, from the last profile.
    pub profile_hints: bool,
    /// How much memory the IDE and what it started use, in the status bar.
    pub memory_figure: bool,
    /// Each branch has its own open tabs: they change with the branch.
    pub branch_tabs: bool,
    /// An Undo link in the message after a commit, merge, rebase, reset or branch deletion.
    pub undo_link: bool,
    /// Others' commits since the last work here, in “Where you left off”.
    pub team_news: bool,
    /// Appearance › Animations: a green wave over the summary of a test run that passed.
    pub celebrate_tests: bool,
    /// Run: a mark on tests that both passed and failed on the same code lately.
    pub unreliable_tests: bool,
    /// Appearance › Shortcuts: name the shortcut of an action that is often clicked.
    pub shortcut_hints: bool,
    /// Editor › Inlay Hints › Code Vision: "N usages" above Python definitions.
    pub code_vision_usages: bool,
    /// Editor › Code Vision: functions over the limit get a hint and a warning.
    pub complexity_hints: bool,
    /// Cognitive complexity from which a function counts as complex.
    pub complexity_limit: u32,
    /// Names of environment variables are completed from, and checked against, the `.env` files.
    pub env_names: bool,
    /// Queries in Python strings are colored and completed as SQL.
    pub sql_in_strings: bool,
    /// The icon that makes requests from it, at the version of an OpenAPI schema.
    pub openapi_mark: bool,
    /// What is run in the query consoles is kept for Query History.
    pub db_history: bool,
    /// The buttons in the corner of a query console.
    pub db_console_bar: bool,
    /// The migrations of Alembic and Django in Services.
    pub migrations: bool,
    /// Newer versions after the dependencies in requirements files and `pyproject.toml`. Off:
    /// it asks the package index about them.
    pub package_versions: bool,
    /// Log files have the Log view: levels in color, filters, following.
    pub log_view: bool,
    /// Offer to format JSON that is on one line.
    pub format_offer: bool,
    /// Editor › Appearance: a swatch before every color literal; a click opens the color picker.
    pub color_swatches: bool,
    /// Cron expressions in words at the end of their line, with the next run on hover.
    pub cron_hints: bool,
    /// A data file dropped into a Python file offers the code that reads it.
    pub drop_data_code: bool,
    /// The Commit window points out forgotten `print()` and `breakpoint()` in the lines it adds.
    pub debug_code_notice: bool,
    /// Known vulnerabilities of the project's packages: their names and versions go to osv.dev,
    /// so it is off until somebody turns it on.
    pub vulnerable_packages: bool,
    /// Problems and completion in Dockerfiles, compose files, and JSON, YAML and TOML files
    /// whose structure is known.
    pub config_files: bool,
    /// The sites a file's `$schema` may be loaded from.
    pub schema_hosts: Vec<String>,
    /// Tools › Python Integrated Tools › Docstrings.
    pub docstring_format: DocstringFormat,
    /// Mark documented parameters that do not match the function's.
    pub docstring_params: bool,
    /// Editor › Inspections: the levels that are not the default ones, by the inspection's
    /// code (`E711`, `division-by-zero`).
    pub inspections: BTreeMap<String, InspectionLevel>,
    /// Weak warnings in the Problems window's lists.
    pub weak_problems: bool,
    /// Editor › Appearance: matching brackets coloured by nesting depth.
    pub rainbow_brackets: bool,
    /// Comments that begin with `!`, `?`, TODO or FIXME in a colour of their own.
    pub comment_marks: bool,
    /// Which lines show their problem's text after the code.
    pub line_problems: LineProblems,
    /// Who changed the caret's line last, after the code.
    pub line_blame: bool,
    /// Check the code of notebook cells with ty and Ruff.
    pub notebook_problems: bool,
    /// Comments for mypy and Pyright (`# type: ignore[code]`, `# pyright: ignore`,
    /// `# mypy: ignore-errors`) silence ty too.
    pub type_ignores: bool,
    /// Why a test failed, after the line of code it failed on.
    pub test_failures: bool,
    /// Tools › Run: the likely cause of a traceback in plain words, under it.
    pub explain_errors: bool,
    /// Tools › Run: "Open in Browser" when a run prints the address of a local server.
    pub server_links: bool,
    /// A short sound when a long run ends while another window is active.
    pub sound_when_done: bool,
    /// Run marks on the shell commands of Markdown files.
    pub doc_commands: bool,
    /// Appearance › Language: an `i18n::LANGUAGES` code; empty follows the system's language.
    pub language: String,
    /// Tool window buttons on the window's edges, by name: their order (empty: the default
    /// one) and those hidden.
    pub tool_button_order: Vec<String>,
    pub hidden_tool_buttons: Vec<String>,
    /// Presentation Mode: the editor's font size while it is on.
    pub presentation_font_size: f32,
    /// When pressed shortcuts are shown on the screen.
    pub shown_shortcuts: ShownShortcuts,
    /// Help › My Productivity: count the lines written, tests, commits and time of each day.
    pub my_day: bool,
    /// Tools › GitHub: the Actions and the Issues tab beside Pull Requests, with what they show
    /// elsewhere (marks of commits, the gutter of a workflow, Tasks & Contexts).
    pub actions: bool,
    pub issues: bool,
    /// The name of the branch that work on an issue starts with: `{number}`, `{title}`, `{user}`.
    pub issue_branch: String,
    /// The first line of a bookmark's description after its line of code.
    pub bookmark_notes: bool,
    /// Code tours: the window, and playing them in the editor.
    pub code_tours: bool,
}

/// When the shortcuts that are pressed show on the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ShownShortcuts {
    Off,
    #[default]
    Presentation,
    Always,
}

impl ShownShortcuts {
    pub const ALL: [ShownShortcuts; 3] = [ShownShortcuts::Off, ShownShortcuts::Presentation, ShownShortcuts::Always];

    pub fn as_str(self) -> &'static str {
        match self {
            ShownShortcuts::Off => "off",
            ShownShortcuts::Presentation => "presentation",
            ShownShortcuts::Always => "always",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|w| w.as_str() == s)
    }
}

/// Vim mode: what leaves insert mode besides Esc.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum VimEscape {
    #[default]
    Off,
    Jk,
    Jj,
}

impl VimEscape {
    pub const ALL: [VimEscape; 3] = [VimEscape::Off, VimEscape::Jk, VimEscape::Jj];

    pub fn as_str(self) -> &'static str {
        match self {
            VimEscape::Off => "",
            VimEscape::Jk => "jk",
            VimEscape::Jj => "jj",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.as_str() == s)
    }
}

/// Which lines show the text of their most severe problem after the code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LineProblems {
    Off,
    Caret,
    #[default]
    All,
}

impl LineProblems {
    pub const ALL: [LineProblems; 3] = [LineProblems::Off, LineProblems::Caret, LineProblems::All];

    pub fn as_str(self) -> &'static str {
        match self {
            LineProblems::Off => "off",
            LineProblems::Caret => "caret",
            LineProblems::All => "all",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.as_str() == s)
    }
}

/// The style new documentation strings are written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DocstringFormat {
    /// The one the project's documentation strings have.
    #[default]
    Auto,
    Google,
    Numpy,
    Rest,
    Epytext,
    Plain,
}

impl DocstringFormat {
    pub const ALL: [DocstringFormat; 6] =
        [DocstringFormat::Auto, DocstringFormat::Google, DocstringFormat::Numpy, DocstringFormat::Rest, DocstringFormat::Epytext, DocstringFormat::Plain];

    pub fn as_str(self) -> &'static str {
        match self {
            DocstringFormat::Auto => "auto",
            DocstringFormat::Google => "google",
            DocstringFormat::Numpy => "numpy",
            DocstringFormat::Rest => "rest",
            DocstringFormat::Epytext => "epytext",
            DocstringFormat::Plain => "plain",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.as_str() == s)
    }
}

/// How an inspection's findings are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectionLevel {
    Off,
    Weak,
    Warning,
    Error,
}

impl InspectionLevel {
    pub const ALL: [InspectionLevel; 4] = [InspectionLevel::Off, InspectionLevel::Weak, InspectionLevel::Warning, InspectionLevel::Error];

    pub fn as_str(self) -> &'static str {
        match self {
            InspectionLevel::Off => "off",
            InspectionLevel::Weak => "weak",
            InspectionLevel::Warning => "warning",
            InspectionLevel::Error => "error",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.as_str() == s)
    }
}

/// When less is done in the background.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PowerSaving {
    #[default]
    OnBattery,
    On,
    Off,
}

impl PowerSaving {
    pub const ALL: [PowerSaving; 3] = [PowerSaving::OnBattery, PowerSaving::On, PowerSaving::Off];

    pub fn as_str(self) -> &'static str {
        match self {
            PowerSaving::OnBattery => "on_battery",
            PowerSaving::On => "on",
            PowerSaving::Off => "off",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|w| w.as_str() == s)
    }

    pub fn saves(self, on_battery: bool) -> bool {
        self == PowerSaving::On || (self == PowerSaving::OnBattery && on_battery)
    }

    /// The value that turns saving over: back to the automatic one where that does it.
    pub fn turned(self, on_battery: bool) -> Self {
        let wanted = !self.saves(on_battery);
        match wanted {
            _ if PowerSaving::OnBattery.saves(on_battery) == wanted => PowerSaving::OnBattery,
            true => PowerSaving::On,
            false => PowerSaving::Off,
        }
    }
}

/// How wide the scrollbar's map is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MapWidth {
    Narrow,
    #[default]
    Medium,
    Wide,
}

impl MapWidth {
    pub const ALL: [MapWidth; 3] = [MapWidth::Narrow, MapWidth::Medium, MapWidth::Wide];

    /// The map's width in px.
    pub fn px(self) -> u32 {
        match self {
            MapWidth::Narrow => 44,
            MapWidth::Medium => 64,
            MapWidth::Wide => 96,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            MapWidth::Narrow => "narrow",
            MapWidth::Medium => "medium",
            MapWidth::Wide => "wide",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|w| w.as_str() == s)
    }
}

pub const DEFAULT_THEME: &str = "dark";

pub const DEFAULT_ISSUE_BRANCH: &str = "{number}-{title}";

/// The default for "Soft-wrap these files".
pub const DEFAULT_SOFT_WRAP_FILES: &str = "*.md; *.txt; *.rst; *.adoc";

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: DEFAULT_THEME.into(),
            editor_font: platform::fonts::mono().to_string(),
            font_size: DEFAULT_FONT_SIZE,
            line_spacing: 1.0,
            inlay_hints: true,
            floating: false,
            tab_limit: DEFAULT_TAB_LIMIT,
            db_page_size: DEFAULT_DB_PAGE_SIZE,
            tab_rows: false,
            ui_font_size: DEFAULT_UI_FONT_SIZE,
            ui_zoom: 1.0,
            reformat_on_save: false,
            optimize_imports_on_save: false,
            smooth_scrolling: true,
            caret_blinking: true,
            smooth_caret: false,
            sticky_lines: true,
            focus_mode: false,
            taskbar_flash: true,
            taskbar_progress: true,
            taskbar_recent: true,
            project_colors: true,
            vim_mode: false,
            vim_clipboard: false,
            vim_relative_numbers: false,
            vim_escape: VimEscape::Off,
            vim_ctrl_keys: true,
            soft_wrap_files: DEFAULT_SOFT_WRAP_FILES.into(),
            soft_wrap_indent: true,
            soft_wrap_extra_indent: 0,
            line_comment_first_column: true,
            line_comment_space: true,
            show_whitespaces: false,
            hide_secrets: true,
            csv_colors: true,
            mermaid_diagrams: true,
            documents_in_tabs: true,
            markdown_tables: true,
            translations_table: true,
            template_preview: true,
            picture_title: true,
            picture_numbers: true,
            picture_signature: true,
            scrollbar_map: false,
            scrollbar_map_width: MapWidth::Medium,
            power_saving: PowerSaving::OnBattery,
            animations: true,
            check_updates: true,
            biome_everywhere: false,
            spell_check: true,
            python_plots: true,
            thread_stacks: true,
            crash_tests: true,
            server_requests: true,
            run_help: true,
            project_setup: true,
            welcome_back: true,
            clipboard_links: true,
            repeat_failure: true,
            profile_hints: true,
            memory_figure: false,
            branch_tabs: true,
            undo_link: true,
            team_news: true,
            celebrate_tests: true,
            unreliable_tests: true,
            shortcut_hints: true,
            code_vision_usages: true,
            complexity_hints: false,
            complexity_limit: DEFAULT_COMPLEXITY_LIMIT,
            env_names: true,
            sql_in_strings: true,
            openapi_mark: true,
            db_history: true,
            db_console_bar: true,
            migrations: true,
            package_versions: false,
            log_view: true,
            format_offer: true,
            color_swatches: true,
            cron_hints: true,
            drop_data_code: true,
            debug_code_notice: true,
            vulnerable_packages: false,
            config_files: true,
            schema_hosts: Vec::new(),
            docstring_format: DocstringFormat::Auto,
            docstring_params: false,
            inspections: BTreeMap::new(),
            weak_problems: true,
            rainbow_brackets: true,
            comment_marks: true,
            line_problems: LineProblems::All,
            line_blame: true,
            notebook_problems: true,
            type_ignores: true,
            test_failures: true,
            explain_errors: true,
            server_links: true,
            sound_when_done: false,
            doc_commands: true,
            language: String::new(),
            tool_button_order: Vec::new(),
            hidden_tool_buttons: Vec::new(),
            presentation_font_size: DEFAULT_PRESENTATION_FONT_SIZE,
            shown_shortcuts: ShownShortcuts::Presentation,
            my_day: true,
            actions: true,
            issues: true,
            issue_branch: DEFAULT_ISSUE_BRANCH.into(),
            bookmark_notes: true,
            code_tours: true,
        }
    }
}

static INLAY_HINTS: AtomicBool = AtomicBool::new(true);
static BIOME_EVERYWHERE: AtomicBool = AtomicBool::new(false);
static SPELL_CHECK: AtomicBool = AtomicBool::new(true);
static CODE_VISION_USAGES: AtomicBool = AtomicBool::new(true);
/// The limit, 0 when the hints are off.
static COMPLEXITY: AtomicU32 = AtomicU32::new(0);
static ENV_NAMES: AtomicBool = AtomicBool::new(true);
static SQL_IN_STRINGS: AtomicBool = AtomicBool::new(true);
static OPENAPI_MARK: AtomicBool = AtomicBool::new(true);
static PACKAGE_VERSIONS: AtomicBool = AtomicBool::new(true);
static LOG_VIEW: AtomicBool = AtomicBool::new(true);
static FORMAT_OFFER: AtomicBool = AtomicBool::new(true);
static UNRELIABLE_TESTS: AtomicBool = AtomicBool::new(true);
static COLOR_SWATCHES: AtomicBool = AtomicBool::new(true);
static CRON_HINTS: AtomicBool = AtomicBool::new(true);
static DROP_DATA_CODE: AtomicBool = AtomicBool::new(true);
static DEBUG_CODE_NOTICE: AtomicBool = AtomicBool::new(true);
static VULNERABLE_PACKAGES: AtomicBool = AtomicBool::new(false);
static CONFIG_FILES: AtomicBool = AtomicBool::new(true);
static DOCSTRING_FORMAT: AtomicU32 = AtomicU32::new(0);
static WEAK_PROBLEMS: AtomicBool = AtomicBool::new(true);
static DOCSTRING_PARAMS: AtomicBool = AtomicBool::new(false);
static CELEBRATE_TESTS: AtomicBool = AtomicBool::new(true);
static RAINBOW_BRACKETS: AtomicBool = AtomicBool::new(true);
static COMMENT_MARKS: AtomicBool = AtomicBool::new(true);
static TEST_FAILURES: AtomicBool = AtomicBool::new(true);
static EXPLAIN_ERRORS: AtomicBool = AtomicBool::new(true);
static SERVER_LINKS: AtomicBool = AtomicBool::new(true);
static DOC_COMMANDS: AtomicBool = AtomicBool::new(true);
static LINE_PROBLEMS: AtomicU32 = AtomicU32::new(LineProblems::All as u32);
static LINE_BLAME: AtomicBool = AtomicBool::new(true);
static NOTEBOOK_PROBLEMS: AtomicBool = AtomicBool::new(true);
static TYPE_IGNORES: AtomicBool = AtomicBool::new(true);
static REPEAT_FAILURE: AtomicBool = AtomicBool::new(true);
static PROFILE_HINTS: AtomicBool = AtomicBool::new(true);
static MEMORY_FIGURE: AtomicBool = AtomicBool::new(false);
static FLOATING: AtomicBool = AtomicBool::new(false);
static TAB_LIMIT: AtomicU32 = AtomicU32::new(DEFAULT_TAB_LIMIT);
static DB_PAGE_SIZE: AtomicU32 = AtomicU32::new(DEFAULT_DB_PAGE_SIZE);
pub const DEFAULT_DB_PAGE_SIZE: u32 = 500;
pub const MIN_DB_PAGE_SIZE: u32 = 10;
pub const MAX_DB_PAGE_SIZE: u32 = 100_000;
static TAB_ROWS: AtomicBool = AtomicBool::new(false);
pub const DEFAULT_TAB_LIMIT: u32 = 10;
pub const DEFAULT_COMPLEXITY_LIMIT: u32 = 15;
static UI_FONT_SIZE: AtomicU32 = AtomicU32::new(0);
static UI_ZOOM: AtomicU32 = AtomicU32::new(0);
pub const DEFAULT_UI_FONT_SIZE: f32 = 13.;
pub const MIN_UI_FONT_SIZE: f32 = 11.;
pub const MAX_UI_FONT_SIZE: f32 = 16.;
pub const MIN_UI_ZOOM: f32 = 0.5;
pub const MAX_UI_ZOOM: f32 = 2.0;
static SMOOTH_SCROLLING: AtomicBool = AtomicBool::new(true);
static CARET_BLINKING: AtomicBool = AtomicBool::new(true);
static SMOOTH_CARET: AtomicBool = AtomicBool::new(false);
static STICKY_LINES: AtomicBool = AtomicBool::new(true);
static FOCUS_MODE: AtomicBool = AtomicBool::new(false);
static TASKBAR_FLASH: AtomicBool = AtomicBool::new(true);
static TASKBAR_PROGRESS: AtomicBool = AtomicBool::new(true);
static TASKBAR_RECENT: AtomicBool = AtomicBool::new(true);
static PROJECT_COLORS: AtomicBool = AtomicBool::new(true);
static VIM_MODE: AtomicBool = AtomicBool::new(false);
static SHOW_WHITESPACES: AtomicBool = AtomicBool::new(false);
static HIDE_SECRETS: AtomicBool = AtomicBool::new(true);
static CSV_COLORS: AtomicBool = AtomicBool::new(true);
static MERMAID_DIAGRAMS: AtomicBool = AtomicBool::new(true);
static MARKDOWN_TABLES: AtomicBool = AtomicBool::new(true);
/// 0: a plain bar; otherwise the map's width in px.
static SCROLLBAR_MAP: AtomicU32 = AtomicU32::new(0);
static ANIMATIONS: AtomicBool = AtomicBool::new(true);
/// Whether power is saved on battery and on the mains (the setting), and which of them it is.
static SAVES_ON_BATTERY: AtomicBool = AtomicBool::new(true);
static SAVES_ON_MAINS: AtomicBool = AtomicBool::new(false);
static ON_BATTERY: AtomicBool = AtomicBool::new(false);
/// The font size in use (the setting, or a zoomed size: Alt+Shift+. / Ctrl+wheel).
static FONT_SIZE: AtomicU32 = AtomicU32::new(0);
/// The font size of Presentation Mode while it is on, else 0. Apart from `FONT_SIZE`, so
/// leaving the mode brings a zoomed size back, and a crash in it leaves nothing behind.
static PRESENTATION_SIZE: AtomicU32 = AtomicU32::new(0);
static SPACING: AtomicU32 = AtomicU32::new(0);
static SHOWN_SHORTCUTS: AtomicU32 = AtomicU32::new(ShownShortcuts::Presentation as u32);
static MY_DAY: AtomicBool = AtomicBool::new(true);
static ACTIONS: AtomicBool = AtomicBool::new(true);
static ISSUES: AtomicBool = AtomicBool::new(true);
static BOOKMARK_NOTES: AtomicBool = AtomicBool::new(true);
static CODE_TOURS: AtomicBool = AtomicBool::new(true);
static CURRENT: RwLock<Option<Settings>> = RwLock::new(None);

fn path() -> std::path::PathBuf {
    platform::dirs::config_dir().join("settings.json")
}

pub fn current() -> Settings {
    CURRENT.read().ok().and_then(|s| s.clone()).unwrap_or_default()
}

/// Read the saved settings (at start-up).
pub fn load() -> Settings {
    let s = load_file();
    if let Ok(mut l) = LOADED.lock() {
        *l = Some(to_json(&s));
    }
    s
}

/// What this process last read or wrote: `save` writes only the keys that differ from it,
/// so two Litebrisk IDE windows (two processes) do not undo each other's changes.
static LOADED: std::sync::Mutex<Option<serde_json::Value>> = std::sync::Mutex::new(None);

fn load_file() -> Settings {
    let s = read(&path());
    apply(&s);
    s
}

/// The settings in the file `p`: defaults for a missing or broken file, and for each key it
/// lacks.
fn read(p: &Path) -> Settings {
    let mut s = Settings::default();
    if let Ok(text) = std::fs::read_to_string(p) {
        let parsed = serde_json::from_str::<serde_json::Value>(&text);
        if parsed.is_err() && !text.trim().is_empty() {
            // Hand-edited into invalid JSON: keep a copy before defaults overwrite it.
            let _ = std::fs::copy(p, p.with_extension("json.bak"));
        }
        if let Ok(v) = parsed {
            if let Some(t) = v.get("theme").and_then(|t| t.as_str()).filter(|t| !t.is_empty()) {
                s.theme = t.to_string();
            }
            if let Some(f) = v.get("editor_font").and_then(|t| t.as_str()).filter(|f| !f.trim().is_empty()) {
                s.editor_font = f.to_string();
            }
            if let Some(n) = v.get("font_size").and_then(|t| t.as_f64()) {
                s.font_size = (n as f32).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
            }
            if let Some(n) = v.get("line_spacing").and_then(|t| t.as_f64()) {
                s.line_spacing = (n as f32).clamp(0.8, 2.0);
            }
            if let Some(b) = v.get("inlay_hints").and_then(|t| t.as_bool()) {
                s.inlay_hints = b;
            }
            if let Some(t) = v.get("ui_style").and_then(|t| t.as_str()) {
                // "islands" is what 0.7.7 and earlier wrote.
                s.floating = t == "floating" || t == "islands";
            }
            if let Some(n) = v.get("db_page_size").and_then(|t| t.as_u64()) {
                s.db_page_size = (n as u32).clamp(MIN_DB_PAGE_SIZE, MAX_DB_PAGE_SIZE);
            }
            if let Some(n) = v.get("tab_limit").and_then(|t| t.as_u64()) {
                s.tab_limit = (n as u32).clamp(1, 100);
            }
            if let Some(b) = v.get("tab_rows").and_then(|t| t.as_bool()) {
                s.tab_rows = b;
            }
            if let Some(n) = v.get("ui_font_size").and_then(|t| t.as_f64()) {
                s.ui_font_size = (n as f32).clamp(MIN_UI_FONT_SIZE, MAX_UI_FONT_SIZE);
            }
            if let Some(b) = v.get("reformat_on_save").and_then(|t| t.as_bool()) {
                s.reformat_on_save = b;
            }
            if let Some(b) = v.get("optimize_imports_on_save").and_then(|t| t.as_bool()) {
                s.optimize_imports_on_save = b;
            }
            if let Some(n) = v.get("ui_zoom").and_then(|t| t.as_f64()) {
                s.ui_zoom = (n as f32).clamp(MIN_UI_ZOOM, MAX_UI_ZOOM);
            }
            let flag = |k: &str| v.get(k).and_then(|t| t.as_bool());
            s.smooth_scrolling = flag("smooth_scrolling").unwrap_or(s.smooth_scrolling);
            s.caret_blinking = flag("caret_blinking").unwrap_or(s.caret_blinking);
            s.smooth_caret = flag("smooth_caret").unwrap_or(s.smooth_caret);
            s.sticky_lines = flag("sticky_lines").unwrap_or(s.sticky_lines);
            s.focus_mode = flag("focus_mode").unwrap_or(s.focus_mode);
            s.taskbar_flash = flag("taskbar_flash").unwrap_or(s.taskbar_flash);
            s.taskbar_progress = flag("taskbar_progress").unwrap_or(s.taskbar_progress);
            s.taskbar_recent = flag("taskbar_recent").unwrap_or(s.taskbar_recent);
            s.project_colors = flag("project_colors").unwrap_or(s.project_colors);
            s.vim_mode = flag("vim_mode").unwrap_or(s.vim_mode);
            s.vim_clipboard = flag("vim_clipboard").unwrap_or(s.vim_clipboard);
            s.vim_relative_numbers = flag("vim_relative_numbers").unwrap_or(s.vim_relative_numbers);
            s.vim_ctrl_keys = flag("vim_ctrl_keys").unwrap_or(s.vim_ctrl_keys);
            if let Some(e) = v.get("vim_escape").and_then(|t| t.as_str()).and_then(VimEscape::parse) {
                s.vim_escape = e;
            }
            s.show_whitespaces = flag("show_whitespaces").unwrap_or(s.show_whitespaces);
            s.hide_secrets = flag("hide_secrets").unwrap_or(s.hide_secrets);
            s.csv_colors = flag("csv_colors").unwrap_or(s.csv_colors);
            s.mermaid_diagrams = flag("mermaid_diagrams").unwrap_or(s.mermaid_diagrams);
            s.documents_in_tabs = flag("documents_in_tabs").unwrap_or(s.documents_in_tabs);
            s.markdown_tables = flag("markdown_tables").unwrap_or(s.markdown_tables);
            s.translations_table = flag("translations_table").unwrap_or(s.translations_table);
            s.template_preview = flag("template_preview").unwrap_or(s.template_preview);
            s.picture_title = flag("picture_title").unwrap_or(s.picture_title);
            s.picture_numbers = flag("picture_numbers").unwrap_or(s.picture_numbers);
            s.picture_signature = flag("picture_signature").unwrap_or(s.picture_signature);
            s.animations = flag("animations").unwrap_or(s.animations);
            s.check_updates = flag("check_updates").unwrap_or(s.check_updates);
            s.biome_everywhere = flag("biome_everywhere").unwrap_or(s.biome_everywhere);
            s.spell_check = flag("spell_check").unwrap_or(s.spell_check);
            s.python_plots = flag("python_plots").unwrap_or(s.python_plots);
            s.thread_stacks = flag("thread_stacks").unwrap_or(s.thread_stacks);
            s.crash_tests = flag("crash_tests").unwrap_or(s.crash_tests);
            s.server_requests = flag("server_requests").unwrap_or(s.server_requests);
            s.run_help = flag("run_help").unwrap_or(s.run_help);
            s.project_setup = flag("project_setup").unwrap_or(s.project_setup);
            s.welcome_back = flag("welcome_back").unwrap_or(s.welcome_back);
            s.clipboard_links = flag("clipboard_links").unwrap_or(s.clipboard_links);
            s.repeat_failure = flag("repeat_failure").unwrap_or(s.repeat_failure);
            s.profile_hints = flag("profile_hints").unwrap_or(s.profile_hints);
            s.memory_figure = flag("memory_figure").unwrap_or(s.memory_figure);
            s.branch_tabs = flag("branch_tabs").unwrap_or(s.branch_tabs);
            s.undo_link = flag("undo_link").unwrap_or(s.undo_link);
            s.team_news = flag("team_news").unwrap_or(s.team_news);
            s.celebrate_tests = flag("celebrate_tests").unwrap_or(s.celebrate_tests);
            s.unreliable_tests = flag("unreliable_tests").unwrap_or(s.unreliable_tests);
            s.shortcut_hints = flag("shortcut_hints").unwrap_or(s.shortcut_hints);
            s.code_vision_usages = flag("code_vision_usages").unwrap_or(s.code_vision_usages);
            s.complexity_hints = flag("complexity_hints").unwrap_or(s.complexity_hints);
            if let Some(n) = v.get("complexity_limit").and_then(|t| t.as_u64()) {
                s.complexity_limit = n.clamp(1, 200) as u32;
            }
            s.env_names = flag("env_names").unwrap_or(s.env_names);
            s.sql_in_strings = flag("sql_in_strings").unwrap_or(s.sql_in_strings);
            s.openapi_mark = flag("openapi_mark").unwrap_or(s.openapi_mark);
            s.db_history = flag("db_history").unwrap_or(s.db_history);
            s.db_console_bar = flag("db_console_bar").unwrap_or(s.db_console_bar);
            s.migrations = flag("migrations").unwrap_or(s.migrations);
            s.package_versions = flag("package_versions").unwrap_or(s.package_versions);
            s.log_view = flag("log_view").unwrap_or(s.log_view);
            s.format_offer = flag("format_offer").unwrap_or(s.format_offer);
            s.color_swatches = flag("color_swatches").unwrap_or(s.color_swatches);
            s.cron_hints = flag("cron_hints").unwrap_or(s.cron_hints);
            s.drop_data_code = flag("drop_data_code").unwrap_or(s.drop_data_code);
            s.debug_code_notice = flag("debug_code_notice").unwrap_or(s.debug_code_notice);
            s.vulnerable_packages = flag("vulnerable_packages").unwrap_or(s.vulnerable_packages);
            s.config_files = flag("config_files").unwrap_or(s.config_files);
            s.docstring_params = flag("docstring_params").unwrap_or(s.docstring_params);
            s.weak_problems = flag("weak_problems").unwrap_or(s.weak_problems);
            if let Some(levels) = v.get("inspections").and_then(|l| l.as_object()) {
                s.inspections = levels.iter().filter_map(|(code, l)| Some((code.clone(), InspectionLevel::parse(l.as_str()?)?))).collect();
            }
            if let Some(f) = v.get("docstring_format").and_then(|t| t.as_str()).and_then(DocstringFormat::parse) {
                s.docstring_format = f;
            }
            s.rainbow_brackets = flag("rainbow_brackets").unwrap_or(s.rainbow_brackets);
            s.comment_marks = flag("comment_marks").unwrap_or(s.comment_marks);
            s.line_blame = flag("line_blame").unwrap_or(s.line_blame);
            s.notebook_problems = flag("notebook_problems").unwrap_or(s.notebook_problems);
            s.type_ignores = flag("type_ignores").unwrap_or(s.type_ignores);
            s.test_failures = flag("test_failures").unwrap_or(s.test_failures);
            s.explain_errors = flag("explain_errors").unwrap_or(s.explain_errors);
            s.server_links = flag("server_links").unwrap_or(s.server_links);
            s.sound_when_done = flag("sound_when_done").unwrap_or(s.sound_when_done);
            s.doc_commands = flag("doc_commands").unwrap_or(s.doc_commands);
            if let Some(l) = v.get("line_problems").and_then(|t| t.as_str()).and_then(LineProblems::parse) {
                s.line_problems = l;
            }
            let names = |k: &str| -> Vec<String> {
                v.get(k).and_then(|t| t.as_array()).map(|a| a.iter().filter_map(|n| n.as_str().map(str::to_string)).collect()).unwrap_or_default()
            };
            s.tool_button_order = names("tool_button_order");
            s.hidden_tool_buttons = names("hidden_tool_buttons");
            s.schema_hosts = names("schema_hosts");
            if let Some(n) = v.get("presentation_font_size").and_then(|n| n.as_f64()) {
                s.presentation_font_size = (n as f32).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
            }
            if let Some(w) = v.get("shown_shortcuts").and_then(|t| t.as_str()).and_then(ShownShortcuts::parse) {
                s.shown_shortcuts = w;
            }
            s.my_day = flag("my_day").unwrap_or(s.my_day);
            s.actions = flag("github_actions").unwrap_or(s.actions);
            s.issues = flag("github_issues").unwrap_or(s.issues);
            s.bookmark_notes = flag("bookmark_notes").unwrap_or(s.bookmark_notes);
            s.code_tours = flag("code_tours").unwrap_or(s.code_tours);
            if let Some(t) = v.get("issue_branch").and_then(|t| t.as_str()) {
                s.issue_branch = t.to_string();
            }
            if let Some(l) = v.get("language").and_then(|t| t.as_str()) {
                s.language = l.to_string();
            }
            if let Some(t) = v.get("scrollbar").and_then(|t| t.as_str()) {
                s.scrollbar_map = t == "map";
            }
            if let Some(w) = v.get("scrollbar_map_width").and_then(|t| t.as_str()).and_then(MapWidth::parse) {
                s.scrollbar_map_width = w;
            }
            if let Some(p) = v.get("power_saving").and_then(|t| t.as_str()).and_then(PowerSaving::parse) {
                s.power_saving = p;
            }
            if let Some(t) = v.get("soft_wrap_files").and_then(|t| t.as_str()) {
                s.soft_wrap_files = t.to_string();
            }
            if let Some(b) = v.get("soft_wrap_indent").and_then(|t| t.as_bool()) {
                s.soft_wrap_indent = b;
            }
            if let Some(n) = v.get("soft_wrap_extra_indent").and_then(|t| t.as_u64()) {
                s.soft_wrap_extra_indent = (n as u32).min(16);
            }
            if let Some(b) = v.get("line_comment_first_column").and_then(|t| t.as_bool()) {
                s.line_comment_first_column = b;
            }
            if let Some(b) = v.get("line_comment_space").and_then(|t| t.as_bool()) {
                s.line_comment_space = b;
            }
        }
    }
    s
}

/// Make `s` current (painting picks it up on the next frame).
pub fn apply(s: &Settings) {
    user_themes::ensure(&s.theme);
    themes::set_active(&s.theme);
    INLAY_HINTS.store(s.inlay_hints, Ordering::Relaxed);
    BIOME_EVERYWHERE.store(s.biome_everywhere, Ordering::Relaxed);
    SPELL_CHECK.store(s.spell_check, Ordering::Relaxed);
    CODE_VISION_USAGES.store(s.code_vision_usages, Ordering::Relaxed);
    COMPLEXITY.store(if s.complexity_hints { s.complexity_limit } else { 0 }, Ordering::Relaxed);
    ENV_NAMES.store(s.env_names, Ordering::Relaxed);
    SQL_IN_STRINGS.store(s.sql_in_strings, Ordering::Relaxed);
    OPENAPI_MARK.store(s.openapi_mark, Ordering::Relaxed);
    PACKAGE_VERSIONS.store(s.package_versions, Ordering::Relaxed);
    LOG_VIEW.store(s.log_view, Ordering::Relaxed);
    FORMAT_OFFER.store(s.format_offer, Ordering::Relaxed);
    COLOR_SWATCHES.store(s.color_swatches, Ordering::Relaxed);
    CRON_HINTS.store(s.cron_hints, Ordering::Relaxed);
    DROP_DATA_CODE.store(s.drop_data_code, Ordering::Relaxed);
    DEBUG_CODE_NOTICE.store(s.debug_code_notice, Ordering::Relaxed);
    VULNERABLE_PACKAGES.store(s.vulnerable_packages, Ordering::Relaxed);
    CONFIG_FILES.store(s.config_files, Ordering::Relaxed);
    DOCSTRING_FORMAT.store(s.docstring_format as u32, Ordering::Relaxed);
    WEAK_PROBLEMS.store(s.weak_problems, Ordering::Relaxed);
    DOCSTRING_PARAMS.store(s.docstring_params, Ordering::Relaxed);
    CELEBRATE_TESTS.store(s.celebrate_tests, Ordering::Relaxed);
    UNRELIABLE_TESTS.store(s.unreliable_tests, Ordering::Relaxed);
    RAINBOW_BRACKETS.store(s.rainbow_brackets, Ordering::Relaxed);
    COMMENT_MARKS.store(s.comment_marks, Ordering::Relaxed);
    LINE_PROBLEMS.store(s.line_problems as u32, Ordering::Relaxed);
    LINE_BLAME.store(s.line_blame, Ordering::Relaxed);
    NOTEBOOK_PROBLEMS.store(s.notebook_problems, Ordering::Relaxed);
    TYPE_IGNORES.store(s.type_ignores, Ordering::Relaxed);
    REPEAT_FAILURE.store(s.repeat_failure, Ordering::Relaxed);
    PROFILE_HINTS.store(s.profile_hints, Ordering::Relaxed);
    MEMORY_FIGURE.store(s.memory_figure, Ordering::Relaxed);
    TEST_FAILURES.store(s.test_failures, Ordering::Relaxed);
    EXPLAIN_ERRORS.store(s.explain_errors, Ordering::Relaxed);
    SERVER_LINKS.store(s.server_links, Ordering::Relaxed);
    DOC_COMMANDS.store(s.doc_commands, Ordering::Relaxed);
    FLOATING.store(s.floating, Ordering::Relaxed);
    TAB_LIMIT.store(s.tab_limit.clamp(1, 100), Ordering::Relaxed);
    DB_PAGE_SIZE.store(s.db_page_size.clamp(MIN_DB_PAGE_SIZE, MAX_DB_PAGE_SIZE), Ordering::Relaxed);
    TAB_ROWS.store(s.tab_rows, Ordering::Relaxed);
    UI_FONT_SIZE.store(s.ui_font_size.clamp(MIN_UI_FONT_SIZE, MAX_UI_FONT_SIZE).to_bits(), Ordering::Relaxed);
    UI_ZOOM.store(s.ui_zoom.clamp(MIN_UI_ZOOM, MAX_UI_ZOOM).to_bits(), Ordering::Relaxed);
    SMOOTH_SCROLLING.store(s.smooth_scrolling, Ordering::Relaxed);
    CARET_BLINKING.store(s.caret_blinking, Ordering::Relaxed);
    SMOOTH_CARET.store(s.smooth_caret, Ordering::Relaxed);
    STICKY_LINES.store(s.sticky_lines, Ordering::Relaxed);
    FOCUS_MODE.store(s.focus_mode, Ordering::Relaxed);
    TASKBAR_FLASH.store(s.taskbar_flash, Ordering::Relaxed);
    TASKBAR_PROGRESS.store(s.taskbar_progress, Ordering::Relaxed);
    TASKBAR_RECENT.store(s.taskbar_recent, Ordering::Relaxed);
    PROJECT_COLORS.store(s.project_colors, Ordering::Relaxed);
    VIM_MODE.store(s.vim_mode, Ordering::Relaxed);
    SHOW_WHITESPACES.store(s.show_whitespaces, Ordering::Relaxed);
    HIDE_SECRETS.store(s.hide_secrets, Ordering::Relaxed);
    CSV_COLORS.store(s.csv_colors, Ordering::Relaxed);
    MERMAID_DIAGRAMS.store(s.mermaid_diagrams, Ordering::Relaxed);
    MARKDOWN_TABLES.store(s.markdown_tables, Ordering::Relaxed);
    SCROLLBAR_MAP.store(if s.scrollbar_map { s.scrollbar_map_width.px() } else { 0 }, Ordering::Relaxed);
    ANIMATIONS.store(s.animations, Ordering::Relaxed);
    SAVES_ON_BATTERY.store(s.power_saving.saves(true), Ordering::Relaxed);
    SAVES_ON_MAINS.store(s.power_saving.saves(false), Ordering::Relaxed);
    // An editor zoom (Alt+Shift+. / Ctrl+wheel) lasts until the font size setting itself
    // changes: editing another setting, or Cancel after not touching the size, keeps it.
    let size_changed = CURRENT.read().ok().and_then(|c| c.as_ref().map(|c| c.font_size)) != Some(s.font_size);
    if size_changed || FONT_SIZE.load(Ordering::Relaxed) == 0 {
        FONT_SIZE.store(s.font_size.to_bits(), Ordering::Relaxed);
    }
    // A new size for Presentation Mode shows at once while it is on.
    if PRESENTATION_SIZE.load(Ordering::Relaxed) != 0 && s.presentation_font_size != current().presentation_font_size {
        PRESENTATION_SIZE.store(s.presentation_font_size.to_bits(), Ordering::Relaxed);
    }
    SPACING.store(s.line_spacing.to_bits(), Ordering::Relaxed);
    SHOWN_SHORTCUTS.store(s.shown_shortcuts as u32, Ordering::Relaxed);
    MY_DAY.store(s.my_day, Ordering::Relaxed);
    ACTIONS.store(s.actions, Ordering::Relaxed);
    ISSUES.store(s.issues, Ordering::Relaxed);
    BOOKMARK_NOTES.store(s.bookmark_notes, Ordering::Relaxed);
    CODE_TOURS.store(s.code_tours, Ordering::Relaxed);
    i18n::set_language(language_in_use(&s.language));
    if let Ok(mut c) = CURRENT.write() {
        *c = Some(s.clone());
    }
}

/// The interface language for the `language` setting: empty follows the system's locale
/// (a Chinese Windows gets Chinese), English when that language is not offered.
pub fn language_in_use(setting: &str) -> &'static str {
    if let Some((code, _)) = i18n::LANGUAGES.iter().find(|(c, _)| c.eq_ignore_ascii_case(setting)) {
        return code;
    }
    i18n::for_locale(&platform::locale::ui_locale()).unwrap_or("en")
}

pub fn save(s: &Settings) -> std::io::Result<()> {
    let mut loaded = LOADED.lock().unwrap_or_else(|e| e.into_inner());
    save_at(&path(), s, &mut loaded)
}

/// Write `s` to the file `p`. Keys the file has and Litebrisk IDE does not know stay, and only the
/// keys whose value differs from `loaded` (what this process last read or wrote) are
/// written; then `loaded` becomes `s`.
fn save_at(p: &Path, s: &Settings, loaded: &mut Option<serde_json::Value>) -> std::io::Result<()> {
    let new = to_json(s);
    let mut merged = std::fs::read_to_string(p)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    if let (Some(m), Some(n)) = (merged.as_object_mut(), new.as_object()) {
        for (k, v) in n {
            if loaded.as_ref().and_then(|l| l.get(k)) != Some(v) {
                m.insert(k.clone(), v.clone());
            }
        }
    }
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    platform::fs::write_atomic(p, serde_json::to_string_pretty(&merged).unwrap_or_default().as_bytes())?;
    *loaded = Some(new);
    Ok(())
}

/// The settings as `settings.json` has them.
pub fn to_json(s: &Settings) -> serde_json::Value {
    serde_json::json!({
        "theme": s.theme,
        "editor_font": s.editor_font,
        "font_size": (s.font_size as f64 * 10.0).round() / 10.0,
        "line_spacing": (s.line_spacing as f64 * 10.0).round() / 10.0,
        "inlay_hints": s.inlay_hints,
        "ui_style": if s.floating { "floating" } else { "classic" },
        "tab_limit": s.tab_limit,
        "db_page_size": s.db_page_size,
        "tab_rows": s.tab_rows,
        "ui_font_size": (s.ui_font_size as f64 * 10.0).round() / 10.0,
        "ui_zoom": (s.ui_zoom as f64 * 100.0).round() / 100.0,
        "reformat_on_save": s.reformat_on_save,
        "optimize_imports_on_save": s.optimize_imports_on_save,
        "smooth_scrolling": s.smooth_scrolling,
        "caret_blinking": s.caret_blinking,
        "smooth_caret": s.smooth_caret,
        "sticky_lines": s.sticky_lines,
        "focus_mode": s.focus_mode,
        "taskbar_flash": s.taskbar_flash,
        "taskbar_progress": s.taskbar_progress,
        "taskbar_recent": s.taskbar_recent,
        "project_colors": s.project_colors,
        "vim_mode": s.vim_mode,
        "vim_clipboard": s.vim_clipboard,
        "vim_relative_numbers": s.vim_relative_numbers,
        "vim_escape": s.vim_escape.as_str(),
        "vim_ctrl_keys": s.vim_ctrl_keys,
        "show_whitespaces": s.show_whitespaces,
        "hide_secrets": s.hide_secrets,
        "csv_colors": s.csv_colors,
        "mermaid_diagrams": s.mermaid_diagrams,
        "documents_in_tabs": s.documents_in_tabs,
        "markdown_tables": s.markdown_tables,
        "translations_table": s.translations_table,
        "template_preview": s.template_preview,
        "picture_title": s.picture_title,
        "picture_numbers": s.picture_numbers,
        "picture_signature": s.picture_signature,
        "scrollbar": if s.scrollbar_map { "map" } else { "bar" },
        "scrollbar_map_width": s.scrollbar_map_width.as_str(),
        "power_saving": s.power_saving.as_str(),
        "animations": s.animations,
        "check_updates": s.check_updates,
        "biome_everywhere": s.biome_everywhere,
        "spell_check": s.spell_check,
        "python_plots": s.python_plots,
        "thread_stacks": s.thread_stacks,
        "crash_tests": s.crash_tests,
        "server_requests": s.server_requests,
        "run_help": s.run_help,
        "project_setup": s.project_setup,
        "welcome_back": s.welcome_back,
        "clipboard_links": s.clipboard_links,
        "repeat_failure": s.repeat_failure,
        "profile_hints": s.profile_hints,
        "memory_figure": s.memory_figure,
        "branch_tabs": s.branch_tabs,
        "undo_link": s.undo_link,
        "team_news": s.team_news,
        "celebrate_tests": s.celebrate_tests,
        "unreliable_tests": s.unreliable_tests,
        "shortcut_hints": s.shortcut_hints,
        "code_vision_usages": s.code_vision_usages,
        "complexity_hints": s.complexity_hints,
        "complexity_limit": s.complexity_limit,
        "env_names": s.env_names,
        "sql_in_strings": s.sql_in_strings,
        "openapi_mark": s.openapi_mark,
        "db_history": s.db_history,
        "db_console_bar": s.db_console_bar,
        "migrations": s.migrations,
        "package_versions": s.package_versions,
        "log_view": s.log_view,
        "format_offer": s.format_offer,
        "color_swatches": s.color_swatches,
        "cron_hints": s.cron_hints,
        "drop_data_code": s.drop_data_code,
        "debug_code_notice": s.debug_code_notice,
        "vulnerable_packages": s.vulnerable_packages,
        "config_files": s.config_files,
        "schema_hosts": s.schema_hosts,
        "docstring_format": s.docstring_format.as_str(),
        "docstring_params": s.docstring_params,
        "inspections": s.inspections.iter().map(|(code, l)| (code.clone(), l.as_str().into())).collect::<serde_json::Map<_, _>>(),
        "weak_problems": s.weak_problems,
        "rainbow_brackets": s.rainbow_brackets,
        "comment_marks": s.comment_marks,
        "line_problems": s.line_problems.as_str(),
        "line_blame": s.line_blame,
        "notebook_problems": s.notebook_problems,
        "type_ignores": s.type_ignores,
        "test_failures": s.test_failures,
        "explain_errors": s.explain_errors,
        "server_links": s.server_links,
        "sound_when_done": s.sound_when_done,
        "doc_commands": s.doc_commands,
        "language": s.language,
        "tool_button_order": s.tool_button_order,
        "hidden_tool_buttons": s.hidden_tool_buttons,
        "presentation_font_size": (s.presentation_font_size as f64 * 10.0).round() / 10.0,
        "shown_shortcuts": s.shown_shortcuts.as_str(),
        "my_day": s.my_day,
        "github_actions": s.actions,
        "github_issues": s.issues,
        "issue_branch": s.issue_branch,
        "bookmark_notes": s.bookmark_notes,
        "code_tours": s.code_tours,
        "soft_wrap_files": s.soft_wrap_files,
        "soft_wrap_indent": s.soft_wrap_indent,
        "soft_wrap_extra_indent": s.soft_wrap_extra_indent,
        "line_comment_first_column": s.line_comment_first_column,
        "line_comment_space": s.line_comment_space,
    })
}

/// Whether a new editor for `path` starts with Soft-Wrap on ("Soft-wrap these files").
pub fn soft_wrap_for(path: &std::path::Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    current().soft_wrap_files.split([';', ',']).map(|m| m.trim().to_lowercase()).filter(|m| !m.is_empty()).any(|m| mask_matches(&m, &name))
}

/// `*` (any run) and `?` (one char) in a file name mask.
fn mask_matches(mask: &str, name: &str) -> bool {
    fn go(m: &[char], n: &[char]) -> bool {
        match m.first() {
            None => n.is_empty(),
            Some('*') => (0..=n.len()).any(|i| go(&m[1..], &n[i..])),
            Some('?') => !n.is_empty() && go(&m[1..], &n[1..]),
            Some(c) => n.first() == Some(c) && go(&m[1..], &n[1..]),
        }
    }
    go(&mask.chars().collect::<Vec<_>>(), &name.chars().collect::<Vec<_>>())
}

pub fn soft_wrap_indent() -> bool {
    current().soft_wrap_indent
}

pub fn soft_wrap_extra_indent() -> usize {
    current().soft_wrap_extra_indent as usize
}

/// (line comment at first column, add a space after the comment mark).
pub fn line_comment_style() -> (bool, bool) {
    let s = current();
    (s.line_comment_first_column, s.line_comment_space)
}

/// Whether the theme in use is a light one.
pub fn is_light() -> bool {
    themes::active().light
}

/// The UI style setting (`theme::floating()` is what is in effect: LITEBRISK_IDE_DESIGN overrides it).
pub fn floating() -> bool {
    FLOATING.load(Ordering::Relaxed)
}

/// The UI scale: the UI font size against the default 13, times the IDE zoom. The editor
/// font has its own size and does not follow it.
pub fn ui_scale() -> f32 {
    let f = f32::from_bits(UI_FONT_SIZE.load(Ordering::Relaxed));
    let z = f32::from_bits(UI_ZOOM.load(Ordering::Relaxed));
    let f = if f > 0.0 { f } else { DEFAULT_UI_FONT_SIZE };
    let z = if z > 0.0 { z } else { 1.0 };
    f / DEFAULT_UI_FONT_SIZE * z
}

/// Zoom IDE: `delta` (±0.1 = ±10%) or back to 100% with `None`; saved.
/// Returns the new zoom.
pub fn zoom_ide(delta: Option<f32>) -> f32 {
    let mut s = current();
    s.ui_zoom = match delta {
        Some(d) => (((s.ui_zoom + d) * 10.0).round() / 10.0).clamp(MIN_UI_ZOOM, MAX_UI_ZOOM),
        None => 1.0,
    };
    apply(&s);
    let _ = save(&s);
    s.ui_zoom
}

/// Rows per page in database result grids.
pub fn db_page_size() -> usize {
    DB_PAGE_SIZE.load(Ordering::Relaxed) as usize
}

/// Change the database page size and save it.
pub fn set_db_page_size(n: u32) -> std::io::Result<()> {
    let mut s = current();
    s.db_page_size = n.clamp(MIN_DB_PAGE_SIZE, MAX_DB_PAGE_SIZE);
    apply(&s);
    save(&s)
}

pub fn tab_limit() -> usize {
    TAB_LIMIT.load(Ordering::Relaxed) as usize
}

pub fn tab_rows() -> bool {
    TAB_ROWS.load(Ordering::Relaxed)
}

pub fn smooth_scrolling() -> bool {
    SMOOTH_SCROLLING.load(Ordering::Relaxed)
}

pub fn caret_blinking() -> bool {
    CARET_BLINKING.load(Ordering::Relaxed)
}

pub fn smooth_caret() -> bool {
    SMOOTH_CARET.load(Ordering::Relaxed)
}

pub fn animations() -> bool {
    ANIMATIONS.load(Ordering::Relaxed) && !power_saving()
}

/// Whether to do less in the background now.
pub fn power_saving() -> bool {
    if on_battery() { &SAVES_ON_BATTERY } else { &SAVES_ON_MAINS }.load(Ordering::Relaxed)
}

pub fn on_battery() -> bool {
    ON_BATTERY.load(Ordering::Relaxed)
}

/// Told by the system (`platform::power`).
pub fn set_on_battery(yes: bool) {
    ON_BATTERY.store(yes, Ordering::Relaxed);
}

pub fn show_whitespaces() -> bool {
    SHOW_WHITESPACES.load(Ordering::Relaxed)
}

pub fn hide_secrets() -> bool {
    HIDE_SECRETS.load(Ordering::Relaxed)
}

pub fn csv_colors() -> bool {
    CSV_COLORS.load(Ordering::Relaxed)
}

pub fn mermaid_diagrams() -> bool {
    MERMAID_DIAGRAMS.load(Ordering::Relaxed)
}

pub fn markdown_tables() -> bool {
    MARKDOWN_TABLES.load(Ordering::Relaxed)
}

/// The editor's vertical scrollbar: None for a plain bar, or the map's width in px.
pub fn scrollbar_map() -> Option<f32> {
    let w = SCROLLBAR_MAP.load(Ordering::Relaxed);
    (w > 0).then_some(w as f32)
}

/// Vim mode is on. Its other options are read from [`current`] when they are needed.
pub fn vim_mode() -> bool {
    VIM_MODE.load(Ordering::Relaxed)
}

pub fn sticky_lines() -> bool {
    STICKY_LINES.load(Ordering::Relaxed)
}

pub fn focus_mode() -> bool {
    FOCUS_MODE.load(Ordering::Relaxed)
}

pub fn taskbar_flash() -> bool {
    TASKBAR_FLASH.load(Ordering::Relaxed)
}

pub fn taskbar_progress() -> bool {
    TASKBAR_PROGRESS.load(Ordering::Relaxed)
}

pub fn taskbar_recent() -> bool {
    TASKBAR_RECENT.load(Ordering::Relaxed)
}

pub fn project_colors() -> bool {
    PROJECT_COLORS.load(Ordering::Relaxed)
}

/// Lint and format with Biome also in projects without `biome.json`.
pub fn biome_everywhere() -> bool {
    BIOME_EVERYWHERE.load(Ordering::Relaxed)
}

/// Underline misspelled words in comments and strings.
pub fn spell_check() -> bool {
    SPELL_CHECK.load(Ordering::Relaxed)
}

/// A mark on tests that both passed and failed on the same code lately.
pub fn unreliable_tests() -> bool {
    UNRELIABLE_TESTS.load(Ordering::Relaxed)
}

/// A green wave over the summary of a test run that passed.
pub fn celebrate_tests() -> bool {
    CELEBRATE_TESTS.load(Ordering::Relaxed)
}

/// Code Vision: "N usages" above Python definitions.
pub fn code_vision_usages() -> bool {
    // Counting reads the files of the project.
    CODE_VISION_USAGES.load(Ordering::Relaxed) && !power_saving()
}

/// Over which cognitive complexity a function gets a hint; `None` when the hints are off.
pub fn complexity_limit() -> Option<u32> {
    Some(COMPLEXITY.load(Ordering::Relaxed)).filter(|n| *n > 0)
}

pub fn env_names() -> bool {
    ENV_NAMES.load(Ordering::Relaxed)
}

pub fn log_view() -> bool {
    LOG_VIEW.load(Ordering::Relaxed)
}
pub fn format_offer() -> bool {
    FORMAT_OFFER.load(Ordering::Relaxed)
}
pub fn sql_in_strings() -> bool {
    SQL_IN_STRINGS.load(Ordering::Relaxed)
}

pub fn openapi_mark() -> bool {
    OPENAPI_MARK.load(Ordering::Relaxed)
}

pub fn package_versions() -> bool {
    PACKAGE_VERSIONS.load(Ordering::Relaxed)
}

pub fn color_swatches() -> bool {
    COLOR_SWATCHES.load(Ordering::Relaxed)
}

pub fn cron_hints() -> bool {
    CRON_HINTS.load(Ordering::Relaxed)
}

pub fn drop_data_code() -> bool {
    DROP_DATA_CODE.load(Ordering::Relaxed)
}

pub fn debug_code_notice() -> bool {
    DEBUG_CODE_NOTICE.load(Ordering::Relaxed)
}

/// Ask osv.dev about known vulnerabilities of the project's packages.
pub fn vulnerable_packages() -> bool {
    VULNERABLE_PACKAGES.load(Ordering::Relaxed)
}

/// Check and complete Dockerfiles, compose files and other files with a known structure.
pub fn config_files() -> bool {
    CONFIG_FILES.load(Ordering::Relaxed)
}

pub fn docstring_format() -> DocstringFormat {
    DocstringFormat::ALL[DOCSTRING_FORMAT.load(Ordering::Relaxed) as usize % DocstringFormat::ALL.len()]
}

/// Mark documented parameters that do not match the function's.
pub fn docstring_params() -> bool {
    DOCSTRING_PARAMS.load(Ordering::Relaxed)
}

/// Weak warnings in the Problems window's lists.
pub fn weak_problems() -> bool {
    WEAK_PROBLEMS.load(Ordering::Relaxed)
}

/// Matching brackets coloured by nesting depth.
pub fn rainbow_brackets() -> bool {
    RAINBOW_BRACKETS.load(Ordering::Relaxed)
}

/// Comments that begin with `!`, `?`, TODO or FIXME in a colour of their own.
pub fn comment_marks() -> bool {
    COMMENT_MARKS.load(Ordering::Relaxed)
}

/// Which lines show their problem's text after the code.
pub fn line_problems() -> LineProblems {
    LineProblems::ALL[LINE_PROBLEMS.load(Ordering::Relaxed) as usize % LineProblems::ALL.len()]
}

/// Check the code of notebook cells with ty and Ruff.
pub fn notebook_problems() -> bool {
    NOTEBOOK_PROBLEMS.load(Ordering::Relaxed)
}

/// Whether comments for mypy and Pyright silence ty too.
pub fn type_ignores() -> bool {
    TYPE_IGNORES.load(Ordering::Relaxed)
}

/// Who changed the caret's line last, after the code.
pub fn line_blame() -> bool {
    LINE_BLAME.load(Ordering::Relaxed)
}

/// Offer to run a failed program or test again and stop where it failed.
pub fn repeat_failure() -> bool {
    REPEAT_FAILURE.load(Ordering::Relaxed)
}

/// The time of each function after its `def`, from the last profile.
pub fn profile_hints() -> bool {
    PROFILE_HINTS.load(Ordering::Relaxed)
}

/// How much memory the IDE and what it started use, in the status bar.
pub fn memory_figure() -> bool {
    MEMORY_FIGURE.load(Ordering::Relaxed)
}

/// Why a test failed, after the line of code it failed on.
pub fn test_failures() -> bool {
    TEST_FAILURES.load(Ordering::Relaxed)
}

/// Tools › Run: the likely cause of a traceback in plain words, under it.
pub fn explain_errors() -> bool {
    EXPLAIN_ERRORS.load(Ordering::Relaxed)
}

/// Tools › Run: "Open in Browser" when a run prints the address of a local server.
pub fn server_links() -> bool {
    SERVER_LINKS.load(Ordering::Relaxed)
}

/// Run marks on the shell commands of Markdown files.
pub fn doc_commands() -> bool {
    DOC_COMMANDS.load(Ordering::Relaxed)
}

pub fn inlay_hints() -> bool {
    INLAY_HINTS.load(Ordering::Relaxed)
}

/// Presentation Mode starts with the setting's font size, or ends.
pub fn present(on: bool) {
    let size = if on { current().presentation_font_size } else { 0. };
    PRESENTATION_SIZE.store(size.to_bits(), Ordering::Relaxed);
}

pub fn shown_shortcuts() -> ShownShortcuts {
    ShownShortcuts::ALL[SHOWN_SHORTCUTS.load(Ordering::Relaxed) as usize % 3]
}

pub fn my_day() -> bool {
    MY_DAY.load(Ordering::Relaxed)
}

pub fn actions() -> bool {
    ACTIONS.load(Ordering::Relaxed)
}

pub fn bookmark_notes() -> bool {
    BOOKMARK_NOTES.load(Ordering::Relaxed)
}

pub fn code_tours() -> bool {
    CODE_TOURS.load(Ordering::Relaxed)
}

pub fn issues() -> bool {
    ISSUES.load(Ordering::Relaxed)
}

pub fn font_size() -> f32 {
    let v = f32::from_bits(PRESENTATION_SIZE.load(Ordering::Relaxed));
    if v > 0.0 {
        return v;
    }
    let v = f32::from_bits(FONT_SIZE.load(Ordering::Relaxed));
    if v > 0.0 {
        v
    } else {
        DEFAULT_FONT_SIZE
    }
}

pub fn line_height() -> f32 {
    let sp = f32::from_bits(SPACING.load(Ordering::Relaxed));
    let sp = if sp > 0.0 { sp } else { 1.0 };
    (font_size() * LINE_FACTOR * sp).round().max(8.0)
}

pub fn editor_font() -> String {
    CURRENT.read().ok().and_then(|s| s.as_ref().map(|s| s.editor_font.clone())).unwrap_or_else(|| platform::fonts::mono().to_string())
}

/// Zoom all editors (not saved): `delta` points, or back
/// to the setting with `None`. In Presentation Mode the size of the mode changes.
pub fn zoom(delta: Option<f32>) -> f32 {
    let presenting = PRESENTATION_SIZE.load(Ordering::Relaxed) != 0;
    let size = match delta {
        Some(d) => (font_size() + d).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE),
        None if presenting => current().presentation_font_size,
        None => current().font_size,
    };
    if presenting {
        PRESENTATION_SIZE.store(size.to_bits(), Ordering::Relaxed);
        return size;
    }
    FONT_SIZE.store(size.to_bits(), Ordering::Relaxed);
    size
}

/// Monospaced fonts offered in Settings, in this order, when installed.
pub const FONT_CHOICES: &[&str] = &[
    "JetBrains Mono",
    "Cascadia Code",
    "Cascadia Mono",
    "Consolas",
    "Fira Code",
    "Source Code Pro",
    "Courier New",
    "Lucida Console",
    "Menlo",
    "DejaVu Sans Mono",
];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    /// `settings.json` in a new, empty folder.
    fn file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("litebrisk-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("settings.json")
    }

    fn json_of(p: &Path) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    fn cleanup(p: &Path) {
        if let Some(d) = p.parent() {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// Every setting away from its default.
    fn changed() -> Settings {
        Settings {
            theme: "nord".into(),
            editor_font: "JetBrains Mono".into(),
            font_size: 15.5,
            line_spacing: 1.2,
            inlay_hints: false,
            floating: true,
            tab_limit: 25,
            db_page_size: 1000,
            tab_rows: true,
            ui_font_size: 14.0,
            ui_zoom: 1.25,
            reformat_on_save: true,
            optimize_imports_on_save: true,
            smooth_scrolling: false,
            caret_blinking: false,
            smooth_caret: true,
            sticky_lines: false,
            focus_mode: true,
            taskbar_flash: false,
            taskbar_progress: false,
            taskbar_recent: false,
            project_colors: false,
            vim_mode: true,
            vim_clipboard: true,
            vim_relative_numbers: true,
            vim_escape: VimEscape::Jj,
            vim_ctrl_keys: false,
            show_whitespaces: true,
            hide_secrets: false,
            csv_colors: false,
            mermaid_diagrams: false,
            documents_in_tabs: false,
            markdown_tables: false,
            translations_table: false,
            template_preview: false,
            picture_title: false,
            picture_numbers: false,
            picture_signature: false,
            scrollbar_map: true,
            scrollbar_map_width: MapWidth::Wide,
            power_saving: PowerSaving::Off,
            soft_wrap_files: "*.md".into(),
            soft_wrap_indent: false,
            soft_wrap_extra_indent: 4,
            line_comment_first_column: false,
            line_comment_space: false,
            animations: false,
            check_updates: false,
            biome_everywhere: true,
            spell_check: false,
            python_plots: false,
            thread_stacks: false,
            crash_tests: false,
            server_requests: false,
            run_help: false,
            project_setup: false,
            welcome_back: false,
            clipboard_links: false,
            repeat_failure: false,
            profile_hints: false,
            memory_figure: true,
            branch_tabs: false,
            undo_link: false,
            team_news: false,
            celebrate_tests: false,
            unreliable_tests: false,
            shortcut_hints: false,
            code_vision_usages: false,
            complexity_hints: true,
            complexity_limit: 9,
            env_names: false,
            sql_in_strings: false,
            openapi_mark: false,
            db_history: false,
            db_console_bar: false,
            migrations: false,
            package_versions: false,
            log_view: false,
            format_offer: false,
            color_swatches: false,
            cron_hints: false,
            drop_data_code: false,
            debug_code_notice: false,
            vulnerable_packages: true,
            config_files: false,
            schema_hosts: vec!["json.example.org".into()],
            docstring_format: DocstringFormat::Numpy,
            docstring_params: true,
            inspections: [("E711".to_string(), InspectionLevel::Off), ("none-result".into(), InspectionLevel::Weak)].into(),
            weak_problems: false,
            rainbow_brackets: false,
            comment_marks: false,
            line_problems: LineProblems::Caret,
            line_blame: false,
            notebook_problems: false,
            type_ignores: false,
            test_failures: false,
            explain_errors: false,
            server_links: false,
            sound_when_done: true,
            doc_commands: false,
            language: "zh-CN".into(),
            tool_button_order: vec!["commit".into(), "project".into()],
            hidden_tool_buttons: vec!["todo".into()],
            presentation_font_size: 30.0,
            shown_shortcuts: ShownShortcuts::Always,
            my_day: false,
            actions: false,
            issues: false,
            issue_branch: "{user}/{number}".into(),
            bookmark_notes: false,
            code_tours: false,
        }
    }

    #[test]
    fn power_saving_turns_over() {
        use PowerSaving::*;
        for p in PowerSaving::ALL {
            assert_eq!(PowerSaving::parse(p.as_str()), Some(p));
            for battery in [false, true] {
                assert_ne!(p.turned(battery).saves(battery), p.saves(battery));
            }
        }
        // Turned on and off again it is automatic, as it was.
        assert_eq!((OnBattery.turned(false), On.turned(false)), (On, OnBattery));
        assert_eq!((OnBattery.turned(true), Off.turned(true)), (Off, OnBattery));
    }

    #[test]
    fn round_trip() {
        let p = file("round-trip");
        save_at(&p, &changed(), &mut None).unwrap();
        assert_eq!(read(&p), changed());
        save_at(&p, &Settings::default(), &mut None).unwrap();
        assert_eq!(read(&p), Settings::default());
        cleanup(&p);
    }

    /// The key names and value forms of `settings.json`: a change here makes Litebrisk IDE lose the
    /// settings users already have.
    #[test]
    fn file_format() {
        let p = file("format");
        let s = Settings { editor_font: "Consolas".into(), ..Settings::default() };
        save_at(&p, &s, &mut None).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.starts_with("{\n  \""), "{text}");
        let expected = json!({
            "theme": "dark",
            "editor_font": "Consolas",
            "font_size": 13.5,
            "line_spacing": 1.0,
            "inlay_hints": true,
            "ui_style": "classic",
            "tab_limit": 10,
            "db_page_size": 500,
            "tab_rows": false,
            "ui_font_size": 13.0,
            "ui_zoom": 1.0,
            "reformat_on_save": false,
            "optimize_imports_on_save": false,
            "smooth_scrolling": true,
            "caret_blinking": true,
            "smooth_caret": false,
            "sticky_lines": true,
            "focus_mode": false,
            "taskbar_flash": true,
            "taskbar_progress": true,
            "taskbar_recent": true,
            "project_colors": true,
            "vim_mode": false,
            "vim_clipboard": false,
            "vim_relative_numbers": false,
            "vim_escape": "",
            "vim_ctrl_keys": true,
            "show_whitespaces": false,
            "hide_secrets": true,
            "csv_colors": true,
            "mermaid_diagrams": true,
            "documents_in_tabs": true,
            "markdown_tables": true,
            "translations_table": true,
            "template_preview": true,
            "picture_title": true,
            "picture_numbers": true,
            "picture_signature": true,
            "scrollbar": "bar",
            "scrollbar_map_width": "medium",
            "power_saving": "on_battery",
            "animations": true,
            "check_updates": true,
            "biome_everywhere": false,
            "spell_check": true,
            "python_plots": true,
            "thread_stacks": true,
            "crash_tests": true,
            "server_requests": true,
            "run_help": true,
            "project_setup": true,
            "welcome_back": true,
            "clipboard_links": true,
            "repeat_failure": true,
            "profile_hints": true,
            "memory_figure": false,
            "branch_tabs": true,
            "undo_link": true,
            "team_news": true,
            "celebrate_tests": true,
            "unreliable_tests": true,
            "shortcut_hints": true,
            "code_vision_usages": true,
            "complexity_hints": false,
            "complexity_limit": 15,
            "env_names": true,
            "sql_in_strings": true,
            "openapi_mark": true,
            "db_history": true,
            "db_console_bar": true,
            "migrations": true,
            "package_versions": false,
            "log_view": true,
            "format_offer": true,
            "color_swatches": true,
            "cron_hints": true,
            "drop_data_code": true,
            "debug_code_notice": true,
            "vulnerable_packages": false,
            "config_files": true,
            "schema_hosts": [],
            "docstring_format": "auto",
            "docstring_params": false,
            "inspections": {},
            "weak_problems": true,
            "rainbow_brackets": true,
            "comment_marks": true,
            "line_problems": "all",
            "line_blame": true,
            "notebook_problems": true,
            "type_ignores": true,
            "test_failures": true,
            "explain_errors": true,
            "server_links": true,
            "sound_when_done": false,
            "doc_commands": true,
            "language": "",
            "tool_button_order": [],
            "hidden_tool_buttons": [],
            "presentation_font_size": 22.0,
            "shown_shortcuts": "presentation",
            "my_day": true,
            "github_actions": true,
            "github_issues": true,
            "issue_branch": "{number}-{title}",
            "bookmark_notes": true,
            "code_tours": true,
            "soft_wrap_files": "*.md; *.txt; *.rst; *.adoc",
            "soft_wrap_indent": true,
            "soft_wrap_extra_indent": 0,
            "line_comment_first_column": true,
            "line_comment_space": true,
        });
        assert_eq!(json_of(&p), expected);
        // An old file with a few keys: those are read, the rest are defaults; values out of
        // range are clamped.
        std::fs::write(&p, r#"{"theme": "light", "font_size": 99, "ui_style": "islands"}"#).unwrap();
        assert_eq!(read(&p), Settings { theme: "light".into(), font_size: MAX_FONT_SIZE, floating: true, ..Settings::default() });
        cleanup(&p);
    }

    /// Leaving Presentation Mode brings back the size from before, also a zoomed one, and
    /// nothing of the mode is saved.
    #[test]
    fn presentation_size_is_apart() {
        let s = Settings { presentation_font_size: 30.0, ..Settings::default() };
        apply(&s);
        zoom(None);
        zoom(Some(2.0));
        let before = font_size();
        present(true);
        assert_eq!(font_size(), 30.0);
        assert_eq!(zoom(Some(1.0)), 31.0);
        assert_eq!(zoom(None), 30.0);
        assert_eq!(current(), s);
        present(false);
        assert_eq!(font_size(), before);
        zoom(None);
    }

    #[test]
    fn unknown_keys_and_other_windows_changes_are_kept() {
        let p = file("merge");
        std::fs::write(&p, r#"{"theme": "light", "future_option": {"x": [1, 2]}}"#).unwrap();
        let s = read(&p);
        let mut loaded = Some(to_json(&s));
        // Another Litebrisk IDE window saves a font size meanwhile.
        let mut other = json_of(&p);
        other["font_size"] = json!(18.0);
        std::fs::write(&p, other.to_string()).unwrap();
        // This one changes only the tab rows.
        let saved = Settings { tab_rows: true, ..s };
        save_at(&p, &saved, &mut loaded).unwrap();
        let v = json_of(&p);
        assert_eq!(v["future_option"], json!({"x": [1, 2]}));
        assert_eq!(v["theme"], json!("light"));
        assert_eq!(v["font_size"], json!(18.0));
        assert_eq!(v["tab_rows"], json!(true));
        assert_eq!(loaded, Some(to_json(&saved)));
        cleanup(&p);
    }

    /// What 0.7 wrote still means the same two themes, and a theme of a newer version is not
    /// lost by saving something else.
    #[test]
    fn themes_of_other_versions() {
        assert_eq!((themes::THEMES[themes::index_of("dark")].light, themes::THEMES[themes::index_of("light")].light), (false, true));
        assert_eq!(themes::THEMES[0].id, DEFAULT_THEME);
        let p = file("theme");
        std::fs::write(&p, r#"{"theme": "from-the-future"}"#).unwrap();
        let s = read(&p);
        assert_eq!(themes::index_of(&s.theme), 0);
        save_at(&p, &Settings { tab_rows: true, ..s }, &mut None).unwrap();
        assert_eq!(json_of(&p)["theme"], json!("from-the-future"));
        cleanup(&p);
    }

    #[test]
    fn broken_file_is_kept_as_bak() {
        let p = file("broken");
        let broken = "{ \"theme\": \"light\", ";
        std::fs::write(&p, broken).unwrap();
        assert_eq!(read(&p), Settings::default());
        assert_eq!(std::fs::read_to_string(p.with_extension("json.bak")).unwrap(), broken);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), broken);
        // An empty file is not worth a copy.
        std::fs::remove_file(p.with_extension("json.bak")).unwrap();
        std::fs::write(&p, "  \n").unwrap();
        assert_eq!(read(&p), Settings::default());
        assert!(!p.with_extension("json.bak").exists());
        cleanup(&p);
    }
}
