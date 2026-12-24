//! UAC: `ShellExecuteEx` with the verb `runas`.

use super::{Refusal, Rights};
use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_CANCELLED};
use windows_sys::Win32::Storage::FileSystem::{GetFinalPathNameByHandleW, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};

pub fn available() -> bool {
    true
}

/// The folder is the user's own; its access list is inherited.
pub fn create_private(p: &Path) -> std::io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(p)
}

/// A link is opened itself, not what it points at. Nobody else writes meanwhile.
pub fn open(p: &Path, write: bool) -> std::io::Result<File> {
    let f = OpenOptions::new().read(true).write(write).share_mode(FILE_SHARE_READ).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(p)?;
    if f.metadata()?.file_type().is_symlink() {
        return Err(std::io::Error::other("a link"));
    }
    Ok(f)
}

/// The path of an open file, with every link on the way resolved.
pub fn path_of(f: &File) -> Option<PathBuf> {
    let mut buf = vec![0u16; 1024];
    loop {
        // SAFETY: an open file's handle and a buffer of the length given.
        let n = unsafe { GetFinalPathNameByHandleW(f.as_raw_handle(), buf.as_mut_ptr(), buf.len() as u32, 0) } as usize;
        match n {
            0 => return None,
            n if n < buf.len() => return Some(crate::fs::strip_verbatim(Path::new(&OsString::from_wide(&buf[..n])))),
            n => buf.resize(n + 1, 0),
        }
    }
}

/// `args` as one command line, by the rules `CommandLineToArgvW` and the C runtime read it.
fn command_line(args: &[OsString]) -> Vec<u16> {
    let (quote, slash) = (u16::from(b'"'), u16::from(b'\\'));
    let mut out = Vec::new();
    for a in args {
        if !out.is_empty() {
            out.push(u16::from(b' '));
        }
        out.push(quote);
        let mut slashes = 0;
        for c in a.encode_wide() {
            if c == quote {
                // Doubled, and one more for the quote itself.
                out.extend(std::iter::repeat_n(slash, slashes + 1));
            }
            slashes = if c == slash { slashes + 1 } else { 0 };
            out.push(c);
        }
        out.extend(std::iter::repeat_n(slash, slashes));
        out.push(quote);
    }
    out
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(Some(0)).collect()
}

/// Whether `target` is the resolved path `real`, but for the case of its letters.
pub fn same_name(real: &Path, target: &Path) -> bool {
    crate::fs::same_path(real, target)
}

/// Runs `exe` and waits for its exit code.
pub fn run(exe: &Path, args: &[OsString], rights: Rights) -> Result<i32, Refusal> {
    let mut line = command_line(args);
    if rights == Rights::Own {
        use std::os::windows::process::CommandExt;
        let status = crate::process::command(exe).raw_arg(OsString::from_wide(&line)).status().map_err(|_| Refusal::Io)?;
        return status.code().ok_or(Refusal::Io);
    }
    line.push(0);
    let (verb, file) = (wide(OsStr::new("runas")), wide(exe.as_os_str()));
    // The system folder: the elevated process takes nothing from the folder it starts in.
    let dir = std::env::var_os("SystemRoot").map(|r| wide(Path::new(&r).join("System32").as_os_str()));
    // SAFETY: plain data, valid when zeroed.
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = line.as_ptr();
    info.lpDirectory = dir.as_ref().map_or(std::ptr::null(), |d| d.as_ptr());
    // SAFETY: every string is NUL-terminated and outlives the call.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        // SAFETY: no arguments.
        return Err(if unsafe { GetLastError() } == ERROR_CANCELLED { Refusal::Declined } else { Refusal::Unavailable });
    }
    if info.hProcess.is_null() {
        return Err(Refusal::Io);
    }
    let mut code = 0u32;
    // SAFETY: the process handle this call was given, closed once.
    let ok = unsafe {
        WaitForSingleObject(info.hProcess, INFINITE);
        let ok = GetExitCodeProcess(info.hProcess, &mut code) != 0;
        CloseHandle(info.hProcess);
        ok
    };
    if ok {
        Ok(code as i32)
    } else {
        Err(Refusal::Io)
    }
}

/// Makes a link; false where this user may not (symbolic links need a right on Windows, a
/// junction for a folder does not).
#[cfg(test)]
pub fn test_link(to: &Path, link: &Path, dir: bool) -> bool {
    if !dir {
        return std::os::windows::fs::symlink_file(to, link).is_ok();
    }
    std::process::Command::new("cmd").arg("/c").arg("mklink").arg("/J").arg(link).arg(to).output().is_ok_and(|o| o.status.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_line_is_read_back_as_it_was() {
        #[link(name = "shell32")]
        extern "system" {
            fn CommandLineToArgvW(line: *const u16, n: *mut i32) -> *mut *mut u16;
        }
        let args: Vec<OsString> = ["--x", r"C:\a b\", r"C:\ф й\q.txt", "", r#"say "hi" \"#, r#"\\"#, "a --y"].iter().map(Into::into).collect();
        let mut line = wide(OsStr::new("exe "));
        line.pop();
        line.extend(command_line(&args));
        line.push(0);
        let mut n = 0;
        // SAFETY: a NUL-terminated line; the result (never freed, a test) holds `n` strings.
        let back: Vec<OsString> = unsafe {
            let v = CommandLineToArgvW(line.as_ptr(), &mut n);
            (1..n as usize)
                .map(|i| {
                    let p = *v.add(i);
                    let len = (0..).take_while(|k| *p.add(*k) != 0).count();
                    OsString::from_wide(std::slice::from_raw_parts(p, len))
                })
                .collect()
        };
        assert_eq!(back, args);
    }
}
