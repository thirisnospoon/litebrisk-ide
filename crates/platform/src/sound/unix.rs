use super::Sound;
use std::process::Stdio;

const FREEDESKTOP: &str = "/usr/share/sounds/freedesktop/stereo";

/// The players to try in turn, with their arguments: macOS has its own; on Linux the desktop's
/// sound theme through whichever player is installed.
fn players(sound: Sound) -> Vec<(&'static str, Vec<String>)> {
    if cfg!(target_os = "macos") {
        let name = match sound {
            Sound::Done => "Glass",
            Sound::Failed => "Basso",
        };
        return vec![("/usr/bin/afplay", vec!["-v".into(), "0.5".into(), format!("/System/Library/Sounds/{name}.aiff")])];
    }
    let name = match sound {
        Sound::Done => "complete",
        Sound::Failed => "dialog-error",
    };
    let file = format!("{FREEDESKTOP}/{name}.oga");
    vec![("canberra-gtk-play", vec!["-i".into(), name.into()]), ("pw-play", vec![file.clone()]), ("paplay", vec![file])]
}

pub fn play(sound: Sound) -> Result<(), String> {
    for (program, args) in players(sound) {
        let run = crate::process::command(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        if run.is_ok_and(|s| s.success()) {
            return Ok(());
        }
    }
    Err("no program here plays the desktop's sounds".into())
}
