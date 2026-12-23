//! Short sounds the system already has: Litebrisk IDE brings no audio of its own.

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod sys;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    Done,
    Failed,
}

/// Plays `sound` at the volume the system gives its own. May take as long as the sound: not
/// for the UI thread. An error when this system has nothing to play it with.
pub fn play(sound: Sound) -> Result<(), String> {
    sys::play(sound)
}
