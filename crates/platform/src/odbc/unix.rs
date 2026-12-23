//! unixODBC. Its wide characters are UTF-16, as on Windows.

use std::ffi::{c_void, CStr};

pub type Handle = *mut c_void;

const NAMES: &[&CStr] = if cfg!(target_os = "macos") {
    &[c"libodbc.2.dylib", c"/opt/homebrew/lib/libodbc.2.dylib", c"/usr/local/lib/libodbc.2.dylib"]
} else {
    &[c"libodbc.so.2"]
};

pub fn load() -> Result<Handle, String> {
    for name in NAMES {
        // SAFETY: a zero-terminated name; the library's initializers are unixODBC's.
        let lib = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if !lib.is_null() {
            return Ok(lib);
        }
    }
    Err("The ODBC driver manager is not installed (unixODBC, libodbc.so.2)".into())
}

pub fn symbol(lib: Handle, name: &CStr) -> Option<*const c_void> {
    // SAFETY: `lib` came from `load` and is never closed.
    let f = unsafe { libc::dlsym(lib, name.as_ptr()) };
    (!f.is_null()).then_some(f.cast_const())
}
