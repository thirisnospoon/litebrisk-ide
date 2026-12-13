//! Smoke checks only: real Windows mouse messages posted to our own window, so clicks and drags
//! travel the same path as the user's (hit testing, occlusion, focus). On X11 the same input
//! comes from the XTest extension through `xdotool` (the smokes run on a display of their own,
//! such as Xvfb, where moving the pointer bothers no one).

#[derive(Clone, Copy)]
pub(in crate::workspace) enum Mouse {
    Move,
    Down,
    Up,
    RightDown,
    RightUp,
    MiddleDown,
    MiddleUp,
    /// WM_MOUSEMOVE with the middle button held.
    MiddleMove,
}

/// Post one mouse message at window coordinates in physical pixels; `held`: left button down.
#[cfg(windows)]
pub(in crate::workspace) fn post(kind: Mouse, x: f32, y: f32, held: bool) {
    #[link(name = "user32")]
    extern "system" {
        fn EnumThreadWindows(thread: u32, f: extern "system" fn(isize, isize) -> i32, l: isize) -> i32;
        fn IsWindowVisible(h: isize) -> i32;
        fn PostMessageW(h: isize, msg: u32, w: usize, l: isize) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    extern "system" fn found(h: isize, out: isize) -> i32 {
        unsafe {
            if IsWindowVisible(h) != 0 {
                *(out as *mut isize) = h;
                return 0;
            }
        }
        1
    }
    let mut hwnd: isize = 0;
    unsafe {
        EnumThreadWindows(GetCurrentThreadId(), found, &mut hwnd as *mut isize as isize);
        if hwnd == 0 {
            return;
        }
        let l = ((y as i32 as isize & 0xffff) << 16) | (x as i32 as isize & 0xffff);
        let msg = match kind {
            Mouse::Move | Mouse::MiddleMove => 0x0200, // WM_MOUSEMOVE
            Mouse::Down => 0x0201,                     // WM_LBUTTONDOWN
            Mouse::Up => 0x0202,                       // WM_LBUTTONUP
            Mouse::RightDown => 0x0204,
            Mouse::RightUp => 0x0205,
            Mouse::MiddleDown => 0x0207, // WM_MBUTTONDOWN
            Mouse::MiddleUp => 0x0208,
        };
        let buttons = match kind {
            Mouse::RightDown => 2,                         // MK_RBUTTON
            Mouse::MiddleDown | Mouse::MiddleMove => 0x10, // MK_MBUTTON
            _ if held => 1,                                // MK_LBUTTON
            _ => 0,
        };
        PostMessageW(hwnd, msg, buttons, l);
    }
}

#[cfg(not(windows))]
pub(in crate::workspace) fn post(kind: Mouse, x: f32, y: f32, _held: bool) {
    let Some(w) = x11::window() else { return };
    // No `--sync`: it waits for the pointer to move, forever when it is already there (a
    // click where the last one was). The X server keeps XTest events in order anyway.
    let mut args = vec!["mousemove".to_string(), "--window".into(), w, (x as i32).to_string(), (y as i32).to_string()];
    let button = match kind {
        Mouse::Move | Mouse::MiddleMove => None,
        Mouse::Down => Some(("mousedown", "1")),
        Mouse::Up => Some(("mouseup", "1")),
        Mouse::RightDown => Some(("mousedown", "3")),
        Mouse::RightUp => Some(("mouseup", "3")),
        Mouse::MiddleDown => Some(("mousedown", "2")),
        Mouse::MiddleUp => Some(("mouseup", "2")),
    };
    if let Some((what, b)) = button {
        args.extend([what.to_string(), b.to_string()]);
    }
    x11::run(&args);
}

#[cfg(not(windows))]
mod x11 {
    use std::sync::OnceLock;

    /// Our visible window's id, found by process id.
    pub fn window() -> Option<String> {
        static W: OnceLock<Option<String>> = OnceLock::new();
        let w = W.get_or_init(|| {
            let out = std::process::Command::new("xdotool").args(["search", "--onlyvisible", "--pid", &std::process::id().to_string()]).output().ok()?;
            String::from_utf8_lossy(&out.stdout).lines().last().map(str::to_string)
        });
        if w.is_none() {
            eprintln!("smoke: xdotool found no window of this process (is xdotool installed and DISPLAY set?)");
        }
        w.clone()
    }

    pub fn run<S: AsRef<std::ffi::OsStr>>(args: &[S]) {
        let _ = std::process::Command::new("xdotool").args(args).status();
    }
}

/// One WM_MOUSEWHEEL notch (`delta` 120 = up, -120 = down) at window coordinates in physical
/// pixels (the message carries screen coordinates).
#[cfg(windows)]
pub(in crate::workspace) fn wheel(x: f32, y: f32, delta: i16) {
    #[repr(C)]
    struct Pt {
        x: i32,
        y: i32,
    }
    #[link(name = "user32")]
    extern "system" {
        fn EnumThreadWindows(thread: u32, f: extern "system" fn(isize, isize) -> i32, l: isize) -> i32;
        fn IsWindowVisible(h: isize) -> i32;
        fn PostMessageW(h: isize, msg: u32, w: usize, l: isize) -> i32;
        fn ClientToScreen(h: isize, p: *mut Pt) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    extern "system" fn found(h: isize, out: isize) -> i32 {
        unsafe {
            if IsWindowVisible(h) != 0 {
                *(out as *mut isize) = h;
                return 0;
            }
        }
        1
    }
    let mut hwnd: isize = 0;
    unsafe {
        EnumThreadWindows(GetCurrentThreadId(), found, &mut hwnd as *mut isize as isize);
        if hwnd == 0 {
            return;
        }
        let mut p = Pt { x: x as i32, y: y as i32 };
        ClientToScreen(hwnd, &mut p);
        let l = ((p.y as isize & 0xffff) << 16) | (p.x as isize & 0xffff);
        let w = (delta as u16 as usize) << 16;
        PostMessageW(hwnd, 0x020A, w, l); // WM_MOUSEWHEEL
    }
}

#[cfg(not(windows))]
pub(in crate::workspace) fn wheel(x: f32, y: f32, delta: i16) {
    let Some(w) = x11::window() else { return };
    // Buttons 4 and 5 are X11's wheel up and down, one notch per click.
    let b = if delta > 0 { "4" } else { "5" };
    x11::run(&["mousemove", "--window", &w, &(x as i32).to_string(), &(y as i32).to_string(), "click", b]);
}

/// A left click: move, press, release.
pub(in crate::workspace) fn click(x: f32, y: f32) {
    post(Mouse::Move, x, y, false);
    post(Mouse::Down, x, y, true);
    post(Mouse::Up, x, y, false);
}

pub(in crate::workspace) fn middle_click(x: f32, y: f32) {
    post(Mouse::Move, x, y, false);
    post(Mouse::MiddleDown, x, y, false);
    post(Mouse::MiddleUp, x, y, false);
}

pub(in crate::workspace) fn right_click(x: f32, y: f32) {
    post(Mouse::Move, x, y, false);
    post(Mouse::RightDown, x, y, false);
    post(Mouse::RightUp, x, y, false);
}

/// Types `text` as real key presses posted to our own window: WM_KEYDOWN, the WM_CHAR that
/// TranslateMessage would add, WM_KEYUP. Letters, digits, space and Enter only.
#[cfg(windows)]
pub(in crate::workspace) fn type_keys(text: &str) {
    #[link(name = "user32")]
    extern "system" {
        fn EnumThreadWindows(thread: u32, f: extern "system" fn(isize, isize) -> i32, l: isize) -> i32;
        fn IsWindowVisible(h: isize) -> i32;
        fn PostMessageW(h: isize, msg: u32, w: usize, l: isize) -> i32;
        fn MapVirtualKeyW(code: u32, map: u32) -> u32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    extern "system" fn found(h: isize, out: isize) -> i32 {
        unsafe {
            if IsWindowVisible(h) != 0 {
                *(out as *mut isize) = h;
                return 0;
            }
        }
        1
    }
    let mut hwnd: isize = 0;
    unsafe {
        EnumThreadWindows(GetCurrentThreadId(), found, &mut hwnd as *mut isize as isize);
        if hwnd == 0 {
            return;
        }
        for c in text.chars() {
            let vk = match c {
                ' ' => 0x20,
                '\n' => 0x0d,
                c if c.is_ascii_alphanumeric() => c.to_ascii_uppercase() as u32,
                _ => continue,
            };
            let scan = MapVirtualKeyW(vk, 0) as isize; // MAPVK_VK_TO_VSC
            let down = 1 | (scan << 16);
            let up = down | (1 << 30) | (1 << 31);
            PostMessageW(hwnd, 0x0100, vk as usize, down); // WM_KEYDOWN
            PostMessageW(hwnd, 0x0102, if c == '\n' { 0x0d } else { c as usize }, down); // WM_CHAR
            PostMessageW(hwnd, 0x0101, vk as usize, up); // WM_KEYUP
        }
    }
}

#[cfg(not(windows))]
pub(in crate::workspace) fn type_keys(text: &str) {
    type_chars(text);
}

/// Types `text` as WM_CHAR messages only (what a keyboard layout produces for each key, so
/// the window's own layout does not change the text): any character.
#[cfg(windows)]
pub(in crate::workspace) fn type_chars(text: &str) {
    #[link(name = "user32")]
    extern "system" {
        fn EnumThreadWindows(thread: u32, f: extern "system" fn(isize, isize) -> i32, l: isize) -> i32;
        fn IsWindowVisible(h: isize) -> i32;
        fn PostMessageW(h: isize, msg: u32, w: usize, l: isize) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    extern "system" fn found(h: isize, out: isize) -> i32 {
        unsafe {
            if IsWindowVisible(h) != 0 {
                *(out as *mut isize) = h;
                return 0;
            }
        }
        1
    }
    let mut hwnd: isize = 0;
    unsafe {
        EnumThreadWindows(GetCurrentThreadId(), found, &mut hwnd as *mut isize as isize);
        if hwnd == 0 {
            return;
        }
        for c in text.chars() {
            PostMessageW(hwnd, 0x0102, c as usize, 1); // WM_CHAR
        }
    }
}

#[cfg(not(windows))]
pub(in crate::workspace) fn type_chars(text: &str) {
    if x11::window().is_some() {
        x11::run(&["type", "--delay", "0", "--", text]);
    }
}
