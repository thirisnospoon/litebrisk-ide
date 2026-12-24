//! The system's power setting "AC or DC", by callback.

use std::ffi::c_void;
use windows_sys::core::GUID;
use windows_sys::Win32::System::Power::{PowerSettingRegisterNotification, DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, POWERBROADCAST_SETTING};
use windows_sys::Win32::UI::WindowsAndMessaging::{DEVICE_NOTIFY_CALLBACK, PBT_POWERSETTINGCHANGE};

/// `GUID_ACDC_POWER_SOURCE`: 0 is the mains, 1 a battery, 2 a short-term one (a UPS).
const SOURCE: GUID = GUID::from_u128(0x5d3e9a59_e9d5_4b00_a6bd_ff34ff516548);

unsafe extern "system" fn changed(_context: *const c_void, kind: u32, setting: *const c_void) -> u32 {
    if kind == PBT_POWERSETTINGCHANGE && !setting.is_null() {
        // SAFETY: for this kind the system passes a POWERBROADCAST_SETTING that lives for the
        // call; the value is a DWORD in the bytes at `Data`.
        let source = unsafe {
            let s = setting as *const POWERBROADCAST_SETTING;
            ((*s).DataLength >= 4).then(|| std::ptr::read_unaligned(std::ptr::addr_of!((*s).Data) as *const u32))
        };
        if let Some(source) = source {
            super::tell(source != 0);
        }
    }
    0
}

/// The system calls back at once with the state of now.
pub fn watch() {
    let to = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS { Callback: Some(changed), Context: std::ptr::null_mut() };
    let mut handle = std::ptr::null_mut();
    // SAFETY: `to` is read during the call. The registration lasts as long as the program, so
    // its handle is not kept. On a failure nothing is told, as on a PC without a battery.
    unsafe {
        PowerSettingRegisterNotification(&SOURCE, DEVICE_NOTIFY_CALLBACK, std::ptr::addr_of!(to) as _, &mut handle);
    }
}
