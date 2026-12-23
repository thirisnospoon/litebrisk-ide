//! Settings dialog (Ctrl+Alt+S): theme, smooth scrolling, the caret, sticky lines, editor font, font
//! size, line spacing, inlay hints, editor tabs, actions on save; font zoom
//! (Alt+Shift+. / Alt+Shift+, / Ctrl+wheel).

use super::Workspace;
use crate::theme::ui_px;
use crate::theme::Theme;
use crate::ui_kit::OneLine as _;
use gpui::prelude::*;
use gpui::{div, px, Context, Window};
use i18n::{tr, trf};
use keymap::Action;
use settings::{self as settings, Settings};

/// A control's `on_click` handler.
pub(super) type ClickHandler = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static>;

pub struct SettingsDialog {
    /// The settings when the dialog opened (Cancel goes back to them).
    orig: Settings,
    pub draft: Settings,
    /// Installed monospaced fonts we offer.
    fonts: Vec<String>,
    /// The control with the keyboard focus (Tab / Shift+Tab, or the last one clicked), as
    /// an index into `controls()`; it wears the focus ring.
    kb: Option<usize>,
    /// Typing goes to the "Soft-wrap these files" field.
    pub text_edit: Option<SetCtl>,
    /// The bottom left of the Language button, where its menu opens.
    lang_at: std::rc::Rc<std::cell::Cell<gpui::Point<gpui::Pixels>>>,
    theme_scroll: gpui::ScrollHandle,
    theme_bar: crate::scrollbar::BarState,
    pub startup: super::startup_ui::Draft,
    /// The bottom left of the Startup Tasks' Add button.
    startup_at: std::rc::Rc<std::cell::Cell<gpui::Point<gpui::Pixels>>>,
}

/// A Settings control, in Tab order; steppers carry their step (-1 / +1).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum SetCtl {
    /// The Language button: a menu of the system's language and `i18n::LANGUAGES`.
    Language,
    /// The grid of theme previews: the arrow keys move in it.
    Themes,
    ThemeFromPicture,
    Style(bool),
    UiSize(i8),
    Smooth,
    Blink,
    Slide,
    Sticky,
    BookmarkNotes,
    CodeTours,
    /// Editor › Scrollbar: a plain bar (false) or a map (true), and the map's width.
    Scrollbar(bool),
    MapWidth(u8),
    Font(usize),
    Size(i8),
    Spacing(i8),
    Inlay,
    CodeVision,
    Complexity,
    ComplexityLimit(i8),
    Brackets,
    CommentMarks,
    /// Problems at the end of the line: an index into `settings::LineProblems::ALL`.
    LineProblems(u8),
    LineBlame,
    NotebookProblems,
    ProfileHints,
    MemoryFigure,
    Animations,
    Celebrate,
    UnreliableTests,
    ShortcutHints,
    ProjectColors,
    PresentationSize(i8),
    /// An index into `settings::ShownShortcuts::ALL`.
    ShownShortcuts(u8),
    MyDay,
    Actions,
    Issues,
    IssueBranch,
    TaskbarFlash,
    TaskbarProgress,
    TaskbarRecent,
    Updates,
    Whitespace,
    Secrets,
    CsvColors,
    Mermaid,
    DocumentTabs,
    MdTables,
    TranslationsTable,
    TemplatePreview,
    Spell,
    Plots,
    RunHelp,
    ThreadStacks,
    ProjectSetup,
    WelcomeBack,
    ClipboardLinks,
    RepeatFailure,
    ExplainErrors,
    ServerLinks,
    SoundWhenDone,
    TestFailures,
    DocCommands,
    BranchTabs,
    UndoLink,
    TeamNews,
    EnvNames,
    SqlInStrings,
    DbHistory,
    DbConsoleBar,
    Migrations,
    PackageVersions,
    LogView,
    FormatOffer,
    ColorSwatches,
    CronHints,
    DropDataCode,
    DebugCodeNotice,
    ConfigFiles,
    /// Tools › Python Integrated Tools: an index into `settings::DocstringFormat::ALL`.
    DocstringFormat(u8),
    DocstringParams,
    VulnerablePackages,
    OpenApiMark,
    TabRows(bool),
    TabLimit(i8),
    WrapFiles,
    WrapIndent,
    WrapExtra(i8),
    CommentCol,
    CommentSpace,
    /// Editor › Vim, and its options, shown while it is on.
    Vim,
    VimEscape(u8),
    VimNumbers,
    VimClipboard,
    VimCtrl,
    /// Takes the startup task at this place off the list.
    StartupRemove(usize),
    StartupAdd,
    Biome,
    Deployment,
    Inspections,
    Reformat,
    Imports,
    Cancel,
    Ok,
}

impl SetCtl {
    /// A text field.
    fn is_text(self) -> bool {
        matches!(self, SetCtl::WrapFiles | SetCtl::IssueBranch)
    }
}

impl SettingsDialog {
    /// Every control, in the order Tab visits them (top to bottom, left to right).
    fn controls(&self) -> Vec<SetCtl> {
        use SetCtl::*;
        let mut v =
            [Language, Themes, ThemeFromPicture, Style(false), Style(true), UiSize(-1), UiSize(1), Animations, Celebrate, UnreliableTests, ProjectColors, MemoryFigure].to_vec();
        if platform::taskbar::SUPPORTED {
            v.extend([TaskbarFlash, TaskbarProgress, TaskbarRecent]);
        }
        v.push(ShortcutHints);
        v.extend((0..3).map(ShownShortcuts));
        v.extend([PresentationSize(-1), PresentationSize(1), MyDay, Updates, SoundWhenDone, Smooth, Scrollbar(false), Scrollbar(true)]);
        if settings::current().scrollbar_map {
            v.extend((0..3).map(MapWidth));
        }
        v.extend([Blink, Slide, Sticky, BookmarkNotes]);
        v.extend((0..self.fonts.len()).map(Font));
        v.extend([Size(-1), Size(1), Spacing(-1), Spacing(1), Inlay, CodeVision, Complexity, ComplexityLimit(-1), ComplexityLimit(1), EnvNames, SqlInStrings, OpenApiMark]);
        v.extend([DbHistory, DbConsoleBar, Migrations, PackageVersions, LogView, FormatOffer, ColorSwatches, CronHints, DropDataCode, ConfigFiles, Brackets, CommentMarks]);
        v.extend((0..3).map(LineProblems));
        v.extend([TestFailures, LineBlame, NotebookProblems, ProfileHints, DocCommands, Whitespace, Secrets, CsvColors, DocumentTabs, Mermaid, MdTables, TemplatePreview, TranslationsTable, Spell, TabRows(false), TabRows(true), TabLimit(-1), TabLimit(1)]);
        v.extend([WrapFiles, WrapIndent, WrapExtra(-1), WrapExtra(1), Vim]);
        if settings::vim_mode() {
            v.extend((0..3).map(VimEscape));
            v.extend([VimNumbers, VimClipboard, VimCtrl]);
        }
        v.extend([Inspections, CommentCol, CommentSpace, Deployment, Biome]);
        v.extend((0..settings::DocstringFormat::ALL.len() as u8).map(DocstringFormat));
        v.extend([DocstringParams, VulnerablePackages, Plots, RunHelp, ExplainErrors, ServerLinks, RepeatFailure, ThreadStacks]);
        v.extend((0..self.startup.names.len()).map(StartupRemove));
        v.extend([StartupAdd, ProjectSetup, WelcomeBack, ClipboardLinks]);
        v.extend([BranchTabs, UndoLink, TeamNews, DebugCodeNotice, Actions, Issues, IssueBranch, CodeTours, Reformat, Imports, Cancel, Ok]);
        v
    }

    /// The levels were saved by their own dialog: neither OK nor Cancel takes them back.
    pub(super) fn keep_inspections(&mut self, levels: &std::collections::BTreeMap<String, settings::InspectionLevel>) {
        self.draft.inspections = levels.clone();
        self.orig.inspections = levels.clone();
    }

    fn focused(&self) -> Option<SetCtl> {
        self.kb.and_then(|i| self.controls().get(i).copied())
    }
}

impl Workspace {
    pub(super) fn settings_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Settings => self.open_settings(window),
            Action::IncreaseFontSize | Action::DecreaseFontSize | Action::ResetFontSize => {
                let size = settings::zoom(match action {
                    Action::IncreaseFontSize => Some(1.0),
                    Action::DecreaseFontSize => Some(-1.0),
                    _ => None,
                });
                self.status = format!("Editor font size: {size}");
                window.refresh();
            }
            Action::ZoomInIde | Action::ZoomOutIde | Action::ResetIdeZoom => {
                let z = settings::zoom_ide(match action {
                    Action::ZoomInIde => Some(0.1),
                    Action::ZoomOutIde => Some(-0.1),
                    _ => None,
                });
                self.status = format!("IDE zoom: {:.0}%", z * 100.);
                window.refresh();
            }
            Action::QuickSwitchTheme => self.open_theme_switch(cx),
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn open_settings(&mut self, window: &mut Window) {
        let s = settings::current();
        let fonts = font_choices(&s.editor_font, window);
        let theme_scroll = gpui::ScrollHandle::new();
        super::theme_ui::grid_reveal(&s.theme, &theme_scroll);
        self.settings_dialog = Some(SettingsDialog {
            orig: s.clone(),
            draft: s,
            fonts,
            kb: None,
            text_edit: None,
            lang_at: Default::default(),
            theme_scroll,
            theme_bar: Default::default(),
            startup: self.startup_draft(),
            startup_at: Default::default(),
        });
    }

