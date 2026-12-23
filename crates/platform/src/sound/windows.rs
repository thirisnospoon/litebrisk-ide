use super::Sound;
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONASTERISK, MB_ICONHAND};

/// The sounds of the user's own sound scheme (silent when the scheme has none).
pub fn play(sound: Sound) -> Result<(), String> {
    let kind = match sound {
        Sound::Done => MB_ICONASTERISK,
        Sound::Failed => MB_ICONHAND,
    };
    // SAFETY: takes a number; the sound is played by the system after the call.
    if unsafe { MessageBeep(kind) } == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(())
}
