//! Power Save Mode: on battery, or when asked for, less is done in the background. Animations
//! stop (`settings::animations`), the disk is looked at and the code is checked less often,
//! the usages over functions are not counted, language servers that start get two threads, and
//! the indexes wait until a search needs them. The system tells when the battery takes over
//! (`platform::power`); nothing asks it.

use super::Workspace;
use gpui::Context;
use i18n::{tr, trf};
use std::time::Duration;

/// Between looks at the disk, and before a check of the code, while power is saved.
const DISK: Duration = Duration::from_secs(6);
const LINT: Duration = Duration::from_millis(1500);
const SERVER_THREADS: usize = 2;

/// The longer of `usual` and what saving power asks for.
pub(super) fn disk_pause(usual: Duration) -> Duration {
    if settings::power_saving() { usual.max(DISK) } else { usual }
}

/// A check asked for at once stays so.
pub(super) fn lint_delay(usual: Duration) -> Duration {
    if settings::power_saving() && !usual.is_zero() { usual.max(LINT) } else { usual }
}

impl Workspace {
    /// Follows the battery for as long as the window lives.
    pub(super) fn watch_power(&mut self, cx: &mut Context<Self>) {
        self.comfort.saves_power = settings::power_saving();
        lsp::limit_threads(if self.comfort.saves_power { SERVER_THREADS } else { 0 });
        // A smoke does the same on battery and on the mains.
        if crate::smoke::active() {
            return;
        }
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        platform::power::watch(move |on_battery| {
            // The window is gone when nobody listens.
            let _ = tx.unbounded_send(on_battery);
        });
        cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            while let Some(on_battery) = rx.next().await {
                if this.update(cx, |this, cx| this.power_source(on_battery, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn power_source(&mut self, on_battery: bool, cx: &mut Context<Self>) {
        settings::set_on_battery(on_battery);
        self.power_changed(cx);
    }

    /// After the setting or the source may have changed.
    pub(super) fn power_changed(&mut self, cx: &mut Context<Self>) {
        let now = settings::power_saving();
        if std::mem::replace(&mut self.comfort.saves_power, now) == now {
            return;
        }
        lsp::limit_threads(if now { SERVER_THREADS } else { 0 });
        self.status = if now { tr("Power Save Mode is on: fewer background checks") } else { tr("Power Save Mode is off") }.into();
        if !now {
            // What waited.
            self.ensure_symbols(cx);
        }
        // The counts of usages go away or come back.
        self.code_vision_saved(cx);
        cx.notify();
    }

    pub(super) fn toggle_power_saving(&mut self, cx: &mut Context<Self>) {
        let mut s = settings::current();
        s.power_saving = s.power_saving.turned(settings::on_battery());
        settings::apply(&s);
        self.power_changed(cx);
        if let Err(e) = settings::save(&s) {
            self.status = trf("Cannot save the settings: {error}", &[("error", &e.to_string())]);
        }
    }

    /// The indexes after a change of the files: at once, or while power is saved, when a
    /// search or an import needs them.
    pub(super) fn index_in_background(&mut self, cx: &mut Context<Self>) {
        if !settings::power_saving() {
            self.ensure_symbols(cx);
        }
    }
}
