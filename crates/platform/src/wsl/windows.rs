//! The distributions as WSL registers them for the user, one key each. Asking `wsl.exe`
//! instead would start its service, and where WSL is not installed print an offer to install it.

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ};

const LXSS: &str = r"Software\Microsoft\Windows\CurrentVersion\Lxss";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn text(buf: &[u16]) -> String {
    String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())])
}

/// A string value of a key under `HKEY_CURRENT_USER` (names of distributions and GUIDs: short).
fn value(key: &str, name: &str) -> Option<String> {
    let mut buf = [0u16; 512];
    let mut size = std::mem::size_of_val(&buf) as u32;
    // SAFETY: the strings end with a null, and `size` is the buffer's size in bytes.
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, wide(key).as_ptr(), wide(name).as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size)
    };
    (r == ERROR_SUCCESS).then(|| text(&buf))
}

/// The names of the subkeys of [`LXSS`]: a GUID for each distribution.
fn ids() -> Vec<String> {
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: a valid string and an out pointer; the key is closed below.
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, wide(LXSS).as_ptr(), 0, KEY_READ, &mut key) } != ERROR_SUCCESS {
        return Vec::new();
    }
    let mut out = Vec::new();
    loop {
        // A key's name has at most 255 characters.
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        let none = std::ptr::null_mut::<u16>();
        // SAFETY: `len` is the buffer's length in characters; the other outputs are not asked for.
        if unsafe { RegEnumKeyExW(key, out.len() as u32, buf.as_mut_ptr(), &mut len, none.cast(), none, none.cast(), none.cast()) } != ERROR_SUCCESS {
            break;
        }
        out.push(text(&buf));
    }
    // SAFETY: opened above.
    unsafe { RegCloseKey(key) };
    out
}

pub fn distros() -> Vec<String> {
    let default = value(LXSS, "DefaultDistribution");
    let mut ids = ids();
    ids.sort_by_key(|id| Some(id) != default.as_ref());
    ids.iter().filter_map(|id| value(&format!(r"{LXSS}\{id}"), "DistributionName")).collect()
}
