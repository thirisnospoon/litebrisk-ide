pub fn local_offset_secs() -> i64 {
    // SAFETY: `now` and `tm` are valid for the calls; localtime_r is the thread-safe form.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return 0;
        }
        tm.tm_gmtoff
    }
}