    /// Change the draft and show it at once.
    pub(super) fn settings_edit(&mut self, f: impl FnOnce(&mut Settings), window: &mut Window) {
        let Some(mut d) = self.settings_dialog.take() else { return };
        f(&mut d.draft);
        self.show_settings(&mut d.draft, window);
        self.settings_dialog = Some(d);
    }

    /// The action of a switch of this dialog: turns it over and says which way.
    pub(super) fn toggle_setting(&mut self, action: Action, flag: fn(&mut Settings) -> &mut bool, window: &mut Window) {
        let mut s = settings::current();
        let on = flag(&mut s);
        *on = !*on;
        let name = tr(action.info().title);
        self.status = if *on { trf("{setting}: on", &[("setting", name)]) } else { trf("{setting}: off", &[("setting", name)]) };
        self.keep_settings(&s, window);
    }

    fn settings_theme(&mut self, id: &'static str, window: &mut Window, _: &mut Context<Self>) {
        self.settings_edit(|s| s.theme = id.into(), window);
        if let Some(d) = self.settings_dialog.as_mut() {
            d.kb = d.controls().iter().position(|c| *c == SetCtl::Themes);
            d.text_edit = None;
        }
    }

    /// The theme that was just made is the dialog's choice.
    pub(super) fn settings_set_theme(&mut self, id: &str, window: &mut Window) {
        self.settings_edit(|s| s.theme = id.into(), window);
        if let Some(d) = &self.settings_dialog {
            super::theme_ui::grid_reveal(id, &d.theme_scroll);
        }
    }

    /// The theme `id` was deleted: Cancel must not bring it back, nor the settings file name it.
    pub(super) fn settings_forget_theme(&mut self, id: &str, instead: &str, window: &mut Window) {
        let Some(mut d) = self.settings_dialog.take() else { return };
        if d.draft.theme == id {
            d.draft.theme = instead.into();
            self.show_settings(&mut d.draft, window);
        }
        if d.orig.theme == id {
            d.orig.theme = instead.into();
            if let Err(e) = settings::save(&d.orig) {
                self.status = trf("Cannot save settings: {err}", &[("err", &e.to_string())]);
            }
        }
        self.settings_dialog = Some(d);
    }

    /// Brings the sizes of `s` within their limits and applies it, without saving.
    pub(super) fn show_settings(&mut self, s: &mut Settings, window: &mut Window) {
        s.font_size = s.font_size.clamp(settings::MIN_FONT_SIZE, settings::MAX_FONT_SIZE);
        s.ui_font_size = s.ui_font_size.clamp(settings::MIN_UI_FONT_SIZE, settings::MAX_UI_FONT_SIZE);
        s.line_spacing = (s.line_spacing.clamp(0.8, 2.0) * 10.0).round() / 10.0;
        settings::apply(s);
        // The Scratches root keeps its name in the tree; it follows a language switch.
        let scratch = super::scratch_ui::scratch_dir();
        if let Some(n) = self.tree.nodes.iter_mut().find(|n| n.parent.is_none() && n.path == scratch) {
            n.name = tr(super::scratch_ui::ROOT_NAME).into();
        }
        window.refresh();
    }

    pub(super) fn settings_close(&mut self, ok: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.settings_dialog.take() else { return };
        if ok {
            settings::apply(&d.draft);
            if let Err(e) = settings::save(&d.draft) {
                self.status = format!("Cannot save settings: {e}");
            }
            self.startup_save(&d.startup, cx);
            if d.draft.taskbar_recent != d.orig.taskbar_recent {
                self.update_taskbar_recent(cx);
            }
            let checks = |s: &Settings| [s.env_names, s.package_versions, s.config_files, s.docstring_params, s.vulnerable_packages];
            if checks(&d.draft) != checks(&d.orig) {
                self.relint_all(cx);
            }
            if (d.draft.complexity_hints, d.draft.complexity_limit) != (d.orig.complexity_hints, d.orig.complexity_limit) {
                self.relint_all(cx);
            }
            if d.draft.notebook_problems != d.orig.notebook_problems {
                self.check_notebooks(cx);
            }
        } else {
            settings::apply(&d.orig);
        }
        window.refresh();
        self.focus_editor(window, cx);
        cx.notify();
    }

