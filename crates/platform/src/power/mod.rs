//! Whether the computer runs on its battery, told by the system when it changes: nothing is
//! asked in between, so a laptop that rests stays at rest.

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod sys;

use std::sync::OnceLock;

type Told = Box<dyn Fn(bool) + Send + Sync>;

static TOLD: OnceLock<Told> = OnceLock::new();

/// Calls `f` from another thread with whether the computer runs on its battery: soon after
/// this, and at every change. Once for the program; a second call does nothing. Where the
/// system does not tell (a virtual machine, macOS), `f` may never be called.
pub fn watch(f: impl Fn(bool) + Send + Sync + 'static) {
    if TOLD.set(Box::new(f)).is_ok() {
        sys::watch();
    }
}

fn tell(on_battery: bool) {
    if let Some(f) = TOLD.get() {
        f(on_battery);
    }
}
