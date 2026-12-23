//! The window's taskbar button ([`crate::taskbar`], `platform::taskbar`): it flashes when a
//! long task ends in the background, shows the progress of test runs and lists the recent
//! projects in its menu. The calls to the shell are made off the UI thread.

use super::project_ui::{forget_project, recent_projects};
use super::Workspace;
use crate::taskbar::{worth_flashing, TestCount, TestRuns};
use gpui::{Context, Window};
use i18n::tr;
use platform::sound::Sound;
use platform::taskbar::{self, Progress, WindowId};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::Mutex;
use std::time::Duration;

/// How long the result of a test run stays on the button of the active window.
const RESULT_SHOWN: Duration = Duration::from_secs(3);

pub(super) struct Taskbar {
    /// `None` where windows have no taskbar button to speak of.
    window: Option<WindowId>,
    tests: TestRuns,
    /// What the button shows; `None` when the last call failed, so nobody knows.
    shown: Option<Progress>,
    /// A call to the shell is under way: it takes the newest progress when it is done.
    drawing: bool,
    /// The last call failed: there is no taskbar, or Explorer is starting again. The next change
    /// tries again, and only the first failure in a row is logged.
    failing: bool,
    /// Counts the ends of test runs: the timer of an earlier one does nothing.
    ends: usize,
    /// How often the button flashed and what it showed.
    #[cfg(feature = "smoke")]
    pub flashes: usize,
    #[cfg(feature = "smoke")]
    pub sounds: Vec<Sound>,
    #[cfg(feature = "smoke")]
    pub drawn: Vec<Progress>,
}

impl Taskbar {
    pub fn new(window: &Window) -> Self {
        let id = HasWindowHandle::window_handle(window).ok().and_then(|h| match h.as_raw() {
            RawWindowHandle::Win32(w) => Some(w.hwnd.get()),
            _ => None,
        });
        Taskbar {
            window: id,
            tests: TestRuns::default(),
            shown: Some(Progress::None),
            drawing: false,
            failing: false,
            ends: 0,
            #[cfg(feature = "smoke")]
            flashes: 0,
            #[cfg(feature = "smoke")]
            sounds: Vec::new(),
            #[cfg(feature = "smoke")]
            drawn: Vec::new(),
        }
    }

    fn wanted(&self) -> Progress {
        if settings::taskbar_progress() {
            self.tests.progress()
        } else {
            Progress::None
        }
    }

    #[cfg(feature = "smoke")]
    pub fn failing(&self) -> bool {
        self.failing
    }
}

impl Workspace {
    /// A task that ran for `took` ended, and not because the user stopped it.
    pub(super) fn long_task_ended(&mut self, took: Duration) {
        let Some(window) = self.taskbar.window else { return };
        if worth_flashing(settings::taskbar_flash(), self.window_active, took) {
            taskbar::flash(window);
            #[cfg(feature = "smoke")]
            {
                self.taskbar.flashes += 1;
            }
        }
    }

    /// The sound for a run that took `took`, when the user is in another window meanwhile.
    pub(super) fn sound_when_done(&mut self, took: Duration, failed: bool, cx: &mut Context<Self>) {
        if !worth_flashing(settings::current().sound_when_done, self.window_active, took) {
            return;
        }
        let sound = if failed { Sound::Failed } else { Sound::Done };
        #[cfg(feature = "smoke")]
        self.taskbar.sounds.push(sound);
        // Smokes run on a machine somebody works at.
        if crate::smoke::active() {
            return;
        }
        cx.background_executor()
            .spawn(async move {
                if let Err(e) = platform::sound::play(sound) {
                    eprintln!("no sound for the finished run: {e}");
                }
            })
            .detach();
    }

    /// The test runs going on, by their tab.
    pub(super) fn tests_running(&mut self, now: &[(u64, TestCount)], cx: &mut Context<Self>) {
        self.taskbar.tests.running(now);
        self.draw_progress(cx);
    }

    /// A test run ended (`None`: the user stopped it). Its result stays for a moment, or until
    /// the user comes back to the window.
    pub(super) fn tests_ended(&mut self, tab: u64, count: Option<TestCount>, cx: &mut Context<Self>) {
        self.taskbar.tests.ended(tab, count);
        self.taskbar.ends += 1;
        let end = self.taskbar.ends;
        if self.window_active && self.taskbar.tests.over() {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(RESULT_SHOWN).await;
                let _ = this.update(cx, |this, cx| {
                    if this.taskbar.ends == end {
                        this.release_progress(cx);
                    }
                });
            })
            .detach();
        }
        self.draw_progress(cx);
    }

    /// The result of the last test run was seen.
    pub(super) fn release_progress(&mut self, cx: &mut Context<Self>) {
        self.taskbar.tests.release();
        self.draw_progress(cx);
    }

    /// Brings the button up to date, one call at a time: progress that changes faster than the
    /// shell takes it is skipped.
    fn draw_progress(&mut self, cx: &mut Context<Self>) {
        let t = &mut self.taskbar;
        let Some(window) = t.window else { return };
        if t.drawing || t.shown == Some(t.wanted()) {
            return;
        }
        t.drawing = true;
        cx.spawn(async move |this, cx| loop {
            let next = this.update(cx, |this, _| {
                let t = &mut this.taskbar;
                let next = t.wanted();
                t.drawing = t.shown != Some(next);
                t.drawing.then_some(next)
            });
            let Ok(Some(next)) = next else { return };
            let res = cx.background_executor().spawn(async move { taskbar::set_progress(window, next) }).await;
            let drawn = this.update(cx, |this, _| {
                let t = &mut this.taskbar;
                t.shown = res.is_ok().then_some(next);
                if let Err(e) = &res {
                    if !t.failing {
                        eprintln!("no progress on the taskbar button: {e}");
                    }
                    t.drawing = false;
                }
                t.failing = res.is_err();
                #[cfg(feature = "smoke")]
                if res.is_ok() {
                    t.drawn.push(next);
                }
                res.is_ok()
            });
            if !drawn.unwrap_or(false) {
                return;
            }
        })
        .detach();
    }

    /// Brings the recent projects in the button's menu up to date. Smokes leave it alone: they
    /// call [`publish_recent`] themselves.
    pub(super) fn update_taskbar_recent(&self, cx: &mut Context<Self>) {
        if !taskbar::SUPPORTED || crate::smoke::active() {
            return;
        }
        let heading = tr("Recent Projects").to_string();
        cx.background_executor()
            .spawn(async move {
                if let Err(e) = publish_recent(&heading) {
                    eprintln!("no recent projects in the taskbar button's menu: {e}");
                }
            })
            .detach();
    }
}

/// Writes the recent projects to the button's menu (or takes them out of it when the setting is
/// off), and forgets those the user removed from that menu.
pub(super) fn publish_recent(heading: &str) -> Result<(), String> {
    // The last of several callers must publish the newest list.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    if !settings::taskbar_recent() {
        return taskbar::clear_recent();
    }
    for p in taskbar::set_recent(heading, &taskbar::recent_rows(&recent_projects()))? {
        forget_project(&p);
    }
    Ok(())
}