    pub(super) fn settings_key(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        match k.key.as_str() {
            "escape" => self.settings_close(false, window, cx),
            // Enter is OK, unless Cancel has the focus.
            "enter" => {
                let cancel = self.settings_dialog.as_ref().is_some_and(|d| d.focused() == Some(SetCtl::Cancel));
                self.settings_close(!cancel, window, cx)
            }
            // The text fields: plain one-line ones.
            "backspace" if self.settings_dialog.as_ref().is_some_and(|d| d.text_edit.is_some()) => {
                self.settings_type(
                    |t| {
                        t.pop();
                    },
                    window,
                );
            }
            // Tab / Shift+Tab move the focus over the controls, Space presses the focused one.
            "tab" => {
                if let Some(d) = self.settings_dialog.as_mut() {
                    let n = d.controls().len();
                    d.kb = Some(match (d.kb, k.modifiers.shift) {
                        (None, false) => 0,
                        (None, true) => n - 1,
                        (Some(i), false) => (i + 1) % n,
                        (Some(i), true) => (i + n - 1) % n,
                    });
                    d.text_edit = d.focused().filter(|c| c.is_text());
                    if d.focused() == Some(SetCtl::ThemeFromPicture) {
                        super::theme_ui::grid_reveal_last(&d.theme_scroll);
                    }
                }
            }
            _ if self.settings_dialog.as_ref().is_some_and(|d| d.text_edit.is_some())
                && !k.modifiers.control
                && !k.modifiers.alt
                && crate::keys::typed_text(k).is_some() =>
            {
                let t = crate::keys::typed_text(k).unwrap_or_default().to_string();
                self.settings_type(|s| s.push_str(&t), window);
            }
            key @ ("up" | "down" | "left" | "right" | "home" | "end") => {
                let Some(d) = self.settings_dialog.as_ref().filter(|d| d.focused() == Some(SetCtl::Themes)) else { return };
                if let Some(id) = super::theme_ui::grid_step(&d.draft.theme, key) {
                    super::theme_ui::grid_reveal(id, &d.theme_scroll);
                    self.settings_theme(id, window, cx);
                }
            }
            "space" => {
                if let Some(c) = self.settings_dialog.as_ref().and_then(|d| d.focused()) {
                    self.settings_press(c, window, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// Changes the text field that is typed in.
    fn settings_type(&mut self, f: impl FnOnce(&mut String), window: &mut Window) {
        match self.settings_dialog.as_ref().and_then(|d| d.text_edit) {
            Some(SetCtl::IssueBranch) => self.settings_edit(|s| f(&mut s.issue_branch), window),
            Some(_) => self.settings_edit(|s| f(&mut s.soft_wrap_files), window),
            None => {}
        }
    }

    /// Press control `c` (a click, or Space when it has the focus).
    fn settings_press(&mut self, c: SetCtl, window: &mut Window, cx: &mut Context<Self>) {
        // Typing goes to a text field while it is the one pressed.
        if let Some(d) = self.settings_dialog.as_mut() {
            d.text_edit = Some(c).filter(|c| c.is_text());
        }
        match c {
            SetCtl::WrapFiles | SetCtl::IssueBranch | SetCtl::Themes => {}
            SetCtl::WrapIndent => self.settings_edit(|s| s.soft_wrap_indent = !s.soft_wrap_indent, window),
            SetCtl::WrapExtra(d) => self.settings_edit(|s| s.soft_wrap_extra_indent = (s.soft_wrap_extra_indent as i32 + d as i32).clamp(0, 16) as u32, window),
            SetCtl::CommentCol => self.settings_edit(|s| s.line_comment_first_column = !s.line_comment_first_column, window),
            SetCtl::CommentSpace => self.settings_edit(|s| s.line_comment_space = !s.line_comment_space, window),
            SetCtl::Deployment => self.open_deploy_config(window, cx),
            SetCtl::Inspections => self.open_inspections(window, cx),
            SetCtl::Language => self.language_menu(cx),
            SetCtl::ThemeFromPicture => return self.open_picture_theme(None, window, cx),
            SetCtl::PresentationSize(d) => self.settings_edit(
                |s| s.presentation_font_size = (s.presentation_font_size + d as f32).clamp(settings::MIN_FONT_SIZE, settings::MAX_FONT_SIZE),
                window,
            ),
            SetCtl::ShownShortcuts(i) => self.settings_edit(|s| s.shown_shortcuts = settings::ShownShortcuts::ALL[i as usize % 3], window),
            SetCtl::Actions => self.settings_edit(|s| s.actions = !s.actions, window),
            SetCtl::Issues => self.settings_edit(|s| s.issues = !s.issues, window),
            SetCtl::MyDay => self.settings_edit(|s| s.my_day = !s.my_day, window),
            SetCtl::Style(floating) => self.settings_edit(|s| s.floating = floating, window),
            SetCtl::UiSize(d) => self.settings_edit(|s| s.ui_font_size += d as f32, window),
            SetCtl::Font(i) => {
                let Some(n) = self.settings_dialog.as_ref().and_then(|d| d.fonts.get(i).cloned()) else { return };
                self.settings_edit(|s| s.editor_font = n, window)
            }
            SetCtl::Size(d) => self.settings_edit(|s| s.font_size += d as f32, window),
            SetCtl::Spacing(d) => self.settings_edit(|s| s.line_spacing += d as f32 * 0.1, window),
            SetCtl::Smooth => self.settings_edit(|s| s.smooth_scrolling = !s.smooth_scrolling, window),
            SetCtl::Blink => self.settings_edit(|s| s.caret_blinking = !s.caret_blinking, window),
            SetCtl::Slide => self.settings_edit(|s| s.smooth_caret = !s.smooth_caret, window),
            SetCtl::BookmarkNotes => self.settings_edit(|s| s.bookmark_notes = !s.bookmark_notes, window),
            SetCtl::CodeTours => self.settings_edit(|s| s.code_tours = !s.code_tours, window),
            SetCtl::Sticky => self.settings_edit(|s| s.sticky_lines = !s.sticky_lines, window),
            SetCtl::Scrollbar(map) => self.settings_edit(|s| s.scrollbar_map = map, window),
            SetCtl::MapWidth(i) => self.settings_edit(|s| s.scrollbar_map_width = settings::MapWidth::ALL[i as usize % 3], window),
            SetCtl::Vim => self.settings_edit(|s| s.vim_mode = !s.vim_mode, window),
            SetCtl::VimEscape(i) => self.settings_edit(|s| s.vim_escape = settings::VimEscape::ALL[i as usize % 3], window),
            SetCtl::VimNumbers => self.settings_edit(|s| s.vim_relative_numbers = !s.vim_relative_numbers, window),
            SetCtl::VimClipboard => self.settings_edit(|s| s.vim_clipboard = !s.vim_clipboard, window),
            SetCtl::VimCtrl => self.settings_edit(|s| s.vim_ctrl_keys = !s.vim_ctrl_keys, window),
            SetCtl::Whitespace => self.settings_edit(|s| s.show_whitespaces = !s.show_whitespaces, window),
            SetCtl::Secrets => self.settings_edit(|s| s.hide_secrets = !s.hide_secrets, window),
            SetCtl::CsvColors => self.settings_edit(|s| s.csv_colors = !s.csv_colors, window),
            SetCtl::Mermaid => self.settings_edit(|s| s.mermaid_diagrams = !s.mermaid_diagrams, window),
            SetCtl::DocumentTabs => self.settings_edit(|s| s.documents_in_tabs = !s.documents_in_tabs, window),
            SetCtl::MdTables => self.settings_edit(|s| s.markdown_tables = !s.markdown_tables, window),
            SetCtl::TranslationsTable => self.settings_edit(|s| s.translations_table = !s.translations_table, window),
            SetCtl::TemplatePreview => self.settings_edit(|s| s.template_preview = !s.template_preview, window),
            SetCtl::Spell => self.settings_edit(|s| s.spell_check = !s.spell_check, window),
            SetCtl::Inlay => self.settings_edit(|s| s.inlay_hints = !s.inlay_hints, window),
            SetCtl::CodeVision => self.settings_edit(|s| s.code_vision_usages = !s.code_vision_usages, window),
            SetCtl::Complexity => self.settings_edit(|s| s.complexity_hints = !s.complexity_hints, window),
            SetCtl::ComplexityLimit(d) => self.settings_edit(|s| s.complexity_limit = (s.complexity_limit as i32 + d as i32).clamp(1, 200) as u32, window),
            SetCtl::Brackets => self.settings_edit(|s| s.rainbow_brackets = !s.rainbow_brackets, window),
            SetCtl::CommentMarks => self.settings_edit(|s| s.comment_marks = !s.comment_marks, window),
            SetCtl::LineProblems(i) => self.settings_edit(|s| s.line_problems = settings::LineProblems::ALL[i as usize % 3], window),
            SetCtl::LineBlame => self.settings_edit(|s| s.line_blame = !s.line_blame, window),
            SetCtl::NotebookProblems => self.settings_edit(|s| s.notebook_problems = !s.notebook_problems, window),
            SetCtl::Animations => self.settings_edit(|s| s.animations = !s.animations, window),
            SetCtl::Celebrate => self.settings_edit(|s| s.celebrate_tests = !s.celebrate_tests, window),
            SetCtl::UnreliableTests => self.settings_edit(|s| s.unreliable_tests = !s.unreliable_tests, window),
            SetCtl::ShortcutHints => self.settings_edit(|s| s.shortcut_hints = !s.shortcut_hints, window),
            SetCtl::EnvNames => self.settings_edit(|s| s.env_names = !s.env_names, window),
            SetCtl::SqlInStrings => self.settings_edit(|s| s.sql_in_strings = !s.sql_in_strings, window),
            SetCtl::OpenApiMark => self.settings_edit(|s| s.openapi_mark = !s.openapi_mark, window),
            SetCtl::DbHistory => self.settings_edit(|s| s.db_history = !s.db_history, window),
            SetCtl::DbConsoleBar => self.settings_edit(|s| s.db_console_bar = !s.db_console_bar, window),
            SetCtl::Migrations => self.settings_edit(|s| s.migrations = !s.migrations, window),
            SetCtl::PackageVersions => self.settings_edit(|s| s.package_versions = !s.package_versions, window),
            SetCtl::LogView => self.settings_edit(|s| s.log_view = !s.log_view, window),
            SetCtl::FormatOffer => self.settings_edit(|s| s.format_offer = !s.format_offer, window),
            SetCtl::ColorSwatches => self.settings_edit(|s| s.color_swatches = !s.color_swatches, window),
            SetCtl::CronHints => self.settings_edit(|s| s.cron_hints = !s.cron_hints, window),
            SetCtl::DropDataCode => self.settings_edit(|s| s.drop_data_code = !s.drop_data_code, window),
            SetCtl::DebugCodeNotice => self.settings_edit(|s| s.debug_code_notice = !s.debug_code_notice, window),
            SetCtl::ConfigFiles => self.settings_edit(|s| s.config_files = !s.config_files, window),
            SetCtl::DocstringFormat(i) => {
                let all = settings::DocstringFormat::ALL;
                self.settings_edit(|s| s.docstring_format = all[i as usize % all.len()], window);
            }
            SetCtl::DocstringParams => self.settings_edit(|s| s.docstring_params = !s.docstring_params, window),
            SetCtl::VulnerablePackages => self.settings_edit(|s| s.vulnerable_packages = !s.vulnerable_packages, window),
            SetCtl::RunHelp => self.settings_edit(|s| s.run_help = !s.run_help, window),
            SetCtl::ThreadStacks => self.settings_edit(|s| s.thread_stacks = !s.thread_stacks, window),
            SetCtl::StartupRemove(i) => {
                if let Some(d) = self.settings_dialog.as_mut().filter(|d| i < d.startup.names.len()) {
                    d.startup.names.remove(i);
                }
            }
            SetCtl::StartupAdd => {
                if let Some(at) = self.settings_dialog.as_ref().map(|d| d.startup_at.get()) {
                    self.startup_add_menu(at, cx);
                }
            }
            SetCtl::ProjectSetup => self.settings_edit(|s| s.project_setup = !s.project_setup, window),
            SetCtl::WelcomeBack => self.settings_edit(|s| s.welcome_back = !s.welcome_back, window),
            SetCtl::ClipboardLinks => self.settings_edit(|s| s.clipboard_links = !s.clipboard_links, window),
            SetCtl::RepeatFailure => self.settings_edit(|s| s.repeat_failure = !s.repeat_failure, window),
            SetCtl::ProfileHints => self.settings_edit(|s| s.profile_hints = !s.profile_hints, window),
            SetCtl::MemoryFigure => self.settings_edit(|s| s.memory_figure = !s.memory_figure, window),
            SetCtl::BranchTabs => self.settings_edit(|s| s.branch_tabs = !s.branch_tabs, window),
            SetCtl::UndoLink => self.settings_edit(|s| s.undo_link = !s.undo_link, window),
            SetCtl::TeamNews => self.settings_edit(|s| s.team_news = !s.team_news, window),
            SetCtl::ProjectColors => self.settings_edit(|s| s.project_colors = !s.project_colors, window),
            SetCtl::ExplainErrors => self.settings_edit(|s| s.explain_errors = !s.explain_errors, window),
            SetCtl::ServerLinks => self.settings_edit(|s| s.server_links = !s.server_links, window),
            SetCtl::SoundWhenDone => self.settings_edit(|s| s.sound_when_done = !s.sound_when_done, window),
            SetCtl::TestFailures => self.settings_edit(|s| s.test_failures = !s.test_failures, window),
            SetCtl::DocCommands => self.settings_edit(|s| s.doc_commands = !s.doc_commands, window),
            SetCtl::TaskbarFlash => self.settings_edit(|s| s.taskbar_flash = !s.taskbar_flash, window),
            SetCtl::TaskbarProgress => self.settings_edit(|s| s.taskbar_progress = !s.taskbar_progress, window),
            SetCtl::TaskbarRecent => self.settings_edit(|s| s.taskbar_recent = !s.taskbar_recent, window),
            SetCtl::Updates => self.settings_edit(|s| s.check_updates = !s.check_updates, window),
            SetCtl::Biome => self.settings_edit(|s| s.biome_everywhere = !s.biome_everywhere, window),
            SetCtl::Plots => self.settings_edit(|s| s.python_plots = !s.python_plots, window),
            SetCtl::Reformat => self.settings_edit(|s| s.reformat_on_save = !s.reformat_on_save, window),
            SetCtl::Imports => self.settings_edit(|s| s.optimize_imports_on_save = !s.optimize_imports_on_save, window),
            SetCtl::TabRows(rows) => self.settings_edit(|s| s.tab_rows = rows, window),
            SetCtl::TabLimit(d) => self.settings_edit(|s| s.tab_limit = (s.tab_limit as f32 + d as f32).clamp(1., 100.) as u32, window),
            SetCtl::Cancel => return self.settings_close(false, window, cx),
            SetCtl::Ok => return self.settings_close(true, window, cx),
        }
        cx.notify();
    }

    /// A click on control `c`: it takes the focus (its ring shows) and is pressed.
    fn settings_click(c: SetCtl, cx: &mut Context<Self>) -> ClickHandler {
        Box::new(cx.listener(move |this, _: &gpui::ClickEvent, w, cx| {
            if let Some(d) = this.settings_dialog.as_mut() {
                d.kb = d.controls().iter().position(|x| *x == c);
            }
            this.settings_press(c, w, cx);
        }))
    }

    /// The Language menu under its button: System, then each language by its own name; the
    /// one chosen is checked.
    fn language_menu(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.settings_dialog.as_ref() else { return };
        let (at, entries) = (d.lang_at.get(), language_entries(&d.draft.language, |this, code, w| this.settings_edit(|s| s.language = code.into(), w)));
        self.open_menu(at, entries, cx);
    }

    pub(super) fn render_settings(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let d = self.settings_dialog.as_ref()?;
        let s = d.draft.clone();
        let focus = d.focused();
        let chip = |id: (&'static str, usize), on: bool, label: String, c: SetCtl| {
            crate::ui_kit::chip(id, label, on, focus == Some(c))
        };
        let row = |label: &'static str, value: gpui::AnyElement| {
            // The value takes the rest of the width, so a wrapping value (the fonts) grows the
            // row instead of running into the next one.
            // Rows do not shrink in the scrolling body: a shrunk row lets its value spill over
            // the next one.
            div()
                .flex_shrink_0()
                .min_h(ui_px(36.))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(div().w(px(110.)).flex_shrink_0().text_color(Theme::text_muted()).child(label))
                .child(div().flex_1().min_w_0().py(px(4.)).child(value))
        };
        // − value +
        let stepper = |id: &'static str, value: String, ctl: fn(i8) -> SetCtl, cx: &mut Context<Self>| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(chip((id, 0), false, "−".into(), ctl(-1)).on_click(Self::settings_click(ctl(-1), cx)))
                .child(div().w(px(44.)).flex().justify_center().child(value))
                .child(chip((id, 1), false, "+".into(), ctl(1)).on_click(Self::settings_click(ctl(1), cx)))
                .into_any_element()
        };
        // Two or more choices, one of them on.
        let choices = |id: &'static str, items: Vec<(String, bool, SetCtl)>, cx: &mut Context<Self>| {
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(6.))
                .children(items.into_iter().enumerate().map(|(i, (label, on, c))| chip((id, i), on, label, c).on_click(Self::settings_click(c, cx))))
        };
        let from_picture = chip(("set-theme-picture", 0), false, tr("Theme from Picture…").into(), SetCtl::ThemeFromPicture)
            .on_click(Self::settings_click(SetCtl::ThemeFromPicture, cx));
        // The space around it is for the focus ring.
        let from_picture = div().flex().flex_shrink_0().p(px(4.)).child(from_picture).into_any_element();
        let on_themes = focus == Some(SetCtl::Themes);
        let theme =
            super::theme_ui::theme_grid(&s.theme, on_themes, px(232.).into(), (&d.theme_scroll, &d.theme_bar), Self::settings_theme, Some(from_picture), cx).into_any_element();
        // UI style: the setting; LITEBRISK_IDE_DESIGN, when it names a style, wins (and says so).
        let forced = crate::theme::floating_override();
        let style = choices("set-style", vec![(tr("Classic").into(), !s.floating, SetCtl::Style(false)), (tr("Floating").into(), s.floating, SetCtl::Style(true))], cx)
            .when_some(forced, |d, on| {
                d.child(
                    div()
                        .pl(px(6.))
                        .text_size(ui_px(11.5))
                        .text_color(Theme::text_dim())
                        .child(format!("LITEBRISK_IDE_DESIGN sets {} for this run", if on { "Floating" } else { "Classic" })),
                )
            })
            .into_any_element();
        // Appearance › Language: a button with the language in use; it opens a menu of them.
        let languages = {
            let at = d.lang_at.clone();
            let name = language_label(&s.language);
            div()
                .flex()
                .child(
                    div()
                        .relative()
                        .child(chip(("set-language", 0), false, format!("{name}  \u{25be}"), SetCtl::Language).on_click(Self::settings_click(SetCtl::Language, cx)))
                        .child(
                            gpui::canvas(move |b, _, _| at.set(gpui::point(b.origin.x, b.origin.y + b.size.height + px(2.))), |_, _, _, _| {})
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full(),
                        ),
                )
                .into_any_element()
        };
        let fonts = div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .children(d.fonts.iter().enumerate().map(|(i, f)| {
                chip(("set-font", i), f.eq_ignore_ascii_case(&s.editor_font), f.clone(), SetCtl::Font(i))
                    .font_family(f.clone())
                    .on_click(Self::settings_click(SetCtl::Font(i), cx))
            }))
            .into_any_element();
        let size = stepper("set-size", format!("{}", s.font_size), SetCtl::Size, cx);
        let spacing = stepper("set-spacing", format!("{:.1}", s.line_spacing), SetCtl::Spacing, cx);
        let shown = settings::ShownShortcuts::ALL
            .iter()
            .enumerate()
            .map(|(i, w)| {
                let name = match w {
                    settings::ShownShortcuts::Off => tr("Off"),
                    settings::ShownShortcuts::Presentation => tr("In Presentation Mode"),
                    settings::ShownShortcuts::Always => tr("Always"),
                };
                (name.to_string(), s.shown_shortcuts == *w, SetCtl::ShownShortcuts(i as u8))
            })
            .collect();
        let shown = choices("set-shown-shortcuts", shown, cx).into_any_element();
        let presentation_size = stepper("set-presentation-size", format!("{}", s.presentation_font_size), SetCtl::PresentationSize, cx);
        let ui_size = stepper("set-ui-size", format!("{}", s.ui_font_size), SetCtl::UiSize, cx);
        let tab_limit = stepper("set-tab-limit", format!("{}", s.tab_limit), SetCtl::TabLimit, cx);
        let scrollbar = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(12.))
            .child(choices(
                "set-scrollbar",
                vec![(tr("Bar").into(), !s.scrollbar_map, SetCtl::Scrollbar(false)), (tr("Map").into(), s.scrollbar_map, SetCtl::Scrollbar(true))],
                cx,
            ))
            .when(s.scrollbar_map, |d| {
                let items = settings::MapWidth::ALL
                    .iter()
                    .enumerate()
                    .map(|(i, w)| {
                        let name = match w {
                            settings::MapWidth::Narrow => tr("Narrow"),
                            settings::MapWidth::Medium => tr("Medium"),
                            settings::MapWidth::Wide => tr("Wide"),
                        };
                        (name.to_string(), s.scrollbar_map_width == *w, SetCtl::MapWidth(i as u8))
                    })
                    .collect();
                d.child(choices("set-map-width", items, cx))
            })
            .into_any_element();
        let tab_rows = choices(
            "set-tab-rows",
            vec![(tr("One row").into(), !s.tab_rows, SetCtl::TabRows(false)), (tr("Multiple rows").into(), s.tab_rows, SetCtl::TabRows(true))],
            cx,
        )
        .into_any_element();
        let checkbox = |id: &'static str, on: bool, label: &'static str, note: &'static str, c: SetCtl, cx: &mut Context<Self>| {
            crate::ui_kit::checkbox(id, on, focus == Some(c), label, note).on_click(Self::settings_click(c, cx)).into_any_element()
        };
        let inlay = checkbox("set-inlay", s.inlay_hints, tr("Show inlay hints"), tr("(inferred types, parameter names)"), SetCtl::Inlay, cx);
        let vision = checkbox("set-vision", s.code_vision_usages, tr("Show usages"), tr("(\u{201c}N usages\u{201d} above Python definitions)"), SetCtl::CodeVision, cx);
        let complexity = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .child(checkbox("set-complexity", s.complexity_hints, tr("Mark complex functions"), tr("(with a cognitive complexity over)"), SetCtl::Complexity, cx))
            .child(stepper("set-complexity-limit", s.complexity_limit.to_string(), SetCtl::ComplexityLimit, cx))
            .into_any_element();
        let brackets = checkbox("set-brackets", s.rainbow_brackets, tr("Color brackets by nesting depth"), tr(""), SetCtl::Brackets, cx);
        let comment_marks =
            checkbox("set-comment-marks", s.comment_marks, tr("Color marked comments"), tr("(that begin with !, ?, TODO or FIXME)"), SetCtl::CommentMarks, cx);
        let line_blame =
            checkbox("set-line-blame", s.line_blame, tr("Show the author of the caret line"), tr("(who changed it last, when and why, from Git)"), SetCtl::LineBlame, cx);
        let notebook_problems =
            checkbox("set-notebook-problems", s.notebook_problems, tr("Check the code of cells"), tr("(problems from ty and Ruff, as in Python files)"), SetCtl::NotebookProblems, cx);
        let test_failures =
            checkbox("set-test-failures", s.test_failures, tr("Show why a test failed"), tr("(after the line it failed on)"), SetCtl::TestFailures, cx);
        let doc_commands = checkbox(
            "set-doc-commands",
            s.doc_commands,
            tr("Show run marks on shell commands"),
            tr("(in the code blocks of a README; nothing runs before you click)"),
            SetCtl::DocCommands,
            cx,
        );
        let line_problems = settings::LineProblems::ALL
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let name = match l {
                    settings::LineProblems::Off => tr("Off"),
                    settings::LineProblems::Caret => tr("Caret line only"),
                    settings::LineProblems::All => tr("All lines"),
                };
                (name.to_string(), s.line_problems == *l, SetCtl::LineProblems(i as u8))
            })
            .collect();
        let line_problems = choices("set-line-problems", line_problems, cx).into_any_element();
        let biome =
            checkbox("set-biome", s.biome_everywhere, tr("Use Biome without biome.json"), tr("(its recommended rules for JS, TS, CSS, JSON)"), SetCtl::Biome, cx);
        let reformat = checkbox("set-reformat", s.reformat_on_save, tr("Reformat code"), tr("(ruff for Python; Biome, Prettier or Litebrisk IDE for the rest)"),
            SetCtl::Reformat,
            cx,
        );
        let imports = checkbox("set-imports", s.optimize_imports_on_save, tr("Optimize imports"), tr("(ruff: unused, sorted)"), SetCtl::Imports, cx);
        let animations = checkbox("set-anim", s.animations, tr("Animate popups, dialogs and tool windows"), tr("(off: they appear at once)"), SetCtl::Animations, cx);
        let unreliable =
            checkbox("set-unreliable", s.unreliable_tests, tr("Mark unreliable tests"), tr("(passed and failed on the same code lately)"), SetCtl::UnreliableTests, cx);
        let celebrate = checkbox("set-celebrate", s.celebrate_tests, tr("Green wave when all tests pass"), tr("(once, over the test summary)"), SetCtl::Celebrate, cx);
        let hints = checkbox(
            "set-shortcut-hints",
            s.shortcut_hints,
            tr("Show the shortcut of what you click often"),
            tr("(a small balloon after the third click, at most one a day)"),
            SetCtl::ShortcutHints,
            cx,
        );
        let my_day = checkbox("set-my-day", s.my_day, tr("Count lines, tests, commits and time"), tr("(for Help › My Productivity; kept only on this computer)"), SetCtl::MyDay, cx);
        let env_names = checkbox(
            "set-env-names",
            s.env_names,
            tr("Check names against .env files"),
            tr("(completion, Go to Declaration, a warning; grey for names in a .env file that nothing reads)"),
            SetCtl::EnvNames,
            cx,
        );
        let database = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .py(px(4.))
            .child(checkbox("set-db-history", s.db_history, tr("Keep a history of queries"), tr("(on this computer, without passwords and hidden secrets)"), SetCtl::DbHistory, cx))
            .child(checkbox("set-db-console-bar", s.db_console_bar, tr("Buttons in query consoles"), tr("(run, explain, history)"), SetCtl::DbConsoleBar, cx))
            .child(checkbox("set-migrations", s.migrations, tr("Show migrations in Services"), tr("(Alembic and Django)"), SetCtl::Migrations, cx))
            .into_any_element();
        let sql_strings = checkbox(
            "set-sql-strings",
            s.sql_in_strings,
            tr("Treat queries in Python strings as SQL"),
            tr("(colors, completion and Run Query in Alt+Enter)"),
            SetCtl::SqlInStrings,
            cx,
        );
        let openapi = checkbox(
            "set-openapi-mark",
            s.openapi_mark,
            tr("Show an icon that makes requests in OpenAPI schemas"),
            tr("(in the gutter of JSON and YAML files)"),
            SetCtl::OpenApiMark,
            cx,
        );
        let versions = checkbox(
            "set-package-versions",
            s.package_versions,
            tr("Show newer package versions"),
            tr("(asks the package index about them)"),
            SetCtl::PackageVersions,
            cx,
        );
        let files = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .py(px(4.))
            .child(checkbox("set-log-view", s.log_view, tr("Log view for log files"), tr("(levels in color, filters, following new lines)"), SetCtl::LogView, cx))
            .child(checkbox("set-format-offer", s.format_offer, tr("Offer to format JSON that is on one line"), "", SetCtl::FormatOffer, cx))
            .into_any_element();
        let swatches = checkbox("set-swatches", s.color_swatches, tr("Show a swatch by color literals"), tr("(a click opens the color picker)"), SetCtl::ColorSwatches, cx);
        let cron = checkbox("set-cron", s.cron_hints, tr("Say cron expressions in words"), tr("(with the next run when the mouse is over it)"), SetCtl::CronHints, cx);
        let drop_data = checkbox("set-drop-data", s.drop_data_code, tr("Offer code that reads a dropped data file"), tr("(CSV, JSON, Excel, SQLite and others, in Python files)"), SetCtl::DropDataCode, cx);
        let debug_code =
            checkbox("set-debug-code", s.debug_code_notice, tr("Point out debugging code in a commit"), tr("(print(), breakpoint(), console.log() in the added lines)"), SetCtl::DebugCodeNotice, cx);
        let config_files = checkbox(
            "set-config-files",
            s.config_files,
            tr("Check configuration files"),
            tr("(Dockerfile, compose, GitHub workflows, pyproject.toml, package.json, files with a $schema)"),
            SetCtl::ConfigFiles,
            cx,
        );
        let docstring_format = settings::DocstringFormat::ALL
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let name = match f {
                    settings::DocstringFormat::Auto => tr("The project's"),
                    settings::DocstringFormat::Google => "Google",
                    settings::DocstringFormat::Numpy => "NumPy",
                    settings::DocstringFormat::Rest => "reStructuredText",
                    settings::DocstringFormat::Epytext => "Epytext",
                    settings::DocstringFormat::Plain => tr("Plain"),
                };
                (name.to_string(), s.docstring_format == *f, SetCtl::DocstringFormat(i as u8))
            })
            .collect();
        let docstring_format = choices("set-docstring-format", docstring_format, cx).into_any_element();
        let docstring_params = checkbox(
            "set-docstring-params",
            s.docstring_params,
            tr("Mark parameters that do not match"),
            tr("(documented ones that are gone, and ones left out)"),
            SetCtl::DocstringParams,
            cx,
        );
        let vulnerable = checkbox(
            "set-vulnerable-packages",
            s.vulnerable_packages,
            tr("Look for known vulnerabilities"),
            tr("(sends the names and versions of the project's packages to osv.dev)"),
            SetCtl::VulnerablePackages,
            cx,
        );
        let run_help = checkbox(
            "set-run-help",
            s.run_help,
            tr("Offer help when a run fails"),
            tr("(install a missing module, free a port that is in use)"),
            SetCtl::RunHelp,
            cx,
        );
        let threads = checkbox(
            "set-thread-stacks",
            s.thread_stacks,
            tr("Let running Python programs show their threads"),
            tr("(a small hook waits in the programs started here)"),
            SetCtl::ThreadStacks,
            cx,
        );
        let startup = {
            let at = d.startup_at.clone();
            let add = div()
                .relative()
                .child(chip(("set-startup-add", 0), false, format!("{}  \u{25be}", tr("Add")), SetCtl::StartupAdd).on_click(Self::settings_click(SetCtl::StartupAdd, cx)))
                .child(gpui::canvas(move |b, _, _| at.set(b.bottom_left()), |_, _, _, _| {}).absolute().size_full());
            let rows = self.startup_rows(&d.startup.names);
            let rows = rows.into_iter().enumerate().map(|(i, (label, c))| chip(("set-startup", i), false, label, c).on_click(Self::settings_click(c, cx)));
            div().flex().flex_wrap().items_center().gap(px(6.)).children(rows).child(add).into_any_element()
        };
        let setup = checkbox(
            "set-project-setup",
            s.project_setup,
            tr("Offer to set up a project without an environment"),
            tr("(environment, dependencies, run configurations)"),
            SetCtl::ProjectSetup,
            cx,
        );
        let welcome_back = checkbox(
            "set-welcome-back",
            s.welcome_back,
            tr("Show what I was doing after a break"),
            tr("(in the empty editor area)"),
            SetCtl::WelcomeBack,
            cx,
        );
        let links = checkbox(
            "set-clipboard-links",
            s.clipboard_links,
            tr("Offer to clone a repository whose link was copied"),
            tr("(reads the clipboard when no file is open)"),
            SetCtl::ClipboardLinks,
            cx,
        );
        let repeat_failure = checkbox(
            "set-repeat-failure",
            s.repeat_failure,
            tr("Offer to run again and stop at the failure"),
            tr("(after an exception in a Python run or test)"),
            SetCtl::RepeatFailure,
            cx,
        );
        let profile_hints = checkbox(
            "set-profile-hints",
            s.profile_hints,
            tr("Show the time of functions after Profile"),
            tr("(at their definitions, until the code changes)"),
            SetCtl::ProfileHints,
            cx,
        );
        let memory = checkbox(
            "set-memory-figure",
            s.memory_figure,
            tr("Show memory use in the status bar"),
            tr("(of Litebrisk IDE and what it started; a click lists them)"),
            SetCtl::MemoryFigure,
            cx,
        );
        let explain_errors = checkbox(
            "set-explain-errors",
            s.explain_errors,
            tr("Explain errors in plain words"),
            tr("(the likely cause of a traceback; built-in rules, nothing is sent)"),
            SetCtl::ExplainErrors,
            cx,
        );
        let server_links =
            checkbox("set-server-links", s.server_links, tr("Offer to open a server in the browser"), tr("(when a run prints its address)"), SetCtl::ServerLinks, cx);
        let sound = checkbox(
            "set-sound",
            s.sound_when_done,
            tr("Play a sound when a long run ends"),
            tr("(while another window is active; another sound for a failure)"),
            SetCtl::SoundWhenDone,
            cx,
        );
        let branch_tabs = checkbox("set-branch-tabs", s.branch_tabs, tr("Each branch has its own open tabs"), tr("(they come back with the branch, at the same places)"), SetCtl::BranchTabs, cx);
        let undo_link = checkbox("set-undo-link", s.undo_link, tr("Offer to undo a Git action"), tr("(a link in the notification after it)"), SetCtl::UndoLink, cx);
        let team_news = checkbox("set-team-news", s.team_news, tr("Show what others committed since my last work"), tr("(from what was fetched already)"), SetCtl::TeamNews, cx);
        let colors = checkbox("set-colors", s.project_colors, tr("A color for every project"), tr("(on its badge in the title bar)"), SetCtl::ProjectColors, cx);
        let taskbar = platform::taskbar::SUPPORTED.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .py(px(4.))
                .child(checkbox("set-tb-flash", s.taskbar_flash, tr("Flash when a long task ends"), tr("(while another window is active)"), SetCtl::TaskbarFlash, cx))
                .child(checkbox("set-tb-progress", s.taskbar_progress, tr("Show the progress of tests"), tr(""), SetCtl::TaskbarProgress, cx))
                .child(checkbox("set-tb-recent", s.taskbar_recent, tr("List recent projects in its menu"), tr("(right-click the button)"), SetCtl::TaskbarRecent, cx))
                .into_any_element()
        });
        let plots = checkbox("set-plots", s.python_plots, tr("Show plots in tool window"), tr("(matplotlib figures of runs and debug sessions)"), SetCtl::Plots, cx);
        let updates = checkbox("set-updates", s.check_updates, tr("Check for updates automatically"), tr("(every three hours, on GitHub)"), SetCtl::Updates, cx);
        let smooth = checkbox("set-smooth", s.smooth_scrolling, tr("Enable smooth scrolling"), tr(""), SetCtl::Smooth, cx);
        let caret = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .py(px(4.))
            .child(checkbox("set-blink", s.caret_blinking, tr("Caret blinking"), tr(""), SetCtl::Blink, cx))
            .child(checkbox("set-slide", s.smooth_caret, tr("Smooth caret movement"), tr("(the caret slides to its new place)"), SetCtl::Slide, cx))
            .into_any_element();
        let whitespace = checkbox("set-ws", s.show_whitespaces, tr("Show whitespaces"), tr("(· for spaces, → for tabs)"), SetCtl::Whitespace, cx);
        let secrets = checkbox("set-secrets", s.hide_secrets, tr("Hide secrets"), tr("(API keys, tokens and passwords are blurred until the caret moves into them)"), SetCtl::Secrets, cx);
        let csv = checkbox("set-csv", s.csv_colors, tr("Color the columns"), tr("(each column of a CSV or TSV file in its own color)"), SetCtl::CsvColors, cx);
        let mermaid = checkbox("set-mermaid", s.mermaid_diagrams, tr("Draw Mermaid diagrams"), tr("(in the Markdown preview; off: their source)"), SetCtl::Mermaid, cx);
        let documents = checkbox("set-documents", s.documents_in_tabs, tr("Open documents in a tab"), tr("(Excel, Word, PowerPoint, OpenDocument, RTF, Parquet)"), SetCtl::DocumentTabs, cx);
        let md_tables = checkbox("set-md-tables", s.markdown_tables, tr("Help with tables"), tr("(Tab and Enter move between cells, columns are lined up and have handles)"), SetCtl::MdTables, cx);
        let templates = checkbox("set-templates", s.template_preview, tr("Offer a preview"), tr("(Django and Jinja templates with sample data; for trusted projects)"), SetCtl::TemplatePreview, cx);
        let translations = checkbox("set-translations", s.translations_table, tr("Offer a table of all languages"), tr("(gettext, JSON, YAML, ARB, .properties)"), SetCtl::TranslationsTable, cx);
        let spell = checkbox("set-spell", s.spell_check, tr("Check spelling"), tr("(comments and strings, with the system's dictionaries)"), SetCtl::Spell, cx);
        let sticky = checkbox("set-sticky", s.sticky_lines, tr("Show sticky lines"), tr("(enclosing class and def headers stay on top)"), SetCtl::Sticky, cx);
        let notes = checkbox("set-bookmark-notes", s.bookmark_notes, tr("Show the description after the line"), tr("(its first line; the rest is in the Bookmarks window)"), SetCtl::BookmarkNotes, cx);
        let tours = checkbox("set-code-tours", s.code_tours, tr("Show code tours"), tr("(walks through the code in .tours, a step per place)"), SetCtl::CodeTours, cx);
        let text_box = |id: &'static str, text: &str, c: SetCtl, cx: &mut Context<Self>| {
            let editing = d.text_edit == Some(c);
            div()
                .id(id)
                .relative()
                .flex_1()
                .h(ui_px(26.))
                .px(px(8.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .border_1()
                .border_color(if editing { Theme::accent() } else { Theme::divider() })
                .bg(Theme::editor_bg())
                .cursor_text()
                .child(text.to_string())
                .when(editing, |x| x.child(div().w(px(1.5)).h(ui_px(15.)).bg(Theme::caret())))
                .when(focus == Some(c) && !editing, |x| x.child(crate::ui_kit::focus_ring(4., 0.)))
                .on_click(Self::settings_click(c, cx))
                .into_any_element()
        };
        let masks = text_box("set-wrap-files", &s.soft_wrap_files, SetCtl::WrapFiles, cx);
        let actions = checkbox("set-actions", s.actions, tr("Show Actions"), tr("(runs of workflows: a tab beside Pull Requests, marks at commits)"), SetCtl::Actions, cx);
        let issues = checkbox("set-issues", s.issues, tr("Show Issues"), tr("(a tab beside Pull Requests, Tasks & Contexts)"), SetCtl::Issues, cx);
        let issue_branch = text_box("set-issue-branch", &s.issue_branch, SetCtl::IssueBranch, cx);
        let wrap_indent = checkbox("set-wrap-indent", s.soft_wrap_indent, tr("Use original line's indent for wrapped parts"), tr(""), SetCtl::WrapIndent, cx);
        let wrap_extra = stepper("set-wrap-extra", format!("+{}", s.soft_wrap_extra_indent), SetCtl::WrapExtra, cx);
        let vim = checkbox("set-vim", s.vim_mode, tr("Vim mode"), tr("(the keys of Vim in code editors)"), SetCtl::Vim, cx);
        let vim_options = s.vim_mode.then(|| {
            let leave = settings::VimEscape::ALL
                .iter()
                .enumerate()
                .map(|(i, e)| {
                    let name = if *e == settings::VimEscape::Off { "Esc".to_string() } else { format!("Esc, {}", e.as_str()) };
                    (name, s.vim_escape == *e, SetCtl::VimEscape(i as u8))
                })
                .collect();
            let numbers = checkbox("set-vim-numbers", s.vim_relative_numbers, tr("Relative line numbers"), tr(""), SetCtl::VimNumbers, cx);
            let clip = checkbox("set-vim-clip", s.vim_clipboard, tr("Yank and put with the system clipboard"), tr("(off: \u{201c}+y and \u{201c}+p do)"), SetCtl::VimClipboard, cx);
            let note = tr("(in normal and visual mode Ctrl+A B D E F I O R U V W X Y ] are Vim's)");
            let ctrl = checkbox("set-vim-ctrl", s.vim_ctrl_keys, tr("Vim shortcuts with Ctrl"), note, SetCtl::VimCtrl, cx);
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(row(tr("Leave insert mode"), choices("set-vim-escape", leave, cx).into_any_element()))
                .child(row("", numbers))
                .child(row("", clip))
                .child(row("", ctrl))
        });
        let comment_col = checkbox("set-comment-col", s.line_comment_first_column, tr("Line comment at first column"), tr(""), SetCtl::CommentCol, cx);
        let comment_space = checkbox("set-comment-space", s.line_comment_space, tr("Add a space at line comment start"), tr(""), SetCtl::CommentSpace, cx);
        let preview = div()
            .mt(px(6.))
            .p(px(10.))
            .rounded(px(6.))
            .bg(Theme::editor_bg())
            .border_1()
            .border_color(Theme::divider())
            .font_family(s.editor_font.clone())
            .text_size(px(s.font_size))
            .line_height(px(settings::line_height()))
            .child(
                div()
                    .flex()
                    .child(div().text_color(Theme::syntax(syntax::Highlight::Keyword)).child("def "))
                    .child(div().text_color(Theme::syntax(syntax::Highlight::Function)).child("greet"))
                    .child(div().text_color(Theme::text()).child("(name):")),
            )
            .child(
                div()
                    .flex()
                    .child(div().text_color(Theme::syntax(syntax::Highlight::Keyword)).child("    return "))
                    .child(div().text_color(Theme::syntax(syntax::Highlight::String)).child("f\"Hello, {name}!\""))
                    .child(div().text_color(Theme::syntax(syntax::Highlight::Comment)).child("  # 0O1lI")),
            );
        let button = |id: &'static str, label: &'static str, primary: bool, c: SetCtl, cx: &mut Context<Self>| {
            crate::ui_kit::button(id, label, true, primary)
                .text_size(ui_px(13.))
                .px(px(14.))
                .when(focus == Some(c), |b| b.child(crate::ui_kit::focus_ring(crate::ui_kit::RADIUS, if primary { 3. } else { 0. })))
                .on_click(Self::settings_click(c, cx))
        };
        let deployment = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(div().min_w_0().one_line().child(self.deploy_config().map_or(tr("Not set up for this project").into(), |c| c.place())))
            .child(chip(("set-deployment", 0), false, tr("Configure…").into(), SetCtl::Deployment).on_click(Self::settings_click(SetCtl::Deployment, cx)))
            .into_any_element();
        let inspections = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(div().min_w_0().one_line().child(self.inspections_summary()))
            .child(chip(("set-inspections", 0), false, tr("Configure…").into(), SetCtl::Inspections).on_click(Self::settings_click(SetCtl::Inspections, cx)))
            .into_any_element();
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(70.))
                .occlude()
                .child(
                    div()
                        .id("settings-dialog")
                        .w(px(620.))
                        .max_w(gpui::relative(0.95))
                        .max_h(gpui::relative(0.86))
                        .flex()
                        .flex_col()
                        .bg(Theme::panel())
                        .border_1()
                        .border_color(Theme::divider())
                        .rounded(px(10.))
                        .map(crate::ui_kit::floating)
                        .text_size(ui_px(13.))
                        .text_color(Theme::text())
                        .child(div().font_weight(gpui::FontWeight::SEMIBOLD).px(px(16.)).pt(px(16.)).pb(px(8.)).child(tr("Settings")))
                        .child(
                            div()
                                .id("settings-body")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .px(px(16.))
                                .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).pb(px(2.)).child(tr("APPEARANCE")))
                                .child(row(tr("Language"), languages))
                                // The label stands at the top of the tall grid.
                                .child(row(tr("Theme"), theme).items_start())
                                .child(row(tr("UI style"), style))
                                .child(row(tr("UI font size"), ui_size))
                                .child(row(tr("Animations"), animations))
                                .child(row("", celebrate))
                                .child(row(tr("Test tree"), unreliable))
                                .child(row(tr("Project colors"), colors))
                                .child(row(tr("Memory use"), memory))
                                .when_some(taskbar, |d, t| d.child(row(tr("Taskbar button"), t)))
                                .child(row(tr("Shortcuts"), hints))
                                .child(row(tr("Pressed shortcuts"), shown))
                                .child(row(tr("Presentation size"), presentation_size))
                                .child(row(tr("My Productivity"), my_day))
                                .child(row(tr("Updates"), updates))
                                .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).pt(px(8.)).pb(px(2.)).child(tr("APPEARANCE & BEHAVIOR › NOTIFICATIONS")))
                                .child(row(tr("Sound"), sound))
                                .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).pt(px(8.)).pb(px(2.)).child(tr("EDITOR › GENERAL")))
                                .child(row(tr("Scrolling"), smooth))
                                .child(row(tr("Scrollbar"), scrollbar))
                                .child(row(tr("Caret"), caret))
                                .child(row(tr("Sticky lines"), sticky))
                                .child(row(tr("Bookmarks"), notes))
                                .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).pt(px(8.)).pb(px(2.)).child(tr("EDITOR › FONT")))
                                .child(row(tr("Font"), fonts))
                                .child(row(tr("Size"), size))
                                .child(row(tr("Line spacing"), spacing))
                                .child(preview)
                                .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).pt(px(8.)).pb(px(2.)).child(tr("EDITOR › APPEARANCE")))
                                .child(row(tr("Inlay hints"), inlay))
                                .child(row(tr("Code Vision"), vision))
                                .child(row("", complexity))
                                .child(row(tr("Environment"), env_names))
                                .child(row(tr("SQL"), sql_strings))
                                .child(row(tr("OpenAPI"), openapi))
                                .child(row(tr("Database"), database))
                                .child(row(tr("Dependencies"), versions))
                                .child(row(tr("Data files"), files))
                                .child(row(tr("Colors"), swatches))
                                .child(row(tr("Schedules"), cron))
                                .child(row(tr("Dropped files"), drop_data))
                                .child(row(tr("Configuration"), config_files))
                                .child(row(tr("Brackets"), brackets))
                                .child(row(tr("Comments"), comment_marks))
                                .child(row(tr("Inline problems"), line_problems))
                                .child(row(tr("Failed tests"), test_failures))
                                .child(row(tr("Git blame"), line_blame))
                                .child(row(tr("Notebooks"), notebook_problems))
                                .child(row(tr("Profiler"), profile_hints))
                                .child(row(tr("Markdown files"), doc_commands))
                                .child(row(tr("Whitespaces"), whitespace))
                                .child(row(tr("Secrets"), secrets))
                                .child(row(tr("CSV files"), csv))
                                .child(row(tr("Documents"), documents))
                                .child(row(tr("Diagrams"), mermaid))
                                .child(row(tr("Markdown"), md_tables))
                                .child(row(tr("Templates"), templates))
                                .child(row(tr("Translations"), translations))
                                .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).pt(px(8.)).pb(px(2.)).child(tr("EDITOR › NATURAL LANGUAGES")))
                                .child(row(tr("Spelling"), spell))
                                .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).pt(px(8.)).pb(px(2.)).child(tr("EDITOR › EDITOR TABS")))
                                .child(row(tr("Show tabs in"), tab_rows))
                                .child(row(tr("Tab limit"), tab_limit))
                                .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).pt(px(8.)).pb(px(2.)).child(tr("EDITOR › GENERAL › SOFT WRAPS")))
                                .child(row(tr("Soft-wrap files"), masks))
                                .child(row("", div().flex().flex_wrap().items_center().gap(px(12.)).child(wrap_indent).child(wrap_extra).into_any_element()))
                                .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).pt(px(8.)).pb(px(2.)).child(tr("EDITOR › VIM")))
                                .child(row("", vim))
                                .children(vim_options)
                                .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).pt(px(8.)).pb(px(2.)).child(tr("EDITOR › INSPECTIONS")))
                                .child(row(tr("Python"), inspections))
                                .child(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(Theme::text_dim())
                                        .pt(px(8.))
                                        .pb(px(2.))
                                        .child(tr("EDITOR › CODE STYLE › PYTHON › CODE GENERATION")),
                                )
                                .child(row(tr("Comment code"), comment_col))
                                .child(row("", comment_space))
                                .child(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(Theme::text_dim())
                                        .pt(px(8.))
                                        .pb(px(2.))
                                        .child(tr("BUILD, EXECUTION, DEPLOYMENT › DEPLOYMENT")),
                                )
                                .child(row(tr("Server"), deployment))
                                .child(
                                    div()
                                        .text_size(ui_px(11.))
                                        .text_color(Theme::text_dim())
                                        .pt(px(8.))
                                        .pb(px(2.))
                                        .child(tr("LANGUAGES & FRAMEWORKS › JAVASCRIPT › BIOME")),
                                )
                                .child(row("", biome))
                                .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).pt(px(8.)).pb(px(2.)).child(tr("TOOLS › PYTHON INTEGRATED TOOLS")))
                                .child(row(tr("Docstrings"), docstring_format))
                                .child(row("", docstring_params))
                                .child(row(tr("Packages"), vulnerable))
                                .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).pt(px(8.)).pb(px(2.)).child(tr("TOOLS › PYTHON PLOTS")))
                                .child(row("", plots))
                                .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).pt(px(8.)).pb(px(2.)).child(tr("TOOLS › RUN")))
                                .child(row("", run_help))
                                .child(row("", explain_errors))
                                .child(row("", server_links))
                                .child(row("", repeat_failure))
                                .child(row("", threads))
                                .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).pt(px(8.)).pb(px(2.)).child(tr("TOOLS › STARTUP TASKS")))
                                .child(row(tr("On open, run"), startup))
                                .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).pt(px(8.)).pb(px(2.)).child(tr("TOOLS › PROJECTS")))
                                .child(row("", setup))
                                .child(row("", welcome_back))
                                .child(row("", links))
                                .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).pt(px(8.)).pb(px(2.)).child(tr("VERSION CONTROL")))
                                .child(row("", branch_tabs))
                                .child(row("", undo_link))
                                .child(row("", team_news))
                                .child(row("", debug_code))
                                .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).pt(px(8.)).pb(px(2.)).child(tr("TOOLS › GITHUB")))
                                .child(row("", actions))
                                .child(row("", issues))
                                .child(row(tr("Branch of an issue"), issue_branch))
                                .child(row(tr("Code tours"), tours))
                                .child(div().text_size(ui_px(11.)).text_color(Theme::text_dim()).pt(px(8.)).pb(px(2.)).child(tr("TOOLS › ACTIONS ON SAVE")))
                                .child(row("", reformat))
                                .child(row("", imports)),
                        )
                        .child(
                            div()
                                .p(px(16.))
                                .pt(px(12.))
                                .border_t_1()
                                .border_color(Theme::divider())
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(ui_px(11.))
                                        .text_color(Theme::text_dim())
                                        .child(tr("Alt+Shift+. / Alt+Shift+, or Ctrl+wheel: zoom all editors")),
                                )
                                .child(button("set-cancel", tr("Cancel"), false, SetCtl::Cancel, cx))
                                .child(button("set-ok", tr("OK"), true, SetCtl::Ok, cx)),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Smoke hook (LITEBRISK_IDE_SMOKE_SETTINGS): the dialog, live preview, Cancel, OK, zoom.
    #[cfg(feature = "smoke")]
    pub(super) fn settings_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let show = || {
            let s = settings::current();
            format!(
                "theme={} font={} size={} spacing={} line_height={}",
                s.theme,
                s.editor_font,
                settings::font_size(),
                s.line_spacing,
                settings::line_height()
            )
        };
        eprintln!("smoke-settings: start -> {}", show());
        self.dispatch(Action::Settings, window, cx);
        if std::env::var_os("LITEBRISK_IDE_SMOKE_SETTINGS_HOLD").is_some() {
            eprintln!("smoke-settings: holding with the dialog open");
            return;
        }
        eprintln!("smoke-settings: dialog open={} fonts={:?}", self.settings_dialog.is_some(), self.settings_dialog.as_ref().map(|d| d.fonts.clone()));
        self.settings_edit(|s| s.theme = "light".into(), window);
        self.settings_edit(|s| s.font_size += 2.0, window);
        eprintln!("smoke-settings: light + size+2 (live) -> {} text color {:?}", show(), Theme::editor_bg());
        self.smoke_press("escape", window, cx);
        eprintln!("smoke-settings: escape -> open={} {}", self.settings_dialog.is_some(), show());
        self.dispatch(Action::Settings, window, cx);
        self.settings_edit(|s| s.inlay_hints = false, window);
        eprintln!("smoke-settings: inlay hints off (live) -> {}", settings::inlay_hints());
        self.settings_edit(|s| s.floating = true, window);
        eprintln!("smoke-settings: ui style floating (live) -> floating={}", crate::theme::floating());
        self.settings_edit(|s| (s.smooth_scrolling, s.caret_blinking, s.smooth_caret) = (false, false, true), window);
        eprintln!(
            "smoke-settings: smooth scrolling / caret blinking / smooth caret (live) -> {} {} {}",
            settings::smooth_scrolling(),
            settings::caret_blinking(),
            settings::smooth_caret()
        );
        self.smoke_press("escape", window, cx);
        eprintln!(
            "smoke-settings: escape -> inlay hints {} floating={} smooth scrolling {} caret blinking {} smooth caret {}",
            settings::inlay_hints(),
            crate::theme::floating(),
            settings::smooth_scrolling(),
            settings::caret_blinking(),
            settings::smooth_caret()
        );
        // Keyboard focus: Tab / Shift+Tab move the ring, Space presses the focused control,
        // Enter on Cancel cancels.
        self.dispatch(Action::Settings, window, cx);
        let theme0 = settings::current().theme;
        self.smoke_press("tab tab right", window, cx);
        let (at, theme) = (self.settings_dialog.as_ref().and_then(|d| d.focused()), settings::current().theme);
        self.smoke_press("shift-tab", window, cx);
        let back = self.settings_dialog.as_ref().and_then(|d| d.focused());
        self.smoke_press("shift-tab shift-tab", window, cx);
        let wrapped = self.settings_dialog.as_ref().and_then(|d| d.focused());
        self.smoke_press("enter", window, cx);
        eprintln!(
            "smoke-settings: tab tab right -> {at:?} theme {theme0}->{theme}; shift-tab -> {back:?}; twice more -> {wrapped:?}; Cancel+Enter -> open={} theme={}",
            self.settings_dialog.is_some(),
            settings::current().theme
        );
        self.dispatch(Action::Settings, window, cx);
        let font = self.settings_dialog.as_ref().and_then(|d| d.fonts.last().cloned()).unwrap_or_default();
        self.settings_edit(
            |s| {
                s.theme = "light".into();
                s.font_size = 15.0;
                s.line_spacing = 1.2;
                s.editor_font = font;
            },
            window,
        );
        self.smoke_press("enter", window, cx);
        let saved = std::fs::read_to_string(db::config_dir().join("settings.json")).unwrap_or_default();
        eprintln!("smoke-settings: OK -> {} saved={}", show(), saved.replace(['\n', ' '], ""));
        self.smoke_press("alt-shift-. alt-shift-.", window, cx);
        eprintln!("smoke-settings: alt-shift-. x2 -> size {}", settings::font_size());
        self.smoke_press("alt-shift-,", window, cx);
        eprintln!("smoke-settings: alt-shift-, -> size {}", settings::font_size());
        // The zoom survives editing another setting and Cancel.
        let zoomed = settings::font_size();
        self.dispatch(Action::Settings, window, cx);
        self.settings_edit(|s| s.inlay_hints = !s.inlay_hints, window);
        self.smoke_press("escape", window, cx);
        let kept = settings::font_size();
        eprintln!("smoke-settings: zoom {zoomed} after an edit and Cancel -> {kept}{}", if kept == zoomed { "" } else { " FAIL" });
        self.dispatch(Action::ResetFontSize, window, cx);
        eprintln!("smoke-settings: reset -> size {}", settings::font_size());
        // .editorconfig: indent from the config, trailing spaces and final newline on save.
        let dir = self.root.join("ec_smoke");
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(
            self.root.join(".editorconfig"),
            "root = true\n[*]\ninsert_final_newline = true\ntrim_trailing_whitespace = true\n[ec_smoke/*.py]\nindent_size = 2\nend_of_line = crlf\n",
        );
        let file = dir.join("ec.py");
        let _ = std::fs::write(&file, "def f():\n        return 1   \nx = 2   ");
        let detect = self.root.join("tabs.mk");
        let _ = std::fs::write(&detect, "all:\n\tcc a\n\tcc b\n");
        self.open_file(&detect, window, cx);
        let tab_label = self.active_editor().map(|e| e.read(cx).indent_label());
        self.open_file(&file, window, cx);
        if let Some(ed) = self.active_editor().cloned() {
            eprintln!("smoke-settings: editorconfig -> indent {:?}, tabs.mk detected {:?}", ed.read(cx).indent_label(), tab_label);
            ed.update(cx, |e, _| {
                let p = e.buffer.line_col_to_pos(2, 0);
                e.buffer.set_caret(p, false);
            });
            self.dispatch(Action::EditorTab, window, cx);
            ed.update(cx, |e, _| e.buffer.set_caret(0, false));
            self.dispatch(Action::SaveAll, window, cx);
            let disk = std::fs::read_to_string(&file).unwrap_or_default();
            eprintln!("smoke-settings: tab + save -> {disk:?}");
        }
        let _ = std::fs::remove_file(self.root.join(".editorconfig"));

        // Local History: revisions on open and save, diff, revert.
        if let Some(ed) = self.active_editor().cloned() {
            // Saves record their revision on the local-history thread: wait for both (the
            // UI thread may block here, the recording does not run on it).
            let wait_revisions = |want: usize| {
                let t0 = std::time::Instant::now();
                while history::revisions(&file).len() < want && t0.elapsed() < std::time::Duration::from_secs(5) {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                history::revisions(&file).len()
            };
            let before = wait_revisions(2);
            for line in ["y = 3\n", "z = 4\n"] {
                ed.update(cx, |e, _| {
                    let end = e.buffer.len_chars();
                    e.buffer.set_caret(end, false);
                    e.buffer.insert(line);
                });
                self.dispatch(Action::SaveAll, window, cx);
            }
            if wait_revisions(before + 2) < before + 2 {
                eprintln!("smoke-history: FAIL the two saves were not recorded within 5 s");
            }
            self.dispatch(Action::ShowLocalHistory, window, cx);
            let n = self.popup.as_ref().map(|p| p.items.len()).unwrap_or(0);
            eprintln!("smoke-history: popup -> {} ({n} revisions)", self.smoke_popup());
            let details: Vec<String> = self.popup.as_ref().map(|p| p.items.iter().map(|i| i.detail.clone()).collect()).unwrap_or_default();
            eprintln!("smoke-history: vs now -> {details:?}");
            self.smoke_press("down enter", window, cx);
            let tab = self.active.and_then(|i| match self.tabs.get(i) {
                Some(super::Tab::Diff(d)) => Some(d.read(cx).title.clone()),
                _ => None,
            });
            eprintln!("smoke-history: enter -> diff tab {tab:?}");
            self.open_file(&file, window, cx);
            self.dispatch(Action::ShowLocalHistory, window, cx);
            let last = n.saturating_sub(1);
            if let Some(p) = self.popup.as_mut() {
                p.selected = last;
            }
            self.smoke_press("ctrl-enter", window, cx);
            eprintln!("smoke-history: ctrl-enter on the oldest -> editor {:?} status {:?}", ed.read(cx).buffer.text(), self.status);
            self.dispatch(Action::Undo, window, cx);
            eprintln!("smoke-history: undo -> {:?}, revisions now {}", ed.read(cx).buffer.text(), history::revisions(&file).len());
        }
        let back = settings::load();
        eprintln!("smoke-settings: reloaded from disk -> theme={} size={}", back.theme, back.font_size);
        settings::apply(&Settings::default());
        let _ = settings::save(&Settings::default());
        eprintln!("smoke-settings: done");
        cx.quit();
    }
}

