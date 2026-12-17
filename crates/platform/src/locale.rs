//! The user's interface locale (`zh-CN`, `en-US`, `zh_CN.UTF-8`…), for the default
//! interface language.

/// The locale the user's system shows its own interface in; empty when unknown.
pub fn ui_locale() -> String {
    sys::ui_locale()
}

#[cfg(windows)]
mod sys {
    pub fn ui_locale() -> String {
        use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
        // LOCALE_NAME_MAX_LENGTH
        let mut buf = [0u16; 85];
        // SAFETY: the buffer and its length match; the call writes at most that many units.
        let n = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
        if n <= 1 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..n as usize - 1])
    }
}

#[cfg(not(windows))]
mod sys {
    /// The POSIX order: LC_ALL, then LC_MESSAGES, then LANG.
    pub fn ui_locale() -> String {
        ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|v| std::env::var(v).ok()).find(|v| !v.is_empty() && v != "C" && v != "POSIX").unwrap_or_default()
    }
}
