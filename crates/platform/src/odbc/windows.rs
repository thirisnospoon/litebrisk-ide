use std::ffi::{c_void, CStr};
use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

pub type Handle = HMODULE;

pub fn load() -> Result<Handle, String> {
    let name: Vec<u16> = "odbc32.dll".encode_utf16().chain([0]).collect();
    // SAFETY: a zero-terminated name; only the system folder is searched.
    let dll = unsafe { LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if dll.is_null() {
        return Err(format!("Cannot load odbc32.dll: {}", std::io::Error::last_os_error()));
    }
    Ok(dll)
}

pub fn symbol(lib: Handle, name: &CStr) -> Option<*const c_void> {
    // SAFETY: `lib` came from `load` and is never freed.
    unsafe { GetProcAddress(lib, name.as_ptr().cast()) }.map(|f| f as *const c_void)
}
