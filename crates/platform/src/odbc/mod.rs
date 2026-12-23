//! The system's ODBC driver manager, loaded when a data source first needs it and kept: the
//! IDE does not link to it, so it starts where there is none. The calls are in `db/src/odbc.rs`.

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod sys;

use std::ffi::{c_void, CStr};

/// A loaded driver manager. Never unloaded: the drivers it loads keep threads of their own.
#[derive(Clone, Copy)]
pub struct Manager(sys::Handle);

// SAFETY: the handle is only given to the system's symbol lookup, which any thread may call.
unsafe impl Send for Manager {}
unsafe impl Sync for Manager {}

impl Manager {
    /// Loads the driver manager, or says why it cannot.
    pub fn load() -> Result<Manager, String> {
        sys::load().map(Manager)
    }

    /// The address of a function; None when this manager does not have it.
    pub fn symbol(&self, name: &CStr) -> Option<*const c_void> {
        sys::symbol(self.0, name)
    }
}
