//! The smoke tests and screenshot helpers of `docs/testing.md`: the environment names one, and
//! it starts once the window is up. Compiled only with the `smoke` feature.

use super::*;

mod actions;
mod adminsave;
mod ansi;
mod autoimport;
mod autotest;
mod bars;
mod big;
mod bigfile;
mod commit;
mod complete;
mod console_find;
mod data;
mod dataview;
mod browse;
mod changes;
mod debug_many;
mod edit;
mod encoding;
mod archive;
mod clean_shot;
mod power;
mod lightedit;
mod replace_files;
mod untitled;
mod edit2;
mod fastapi;
mod docs;
mod fileopen;
mod flood;
mod env_usages;
mod git;
mod gitflow;
mod gitwork;
mod gutter;
mod hang;
mod hub;
mod httpclient;
mod ide_settings;
mod insight;
mod intel;
mod jstest;
mod keymap;
mod latency;
mod layouts;
mod look;
mod map;
mod marks;
mod mdpreview;
mod membudget;
mod motion;
mod mouse;
mod multi;
mod node;
mod net;
mod notebook;
mod notes;
mod open;
mod osbar;
mod packages;
mod picker;
mod pin;
mod probe;
mod projmem;
mod pycon;
mod pyproj;
mod refactor;
mod reformat;
mod failure;
mod requests;
mod run_errors;
mod run_help;
mod run_insight;
mod run_term;
mod run_tpl;
mod scope;
mod scroll;
mod soak;
mod space;
mod squiggle;
mod ssh;
mod stacks;
mod startup;
mod stripe;
mod djtemplates;
mod live;
mod remote;
mod quality;
mod codework;
mod graphs;
mod safe_refactor;
mod script_cells;
mod script_form;
mod building;
mod test_costs;
mod together;
mod sql;
mod configs;
mod checks;
mod refine;
mod db_drivers;
mod db_live;
mod db_tools;
mod migrations;
mod first_run;
mod themes;
mod codehelp;
mod codetools;
mod file_view;
mod tool_strips;
mod test_runners;
mod test_view;
mod text_tools;
mod tour;
mod tours;
mod ts;
mod touches;
mod typing;
mod vcs;
mod vcs_dialogs;
mod vim;
mod vision;
mod w7;
mod w7_2;
mod web;
mod webapi;
mod web_css;
mod webnav;
mod whitespace;
mod secrets;
mod pyconfig;
mod drop;
mod newproj;
mod cliplink;
mod conda;
mod projsetup;
mod reqcheck;
mod welcomeback;
mod wsl;
pub(super) mod win_input;

/// Writes a script a smoke starts, or lets Git start.
fn write_script(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    std::fs::write(path, text)?;
    #[cfg(unix)]
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    Ok(())
}

