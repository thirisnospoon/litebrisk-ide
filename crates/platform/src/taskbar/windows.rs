//! `FlashWindowEx`, `ITaskbarList3` and `ICustomDestinationList`.

use super::{Progress, Recent, WindowId};
use crate::com::{ok, wide, Com, Raw, Unknown};
use std::path::{Path, PathBuf};
use windows_sys::core::{GUID, HRESULT};
use windows_sys::Win32::Foundation::{E_ACCESSDENIED, RPC_E_CHANGED_MODE};
use windows_sys::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::UI::Shell::{GetCurrentProcessExplicitAppUserModelID, SetCurrentProcessExplicitAppUserModelID};
use windows_sys::Win32::UI::WindowsAndMessaging::{FlashWindowEx, FLASHWINFO, FLASHW_TIMERNOFG, FLASHW_TRAY};

const CLSID_TASKBAR_LIST: GUID = GUID::from_u128(0x56fdf344_fd6d_11d0_958a_006097c9a090);
const IID_TASKBAR_LIST3: GUID = GUID::from_u128(0xea1afb91_9e28_4b86_90e9_9e9f8a5eefaf);
const CLSID_DESTINATION_LIST: GUID = GUID::from_u128(0x77f10cf0_3db5_4966_b520_b7c54fd35ed6);
const IID_CUSTOM_DESTINATION_LIST: GUID = GUID::from_u128(0x6332debf_87b5_4670_90c0_5e57b408a49e);
const CLSID_OBJECT_COLLECTION: GUID = GUID::from_u128(0x2d3468c1_36a7_43b6_ac24_d3f02fd9607a);
const IID_OBJECT_COLLECTION: GUID = GUID::from_u128(0x5632b1a4_e38a_400a_928a_d4cd63230295);
const IID_OBJECT_ARRAY: GUID = GUID::from_u128(0x92ca9dcd_5622_4bba_a805_5e9f541bd8c9);
const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);
const IID_SHELL_LINK: GUID = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);
const IID_PROPERTY_STORE: GUID = GUID::from_u128(0x886d8eeb_8cf2_4446_8d02_cdba1dbdcf99);
/// `PKEY_Title`: the text of a jump list row.
const TITLE: PropertyKey = PropertyKey { set: GUID::from_u128(0xf29f85e0_4ff9_1068_ab91_08002b27b3d9), id: 2 };

type Call<A> = unsafe extern "system" fn(Raw, A) -> HRESULT;
type Text = *const u16;

#[repr(C)]
struct TaskbarList3Vtbl {
    base: Unknown,
    hr_init: unsafe extern "system" fn(Raw) -> HRESULT,
    // AddTab, DeleteTab, ActivateTab, SetActiveAlt, MarkFullscreenWindow.
    _tabs: [usize; 5],
    set_progress_value: unsafe extern "system" fn(Raw, WindowId, u64, u64) -> HRESULT,
    set_progress_state: unsafe extern "system" fn(Raw, WindowId, i32) -> HRESULT,
}

#[repr(C)]
struct DestinationListVtbl {
    base: Unknown,
    _set_app_id: usize,
    begin_list: unsafe extern "system" fn(Raw, *mut u32, *const GUID, *mut Raw) -> HRESULT,
    append_category: unsafe extern "system" fn(Raw, Text, Raw) -> HRESULT,
    _append_known_category: usize,
    _add_user_tasks: usize,
    commit_list: unsafe extern "system" fn(Raw) -> HRESULT,
    _get_removed_destinations: usize,
    delete_list: Call<Text>,
}

#[repr(C)]
struct ObjectArrayVtbl {
    base: Unknown,
    get_count: Call<*mut u32>,
    get_at: unsafe extern "system" fn(Raw, u32, *const GUID, *mut Raw) -> HRESULT,
}

/// `IObjectCollection`, which is an `IObjectArray` too.
#[repr(C)]
struct ObjectCollectionVtbl {
    array: ObjectArrayVtbl,
    add_object: Call<Raw>,
}

#[repr(C)]
struct ShellLinkVtbl {
    base: Unknown,
    // GetPath, GetIDList, SetIDList, GetDescription.
    _path: [usize; 4],
    set_description: Call<Text>,
    // GetWorkingDirectory, SetWorkingDirectory.
    _working_directory: [usize; 2],
    get_arguments: unsafe extern "system" fn(Raw, *mut u16, i32) -> HRESULT,
    set_arguments: Call<Text>,
    // GetHotkey, SetHotkey, GetShowCmd, SetShowCmd, GetIconLocation.
    _hotkey: [usize; 5],
    set_icon_location: unsafe extern "system" fn(Raw, Text, i32) -> HRESULT,
    // SetRelativePath, Resolve.
    _resolve: [usize; 2],
    set_path: Call<Text>,
}