/// The monospaced fonts to offer: those of `FONT_CHOICES` that are installed, and `current`.
pub(super) fn font_choices(current: &str, window: &Window) -> Vec<String> {
    let installed = window.text_system().all_font_names();
    let mut fonts: Vec<String> = settings::FONT_CHOICES.iter().filter(|f| installed.iter().any(|i| i.eq_ignore_ascii_case(f))).map(|f| f.to_string()).collect();
    if !fonts.iter().any(|f| f.eq_ignore_ascii_case(current)) {
        fonts.insert(0, current.to_string());
    }
    fonts
}

/// The Language menu: System, then each language by its own name; `current` is checked.
pub(super) fn language_entries(current: &str, pick: fn(&mut Workspace, &'static str, &mut Window)) -> Vec<super::menu_ui::Entry> {
    let item = |label: String, code: &'static str| super::menu_ui::Entry::Item {
        label,
        shortcut: if current == code { "\u{2713}".into() } else { String::new() },
        enabled: true,
        run: std::rc::Rc::new(move |this: &mut Workspace, w: &mut Window, _: &mut Context<Workspace>| pick(this, code, w)),
    };
    let mut entries = vec![item(tr("System").to_string(), ""), super::menu_ui::Entry::Separator];
    entries.extend(i18n::LANGUAGES.iter().map(|(code, name)| item(name.to_string(), code)));
    entries
}

/// The Language button's text: the language's own name, or "System (<name>)".
pub(super) fn language_label(setting: &str) -> String {
    let name = |code: &str| i18n::LANGUAGES.iter().find(|(c, _)| *c == code).map_or("English", |(_, n)| *n);
    if setting.is_empty() {
        i18n::trf("System ({language})", &[("language", name(settings::language_in_use("")))])
    } else {
        name(setting).to_string()
    }
}
