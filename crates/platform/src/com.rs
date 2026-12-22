//! The COM the Windows modules need. `windows-sys` has functions but no interfaces, so an
//! interface is called through a `#[repr(C)]` struct of its vtable, up to the last method used.

use std::ffi::c_void;
use windows_sys::core::{GUID, HRESULT};
use windows_sys::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

pub type Raw = *mut c_void;

/// The first three methods of every vtable.
#[repr(C)]
pub struct Unknown {
    query_interface: unsafe extern "system" fn(Raw, *const GUID, *mut Raw) -> HRESULT,
    _add_ref: usize,
    release: unsafe extern "system" fn(Raw) -> u32,
}

/// A COM pointer released on drop.
pub struct Com(pub Raw);

impl Com {
    /// # Safety
    /// `iid` must be the interface whose vtable the caller reads, and COM must be initialized
    /// on this thread.
    pub unsafe fn create(class: &GUID, iid: &GUID) -> Result<Com, HRESULT> {
        Com::out(|p| CoCreateInstance(class, std::ptr::null_mut(), CLSCTX_INPROC_SERVER, iid, p))
    }

    /// The interface a call hands back through its last parameter.
    ///
    /// # Safety
    /// On success `call` must store an owned interface pointer.
    pub unsafe fn out(call: impl FnOnce(*mut Raw) -> HRESULT) -> Result<Com, HRESULT> {
        let mut p: Raw = std::ptr::null_mut();
        ok(call(&mut p))?;
        Ok(Com(p))
    }

    /// # Safety
    /// As [`Com::create`].
    pub unsafe fn query(&self, iid: &GUID) -> Result<Com, HRESULT> {
        Com::out(|p| (self.vtbl::<Unknown>().query_interface)(self.0, iid, p))
    }

    /// # Safety
    /// `T` must be the vtable of the interface this pointer was asked for.
    pub unsafe fn vtbl<T>(&self) -> &T {
        &**(self.0 as *const *const T)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the one reference this value owns.
            unsafe { (self.vtbl::<Unknown>().release)(self.0) };
        }
    }
}

pub fn ok(hr: HRESULT) -> Result<(), HRESULT> {
    if hr < 0 {
        Err(hr)
    } else {
        Ok(())
    }
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
