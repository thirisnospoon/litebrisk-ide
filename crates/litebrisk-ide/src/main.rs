//! Litebrisk IDE — a lightweight IDE.
//!
//! Usage: `litebrisk-ide [project-dir | file]`: a file opens in the window of its project when one
//! runs, else in a new window of its project folder; nothing reopens the last project.

#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

#[cfg(feature = "smoke")]
mod alloc_count;
mod ago;
mod archive_view;
mod api_view;
mod big_view;
mod clean_shot;
mod cli;
mod code_picture;
mod commit_guard;
mod crash;
mod cron_words;
mod chain_view;
mod csv_view;
mod data_view;
mod diff_view;
mod document_view;
mod editor;
#[cfg(feature = "smoke")]
mod fake_gh;
mod file_open;
mod folder_view;
mod graph_view;
mod remote_view;
mod grid_view;
mod history_view;
mod helper_python;
mod html_page;
mod hex_view;
mod http_view;
mod icons;
mod image_view;
mod keymap_store;
mod keys;
mod last_session;
mod links;
mod log_stderr;
mod markdown_view;
mod merge_view;
mod mermaid_view;
mod net_view;
mod notebook_view;
mod my_day;
mod paint_now;
mod picture_colors;
mod project_color;
mod recovery;
mod regex_code;
mod schemas;
mod scrollbar;
mod smoke;
mod stall;
mod taskbar;
mod template_sample;
mod template_view;
mod terminal_view;
mod theme;
mod translations_view;
mod table_compare_view;
mod tree_view;
mod ui_kit;
mod window_state;
mod workspace;

#[cfg(feature = "smoke")]
#[global_allocator]
static ALLOC: alloc_count::Counting = alloc_count::Counting;

use gpui::{App, AppContext, Application, TitlebarOptions, WindowOptions};
use std::path::PathBuf;
use workspace::Workspace;