#[repr(C)]
struct PropertyStoreVtbl {
    base: Unknown,
    // GetCount, GetAt, GetValue.
    _get: [usize; 3],
    set_value: unsafe extern "system" fn(Raw, *const PropertyKey, *const TextVariant) -> HRESULT,
    commit: unsafe extern "system" fn(Raw) -> HRESULT,
}

#[repr(C)]
struct PropertyKey {
    set: GUID,
    id: u32,
}

/// A `PROPVARIANT` that holds a string (`VT_LPWSTR`); its union is two pointers wide.
#[repr(C)]
struct TextVariant {
    kind: u16,
    _reserved: [u16; 3],
    text: Text,
    _rest: usize,
}

const VT_LPWSTR: u16 = 31;

/// COM on this thread for as long as the value lives. It may already be there in the other
/// mode, which these objects work in as well.
struct Apartment(bool);

impl Apartment {
    fn enter() -> Result<Self, HRESULT> {
        // SAFETY: balanced by the drop when it succeeded.
        match unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) } {
            RPC_E_CHANGED_MODE => Ok(Apartment(false)),
            hr => ok(hr).map(|()| Apartment(true)),
        }
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: this thread's own successful CoInitializeEx.
            unsafe { CoUninitialize() };
        }
    }
}

fn failed(what: &str) -> impl Fn(HRESULT) -> String + '_ {
    move |hr| format!("{what} failed (0x{:08x})", hr as u32)
}

pub fn flash(window: WindowId) {
    let info = FLASHWINFO {
        cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
        hwnd: window as _,
        dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
        uCount: u32::MAX,
        dwTimeout: 0,
    };
    // SAFETY: a filled struct; a window that is gone is ignored. The result is the window's
    // earlier state, not an error.
    unsafe { FlashWindowEx(&info) };
}

pub fn set_progress(window: WindowId, progress: Progress) -> Result<(), String> {
    let (state, value) = match progress {
        Progress::None => (0, None),
        Progress::Busy => (1, None),
        Progress::Normal { done, total } => (2, Some((done, total))),
        Progress::Failed { done, total } => (4, Some((done, total))),
    };
    let _com = Apartment::enter().map_err(failed("CoInitializeEx"))?;
    // SAFETY: the vtable is that of the interface created here.
    unsafe {
        let list = Com::create(&CLSID_TASKBAR_LIST, &IID_TASKBAR_LIST3).map_err(failed("ITaskbarList3"))?;
        let v = list.vtbl::<TaskbarList3Vtbl>();
        ok((v.hr_init)(list.0)).map_err(failed("ITaskbarList3::HrInit"))?;
        ok((v.set_progress_state)(list.0, window, state)).map_err(failed("SetProgressState"))?;
        if let Some((done, total)) = value {
            ok((v.set_progress_value)(list.0, window, done, total.max(1))).map_err(failed("SetProgressValue"))?;
        }
    }
    Ok(())
}

/// `folder` as one command line argument: a backslash before the closing quote would escape
/// it (`"C:\"`), so those are doubled.
fn argument(folder: &Path) -> String {
    let s = folder.to_string_lossy();
    let slashes = s.len() - s.trim_end_matches('\\').len();
    format!("\"{s}{}\"", "\\".repeat(slashes))
}

pub fn set_recent(category: &str, recent: &[Recent]) -> Result<Vec<PathBuf>, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let _com = Apartment::enter().map_err(failed("CoInitializeEx"))?;
    // SAFETY: every vtable is that of the interface asked for; strings outlive their calls.
    unsafe {
        let list = Com::create(&CLSID_DESTINATION_LIST, &IID_CUSTOM_DESTINATION_LIST).map_err(failed("ICustomDestinationList"))?;
        let v = list.vtbl::<DestinationListVtbl>();
        let mut slots = 0u32;
        let removed = Com::out(|p| (v.begin_list)(list.0, &mut slots, &IID_OBJECT_ARRAY, p)).map_err(failed("BeginList"))?;
        let removed = arguments(&removed).map_err(failed("reading the removed items"))?;
        // A category with an item the user just removed is refused as a whole.
        let (removed, rows): (Vec<&Recent>, Vec<&Recent>) = recent.iter().partition(|r| removed.contains(&argument(&r.folder)));
        if !rows.is_empty() {
            let items = Com::create(&CLSID_OBJECT_COLLECTION, &IID_OBJECT_COLLECTION).map_err(failed("IObjectCollection"))?;
            for r in rows.iter().take(slots as usize) {
                let link = shell_link(&exe, r).map_err(failed("IShellLink"))?;
                ok((items.vtbl::<ObjectCollectionVtbl>().add_object)(items.0, link.0)).map_err(failed("AddObject"))?;
            }
            match (v.append_category)(list.0, wide(category).as_ptr(), items.0) {
                // The user switched recent items off for every app (Settings › Personalization
                // › Start): the list stays empty.
                E_ACCESSDENIED => {}
                hr => ok(hr).map_err(failed("AppendCategory"))?,
            }
        }
        ok((v.commit_list)(list.0)).map_err(failed("CommitList"))?;
        Ok(removed.into_iter().map(|r| r.folder.clone()).collect())
    }
}