/// Starts every smoke or helper the environment asks for. Each runs deferred, after the
/// workspace's own start-up work has been queued.
pub(super) fn schedule(window: &mut Window, cx: &mut Context<Workspace>) {
    if std::env::var_os("LITEBRISK_IDE_SMOKE_VISION").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.vision_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_TOUCHES").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.touches_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_AUTOTEST").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.autotest_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_SETTINGSZIP").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.settings_zip_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_NOTES").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.notes_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_TOURS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.tours_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_HUB").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.hub_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_LOOK").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.look_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_ENCODING").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.encoding_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_REPLACEFILES").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.replace_files_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_UNTITLED").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.untitled_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_LIGHTEDIT").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.lightedit_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_POWER").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.power_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_CLEANSHOT").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.clean_shot_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_ARCHIVE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.archive_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_ADMINSAVE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.adminsave_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_ZEN").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.zen_smoke(window, cx));
    }
    if let Some(f) = std::env::var_os("LITEBRISK_IDE_SMOKE_LINT") {
        let f = PathBuf::from(f);
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.lint_smoke(f, window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_TEMPLATES").is_some() {
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.templates_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_BARS").is_some() {
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.bars_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_GUTTER").is_some() {
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.gutter_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_MOUSE").is_some() {
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.mouse_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_W7").is_some() {
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.w7_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_REFACTOR").is_some() {
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.refactorings_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_SAFE_REFACTOR").is_some() {
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.safe_refactor_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_SCOPE").is_some() {
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.scope_smoke(window, cx));
    }
    if let Some(f) = std::env::var_os("LITEBRISK_IDE_SMOKE_BIG") {
        let f = PathBuf::from(f);
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.big_smoke(f, window, cx));
    }
    if let Some(f) = std::env::var_os("LITEBRISK_IDE_SMOKE_BIGFILE") {
        let f = PathBuf::from(f);
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.bigfile_smoke(f, window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_CSS").is_some() {
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.css_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_DATA").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.data_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_SEQCONV").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.texttools_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_PULLS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.pulls_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_PROJMEM").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.projmem_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_COMPLETE").is_some() {
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.complete_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_AUTOIMPORT").is_some() {
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.autoimport_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_INTEL").is_some() {
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.intel_smoke(window, cx));
    }
    if let Some(f) = std::env::var_os("LITEBRISK_IDE_SMOKE_LSP") {
        let f = PathBuf::from(f);
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.lsp_smoke(f, window, cx));
    }
    if let Some(f) = std::env::var_os("LITEBRISK_IDE_SMOKE_EDIT") {
        let f = PathBuf::from(f);
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.edit_smoke(f, window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_EDIT2").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.edit2_smoke(window, cx));
    }
    // Screenshot helpers: open files (a `;`-separated list) and/or the Settings dialog at start.
    if let Some(f) = std::env::var_os("LITEBRISK_IDE_OPEN_FILE") {
        let files: Vec<PathBuf> = std::env::split_paths(&f).collect();
        cx.defer_in(window, move |this: &mut Workspace, window, cx| {
            for f in &files {
                this.open_file(f, window, cx);
            }
        });
    }
    // Screenshot helper: the Structure window, with the caret on line N (1-based) of the file.
    if let Some(line) = std::env::var("LITEBRISK_IDE_OPEN_STRUCTURE").ok().and_then(|l| l.parse::<usize>().ok()) {
        cx.defer_in(window, move |this: &mut Workspace, window, cx| {
            this.toggle_left(LeftTool::Structure, window, cx);
            if let Some(ed) = this.active_editor().cloned() {
                ed.update(cx, |e, cx| e.go_to_line(line.saturating_sub(1), cx));
            }
        });
    }
    if std::env::var_os("LITEBRISK_IDE_OPEN_SETTINGS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| {
            this.open_settings(window);
            cx.notify();
        });
    }
    if let Some(f) = std::env::var_os("LITEBRISK_IDE_SMOKE_DATAVIEW") {
        let f = PathBuf::from(f);
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.dataview_smoke(f, window, cx));
    }
    if let Ok(spec) = std::env::var("LITEBRISK_IDE_SMOKE_BROWSER_DEBUG") {
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.browser_debug_smoke(spec, window, cx));
    }
    if let Some(f) = std::env::var_os("LITEBRISK_IDE_SMOKE_DEBUG") {
        let f = PathBuf::from(f);
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.debug_smoke(f, window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_SETPAGES").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.settings_pages_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_SETTINGS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.settings_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_ACTIONS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.actions_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_DISK").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.disk_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_UI").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.ui_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_RUNCFG").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.run_dialog_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_RUNMARKS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.run_marks_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_RUNTPL").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.run_tpl_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_TESTRUNNERS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.test_runners_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_STICKY").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.sticky_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_TEXTTOOLS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.text_tools_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_NEWPROJ").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.new_project_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_PROJSETUP").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.project_setup_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_CLIPLINK").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.clipboard_link_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_LAYOUTS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.layouts_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_STARTUP").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.startup_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_FAILURE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.failure_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_RUNINSIGHT").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.run_insight_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_STACKS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.stacks_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_REQCHECK").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.requirements_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_CONDA").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.conda_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_GITFLOW").is_some() {
        cx.defer_in(window, |this, window, cx| this.gitflow_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_GITWORK").is_some() {
        cx.defer_in(window, |this, window, cx| this.gitwork_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_WELCOMEBACK").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.welcome_back_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_STRIPS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.tool_strips_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_CODETOOLS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.codetools_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_CODEHELP").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.codehelp_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_CHANGES").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.changes_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_DEBUGMANY").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.debug_many_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_QUALITY").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.quality_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_CODEWORK").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.codework_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_FORM").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.script_form_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_BUILD").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.building_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_TESTTIMES").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.test_costs_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_TOGETHER").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.together_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_CELLS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.script_cells_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_LIVE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.live_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_BROWSE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.browse_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_REMOTE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.remote_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_DBDRIVERS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.db_drivers_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_DBLIVE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.db_live_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_DBTOOLS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.db_tools_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_MIGRATIONS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.migrations_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_SQL").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.sql_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_GRAPHS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.graphs_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_CONFIGS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.configs_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_CHECKS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.checks_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_REFINE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.refine_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_FILEVIEW").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.file_view_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_RUNHELP").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.run_help_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_RUNERRORS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.run_errors_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_OSBAR").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.osbar_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_THEMES").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.themes_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_FIRSTRUN").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.first_run_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_DJTEMPLATES").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.django_templates_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_DROP").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.drop_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_PYCONFIG").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.pyconfig_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_SECRETS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.secrets_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_WHITESPACE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.whitespace_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_SQUIGGLE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.squiggle_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_MAP").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.map_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_STRIPE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.stripe_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_PALETTE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.palette_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_MOTION").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.motion_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_FLOOD").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.flood_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_LATENCY").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.latency_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_ANSI").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.ansi_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_TESTVIEW").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.test_view_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_RUNTERM").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.run_term_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_PYCON").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.pycon_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_MULTI").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.multi_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_PIN").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.pin_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_MDPREVIEW").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.mdpreview_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_DOCS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.docs_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_FILEOPEN").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.fileopen_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_NOTEBOOK").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.notebook_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_HTTPCLIENT").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.httpclient_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_REQUESTS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.requests_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_NET").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.net_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_ENVUSAGES").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.env_usages_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_SERVICES").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.services_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_CONSOLEFIND").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.console_find_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_WEB").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.web_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_WEBAPI").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.webapi_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_BEFORE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.before_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_PROFILE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.profile_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_COVERAGE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.coverage_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_DEBUGPY_OFFER").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.debugpy_offer_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_COMPOUND").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.compound_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_ENVFILE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.envfile_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_TERMVENV").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.terminal_env_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_RUNANYTHING").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.run_anything_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_SPACE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.space_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_UPDATE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.update_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_NODE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.node_smoke(window, cx));
    }
    if let Ok(mode) = std::env::var("LITEBRISK_IDE_SMOKE_JSTEST") {
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.jstest_smoke(mode, window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_PROBE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.probe_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_REFORMAT").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.reformat_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_TS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.ts_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_PICKER").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.picker_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_TOUR").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.tour_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_KEYMAP").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.keymap_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_MARKS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.marks_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_SSH").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.ssh_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_WSL").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| match std::env::var("LITEBRISK_IDE_SMOKE_WSL").as_deref() {
            Ok("pip") => this.wsl_pip_smoke(window, cx),
            _ => this.wsl_smoke(window, cx),
        });
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_FASTAPI").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.fastapi_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_WEBNAV").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.webnav_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_INSIGHT").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.insight_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_VENV").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.venv_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_PYCONSOLE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.python_console_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_PKGQUEUE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.python_packages_queue_smoke(window, cx));
    }
    if let Ok(which) = std::env::var("LITEBRISK_IDE_SMOKE_PYPROJ") {
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.pyproj_smoke(which, window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_PACKAGES").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.python_packages_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_TODO").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.todo_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_OPEN").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.open_smoke(window, cx));
    } else if std::env::var_os("LITEBRISK_IDE_SMOKE_VIM").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.vim_smoke(window, cx));
    } else if std::env::var_os("LITEBRISK_IDE_SMOKE_TYPING").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.typing_smoke(window, cx));
    } else if crate::stall::frames_enabled() && std::env::var_os("LITEBRISK_IDE_SMOKE_BIGFILE").is_none() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.list_scroll_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_REBASE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.rebase_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_CLONE").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.clone_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_GITX").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.gitx_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_COMMIT").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.commit_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_VCS").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.vcs_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_RUNWIN").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.run_window_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_HANG").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.hang_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_SOAK").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.soak_smoke(window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_SMOKE_MEMBUDGET").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.membudget_smoke(window, cx));
    }
    if let Some(f) = std::env::var_os("LITEBRISK_IDE_SMOKE_RUN") {
        let f = PathBuf::from(f);
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.run_smoke(f, window, cx));
    }
    if let Some(sql) = std::env::var_os("LITEBRISK_IDE_SMOKE_DB") {
        let sql = sql.to_string_lossy().into_owned();
        cx.defer_in(window, move |this: &mut Workspace, window, cx| this.db_smoke(sql, window, cx));
    }
    if std::env::var_os("LITEBRISK_IDE_OPEN_TERMINAL").is_some() {
        cx.defer_in(window, |this: &mut Workspace, window, cx| this.toggle_terminal(window, cx));
    }
    // Smoke test hook: Find in Files for a query, then show results in the Find window.
    if let Some(q) = std::env::var_os("LITEBRISK_IDE_SMOKE_FIND") {
        let q = q.to_string_lossy().into_owned();
        cx.defer_in(window, move |this: &mut Workspace, window, cx| {
            this.find.set_query_for_smoke(&q);
            this.open_find(false, window, cx);
            let bg = cx.background_executor().clone();
            let t0 = Instant::now();
            cx.spawn_in(window, async move |this, cx| {
                for _ in 0..120 {
                    bg.timer(std::time::Duration::from_millis(250)).await;
                    let done = this.update(cx, |this, _| this.files.is_some() && this.find.idle()).unwrap_or(true);
                    if done {
                        break;
                    }
                }
                let _ = this.update_in(cx, |this, window, cx| {
                    eprintln!(
                        "smoke-find: {} (since start {:.1?}, files indexed {})",
                        this.find.summary(),
                        t0.elapsed(),
                        this.files.as_ref().map_or(0, |f| f.files.len())
                    );
                    this.dispatch_find_window_for_smoke(window, cx);
                });
            })
            .detach();
        });
    }
    // Smoke test hook: open a file and exercise the git windows (used by scripts, no UI driving).
    if let Some(f) = std::env::var_os("LITEBRISK_IDE_SMOKE_GIT") {
        let f = PathBuf::from(f);
        cx.defer_in(window, move |this: &mut Workspace, window, cx| {
            this.open_file(&f, window, cx);
            this.dispatch(Action::ToggleCommitWindow, window, cx);
            this.dispatch(Action::ToggleGitWindow, window, cx);
            this.focus_editor(window, cx);
            this.dispatch(Action::ShowDiff, window, cx);
            this.dispatch(Action::Branches, window, cx);
        });
    }
}