fn main() {
    platform::process::harden_dll_search();
    // Before anything is read: this process may have administrator rights.
    if let Some(code) = platform::elevate::run_as_helper(&std::env::args_os().skip(1).collect::<Vec<_>>()) {
        std::process::exit(code);
    }
    #[cfg(feature = "smoke")]
    if let Some(code) = fake_gh::run() {
        std::process::exit(code);
    }
    #[cfg(feature = "smoke")]
    if smoke::on("LITEBRISK_IDE_SMOKE_SOAK") {
        alloc_count::start();
    }
    workspace::budget_probe::mark("main");
    log_stderr::install();
    if let Some(code) = cli::run(std::env::args().nth(1).as_deref()) {
        std::process::exit(code);
    }
    // Smokes keep their settings under `APPDATA`, which a smoke run points at a scratch
    // folder; the settings folder itself is in the home folder.
    if smoke::active() && std::env::var_os(platform::dirs::CONFIG_DIR_VAR).is_none() {
        if let Some(a) = std::env::var_os("APPDATA").filter(|a| !a.is_empty()) {
            std::env::set_var(platform::dirs::CONFIG_DIR_VAR, PathBuf::from(a).join(platform::dirs::NAME));
        }
    }
    // Smokes get a taskbar button of their own: the jump list of a copy in use stays as it is.
    if smoke::active() {
        if let Err(e) = platform::taskbar::separate_app("LitebriskIDE.Smoke") {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
    crash::install();
    // Brisk, the old name, kept its settings elsewhere: they move over once, before anything
    // reads them (the recent projects just below).
    if let Err(e) = platform::dirs::migrate_old_config() {
        eprintln!("cannot copy the settings of Brisk: {e}");
    }
    // Absolute, without the Windows verbatim prefix so paths display normally (a share stays
    // `\\server\share`, not the relative `UNC\server\share`).
    let clean = |p: PathBuf| platform::fs::canonicalize(&p);
    let light_root = workspace::light_ui::light_root();
    let arg = std::env::args_os().nth(1).map(PathBuf::from).map(clean);
    // The file to open in the project of the first argument.
    let within = std::env::args_os().nth(2).map(PathBuf::from).map(clean).filter(|f| f.is_file());
    // "Edit with Litebrisk IDE" and `litebrisk-ide file.py`: a window that already has the project takes it.
    if let Some(a) = arg.as_ref().filter(|_| !smoke::active()) {
        // The project's window is there already: it takes the file named after it, too.
        if within.as_ref().is_some_and(|f| platform::instance::hand_over(f)) || platform::instance::hand_over(a) {
            return;
        }
        // A file of no open project goes to the light window.
        if a.is_file() && platform::instance::hand_over_to(&light_root, a) {
            return;
        }
    }
    let (root, initial_file) = match arg {
        Some(f) if f.is_file() => {
            if let Err(e) = std::fs::create_dir_all(&light_root) {
                eprintln!("cannot create {}: {e}", light_root.display());
            }
            (light_root.clone(), Some(f))
        }
        Some(d) => (d, within),
        // Without an argument, reopen the last project; the current directory
        // otherwise, unless it is the home or install folder.
        None => {
            let root = match workspace::project_ui::recent_projects().into_iter().next() {
                Some(recent) => clean(recent),
                None => {
                    let home = platform::dirs::home();
                    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from));
                    let windows_dir = std::env::var_os("SystemRoot").map(PathBuf::from);
                    let root = workspace::project_ui::startup_root(
                        std::env::current_dir().ok().map(clean),
                        home.as_deref(),
                        exe_dir.as_deref(),
                        windows_dir.as_deref(),
                    );
                    let _ = std::fs::create_dir_all(&root);
                    root
                }
            };
            // The same project already open in a window: bring that window forward instead
            // of a second process on it.
            if !smoke::active() && platform::instance::hand_over(&root) {
                return;
            }
            (root, None)
        }
    };

    // The current folder was read above (a relative argument, the start folder). From here
    // on it is not the project's: Windows finds programs started by bare name there.
    platform::process::leave_current_dir();
    // Before anything below writes to the settings folder.
    let first_run = workspace::first_run_ui::wanted();
    if root == light_root {
        // One file from anywhere: nothing it names may run.
        platform::trust::set_restricted(true);
    } else {
        // Before the project joins the recent list, which the first trust check trusts.
        project::tidy_folder(&root);
        workspace::decide_trust(&root);
        workspace::project_ui::remember_project(&root);
        // Read while the window is being set up: Search Everywhere works as the project opens.
        workspace::project_ui::prefetch_symbols(&root);
    }
    // Smokes never reach the network: pip gets no index of its own, PyPI names only from a file.
    run::env::set_offline(smoke::active());
    settings::load();
    workspace::budget_probe::mark("settings");
    // Local History: old revisions and the over-budget oldest go, once per start, off the UI.
    std::thread::Builder::new()
        .name("local-history-cleanup".into())
        .spawn(|| {
            // The uninstaller deletes a settings folder only with this marker in it.
            platform::dirs::mark_config_dir();
            history::cleanup();
        })
        .ok();

    Application::new().with_assets(icons::Assets).run(move |cx: &mut App| {
        workspace::budget_probe::mark("app_run");
        // Children end with Litebrisk IDE (on Windows the job does it, also after a crash).
        cx.on_app_quit(|_| async { platform::process::end_all() }).detach();
        cx.on_app_quit(|_| {
            my_day::save();
            async {}
        })
        .detach();
        // Fonts shipped next to the exe (or in LITEBRISK_IDE_FONT_DIR): .ttf / .otf files are added to
        // the text system, so the UI does not depend on what Windows has installed.
        for dir in platform::fonts::extra_dirs() {
            let fonts: Vec<std::borrow::Cow<'static, [u8]>> = std::fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ttf") || x.eq_ignore_ascii_case("otf")))
                .filter_map(|p| std::fs::read(p).ok())
                .map(std::borrow::Cow::Owned)
                .collect();
            if !fonts.is_empty() {
                let _ = cx.text_system().add_fonts(fonts);
            }
        }
        workspace::budget_probe::mark("fonts");
        let window_bounds = window_state::initial(cx);
        let title = format!("{} - Litebrisk IDE", root.file_name().map(|n| n.to_string_lossy()).unwrap_or_default());
        let options = WindowOptions {
            window_bounds: Some(window_bounds),
            // On Windows the toolbar is the title bar: it drags the window
            // and carries the minimize, maximize and close buttons (`Workspace::render_toolbar`).
            titlebar: Some(TitlebarOptions { title: Some(title.into()), appears_transparent: cfg!(windows), ..Default::default() }),
            // WM_CLASS on X11 and the app id on Wayland: the menu entry's `StartupWMClass` and
            // the dock group windows by it (platform::install). Not used on Windows.
            app_id: Some("litebrisk-ide".into()),
            ..Default::default()
        };
        #[cfg(feature = "smoke")]
        let options = smoke::window_options(options);
        let handle = cx.open_window(options, |window, cx| cx.new(|cx| Workspace::new(root.clone(), window, cx))).expect("failed to open window");
        if first_run {
            let _ = handle.update(cx, |ws, window, cx| ws.first_run_after_frame(window, cx));
        }
        if let Some(f) = initial_file.clone() {
            let _ = handle.update(cx, |ws, window, cx| ws.open_file(&f, window, cx));
        }
        // Files and folders handed over by later launches (see platform::instance).
        if !smoke::active() {
            let (tx, mut rx) = futures::channel::mpsc::unbounded();
            platform::instance::serve(&root, move |r| {
                let _ = tx.unbounded_send(r);
            });
            cx.spawn(async move |cx| {
                use futures::StreamExt;
                while let Some(r) = rx.next().await {
                    let _ = handle.update(cx, |ws, window, cx| {
                        if let platform::instance::Request::Open(p) = &r {
                            ws.open_handed(p, window, cx);
                        }
                        window.activate_window();
                    });
                }
            })
            .detach();
        }
        #[cfg(feature = "smoke")]
        smoke::window_opened();
        workspace::budget_probe::mark("window_opened");
        cx.activate(true);
        stall::start(cx);
    });
}