/// The arguments of the shell links in an `IObjectArray`.
unsafe fn arguments(array: &Com) -> Result<Vec<String>, HRESULT> {
    let v = array.vtbl::<ObjectArrayVtbl>();
    let mut n = 0u32;
    ok((v.get_count)(array.0, &mut n))?;
    (0..n)
        .map(|i| {
            let link = Com::out(|p| (v.get_at)(array.0, i, &IID_SHELL_LINK, p))?;
            // The longest path Windows has, and its quotes.
            let mut buf = vec![0u16; 32 * 1024];
            ok((link.vtbl::<ShellLinkVtbl>().get_arguments)(link.0, buf.as_mut_ptr(), buf.len() as i32))?;
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Ok(String::from_utf16_lossy(&buf[..len]))
        })
        .collect()
}

unsafe fn shell_link(exe: &Path, r: &Recent) -> Result<Com, HRESULT> {
    let link = Com::create(&CLSID_SHELL_LINK, &IID_SHELL_LINK)?;
    let v = link.vtbl::<ShellLinkVtbl>();
    let exe = wide(&exe.to_string_lossy());
    ok((v.set_path)(link.0, exe.as_ptr()))?;
    ok((v.set_arguments)(link.0, wide(&argument(&r.folder)).as_ptr()))?;
    ok((v.set_icon_location)(link.0, exe.as_ptr(), 0))?;
    // The tooltip. A row with a longer one than the shell's limit is not shown at all.
    let tip = wide(&r.folder.to_string_lossy());
    if tip.len() <= 260 {
        ok((v.set_description)(link.0, tip.as_ptr()))?;
    }
    let store = link.query(&IID_PROPERTY_STORE)?;
    let title = wide(&r.title);
    let value = TextVariant { kind: VT_LPWSTR, _reserved: [0; 3], text: title.as_ptr(), _rest: 0 };
    let s = store.vtbl::<PropertyStoreVtbl>();
    ok((s.set_value)(store.0, &TITLE, &value))?;
    ok((s.commit)(store.0))?;
    Ok(link)
}

pub fn clear_recent() -> Result<(), String> {
    let _com = Apartment::enter().map_err(failed("CoInitializeEx"))?;
    // SAFETY: as in `set_recent`; the ID is freed with the allocator that made it.
    unsafe {
        let list = Com::create(&CLSID_DESTINATION_LIST, &IID_CUSTOM_DESTINATION_LIST).map_err(failed("ICustomDestinationList"))?;
        // Null (no ID of its own) means the one Windows derives from the executable.
        let mut id: *mut u16 = std::ptr::null_mut();
        if GetCurrentProcessExplicitAppUserModelID(&mut id) < 0 {
            id = std::ptr::null_mut();
        }
        let hr = (list.vtbl::<DestinationListVtbl>().delete_list)(list.0, id);
        CoTaskMemFree(id as *const _);
        ok(hr).map_err(failed("DeleteList"))
    }
}

pub fn separate_app(id: &str) -> Result<(), String> {
    // SAFETY: a terminated string, copied by the call.
    ok(unsafe { SetCurrentProcessExplicitAppUserModelID(wide(id).as_ptr()) }).map_err(failed("SetCurrentProcessExplicitAppUserModelID"))
}

#[cfg(test)]
mod tests {
    use super::super::recent_rows;
    use super::*;

    /// What a program started with `args` gets as its first argument.
    fn parsed(args: &str) -> String {
        let line = wide(&format!("x.exe {args}"));
        let mut n = 0;
        unsafe {
            let v = windows_sys::Win32::UI::Shell::CommandLineToArgvW(line.as_ptr(), &mut n);
            assert_eq!(n, 2, "{args}");
            let first = *v.add(1);
            let len = (0..).take_while(|&i| *first.add(i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(first, len))
        }
    }

    #[test]
    fn a_folder_is_one_argument() {
        for f in [r"C:\work\my project", r"C:\", r"\\srv\share\", r"D:\ф & co"] {
            assert_eq!(parsed(&argument(Path::new(f))), f);
        }
    }

    /// Against the real shell, under an ID of its own.
    #[test]
    fn the_shell_takes_a_list_and_deletes_it() {
        separate_app("LitebriskIDE.PlatformTest").unwrap();
        let rows = recent_rows(&[std::env::temp_dir(), PathBuf::from(r"C:\")]);
        assert_eq!(set_recent("Recent Projects", &rows), Ok(vec![]));
        assert_eq!(set_recent("Recent Projects", &[]), Ok(vec![]));
        assert_eq!(clear_recent(), Ok(()));
    }
}
