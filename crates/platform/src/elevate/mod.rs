//! Saving a file that only an administrator may write (hosts, `/etc`, Program Files). The
//! program starts itself once more with administrator rights (the system asks the user: UAC on
//! Windows, polkit's `pkexec` elsewhere), and that process does one thing: it replaces the
//! contents of one existing file, and ends.
//!
//! What it is told is on its command line, which no other program can change after the user
//! agreed: the file, the SHA-256 of the contents it must have, the SHA-256 of the new contents,
//! and where those lie. So
//! - a swapped or edited temporary file has another hash and is refused (it is read once, and
//!   what was hashed is what gets written);
//! - a file that changed since the editor read it is refused;
//! - the file is opened once, links are not followed, and the opened file must have the very
//!   path that was asked for. Checking and writing go through that one handle: a folder or
//!   file swapped for a link in between changes nothing;
//! - the file is written in place, which keeps its owner, rights and links. Room for what is
//!   longer is taken before the first byte changes, and a failed write puts the old bytes back.
//!
//! It does not create files, reads no settings and starts nothing.

use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod sys;

/// The first argument of the elevated process.
pub const FLAG: &str = "--replace-contents";
/// Larger files are not edited as text.
const MAX: u64 = 64 << 20;

/// Why nothing was written; the number is the exit code of the elevated process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The command line is not one the program itself makes.
    Usage = 64,
    /// The new contents are not those the user agreed to.
    Contents = 65,
    /// The file has other contents than expected.
    Changed = 66,
    /// The path leads to something else than this very file: a link, a folder, a device.
    NotTheFile = 67,
    /// The file cannot be opened or written even so.
    Io = 74,
    /// The user said no, or may not.
    Declined = 126,
    /// There is nothing to ask for the rights with (no `pkexec`).
    Unavailable = 127,
}

impl Refusal {
    fn from_code(code: i32) -> Refusal {
        use Refusal::*;
        [Usage, Contents, Changed, NotTheFile, Io, Declined, Unavailable].into_iter().find(|r| *r as i32 == code).unwrap_or(Io)
    }
}

/// How the second process is started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rights {
    /// The system asks the user for administrator rights.
    Administrator,
    /// As this process has them: for tests, which must not ask anybody.
    Own,
}

/// Whether administrator rights can be asked for here.
pub fn available() -> bool {
    sys::available()
}

/// Whether `e`, from writing a file, is the system refusing for want of rights. A file marked
/// read-only is not: the mark is there for a reason, and the user can take it off.
pub fn may_help(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::PermissionDenied && e.raw_os_error().is_some() && available()
}

fn hash(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|b| format!("{b:02x}")).collect()
}

/// Replaces the contents of `target` (`old`) with `new` through `exe`, this program, run with
/// `rights`. Waits for the user and for the process: not for the UI thread. `scratch` is a
/// folder of this user's for the new contents.
pub fn replace(exe: &Path, target: &Path, old: &[u8], new: &[u8], scratch: &Path, rights: Rights) -> Result<(), Refusal> {
    // The real path, as the other process compares it.
    let target = std::fs::canonicalize(target).map(|p| crate::fs::strip_verbatim(&p)).map_err(|_| Refusal::Io)?;
    std::fs::create_dir_all(scratch).map_err(|_| Refusal::Io)?;
    let source = scratch.join(format!("save-{}-{}.tmp", std::process::id(), &hash(new)[..16]));
    let _ = std::fs::remove_file(&source);
    let written = sys::create_private(&source).and_then(|mut f| f.write_all(new).and_then(|()| f.sync_all()));
    let done = match written {
        Ok(()) => {
            let args = [FLAG.into(), target.into_os_string(), hash(old).into(), hash(new).into(), source.clone().into_os_string()];
            match sys::run(exe, &args, rights) {
                Ok(0) => Ok(()),
                Ok(code) => Err(Refusal::from_code(code)),
                Err(r) => Err(r),
            }
        }
        Err(_) => Err(Refusal::Io),
    };
    let _ = std::fs::remove_file(&source);
    done
}

/// The elevated process: `args` are those after the program's name. None when they are not
/// for it, else its exit code.
pub fn run_as_helper(args: &[OsString]) -> Option<i32> {
    if args.first()? != FLAG {
        return None;
    }
    let result = match &args[1..] {
        [target, old, new, source] => match (old.to_str(), new.to_str()) {
            (Some(old), Some(new)) => replace_contents(Path::new(target), old, new, Path::new(source)),
            _ => Err(Refusal::Usage),
        },
        _ => Err(Refusal::Usage),
    };
    Some(result.map_or_else(|r| r as i32, |()| 0))
}

/// An absolute path on a local drive, without `..` and without an alternate data stream.
fn plain(p: &Path) -> bool {
    use std::path::Component as C;
    let local = p.is_absolute() && !crate::fs::is_remote_path(p);
    let clean = p.components().all(|c| match c {
        C::Normal(n) => !(cfg!(windows) && n.to_string_lossy().contains(':')),
        C::ParentDir | C::CurDir => false,
        C::Prefix(_) | C::RootDir => true,
    });
    local && clean
}

fn is_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn read_all(f: &mut File) -> std::io::Result<Vec<u8>> {
    let mut v = Vec::new();
    f.take(MAX + 1).read_to_end(&mut v)?;
    if v.len() as u64 > MAX {
        return Err(std::io::Error::other("too large"));
    }
    Ok(v)
}

fn replace_contents(target: &Path, old: &str, new: &str, source: &Path) -> Result<(), Refusal> {
    if !(plain(target) && plain(source) && is_hash(old) && is_hash(new)) {
        return Err(Refusal::Usage);
    }
    let contents = sys::open(source, false).and_then(|mut f| read_all(&mut f)).map_err(|_| Refusal::Contents)?;
    if hash(&contents) != new.to_ascii_lowercase() {
        return Err(Refusal::Contents);
    }
    let mut f = sys::open(target, true).map_err(|_| if target.symlink_metadata().is_ok_and(|m| m.is_file()) { Refusal::Io } else { Refusal::NotTheFile })?;
    if !f.metadata().is_ok_and(|m| m.is_file()) || !sys::path_of(&f).is_some_and(|p| crate::fs::same_path(&p, target)) {
        return Err(Refusal::NotTheFile);
    }
    let before = read_all(&mut f).map_err(|_| Refusal::Io)?;
    if hash(&before) != old.to_ascii_lowercase() {
        return Err(Refusal::Changed);
    }
    if overwrite(&mut f, &before, &contents).is_err() {
        // The room of the old bytes is still the file's: they fit again.
        let _ = f.seek(SeekFrom::Start(0)).and_then(|_| f.write_all(&before)).and_then(|()| f.set_len(before.len() as u64)).and_then(|()| f.sync_all());
        return Err(Refusal::Io);
    }
    Ok(())
}

/// Writes `new` over `old`, the contents of `f`: first what is longer, so that a full disk
/// shows before anything of the old is gone.
fn overwrite(f: &mut File, old: &[u8], new: &[u8]) -> std::io::Result<()> {
    if new.len() > old.len() {
        f.seek(SeekFrom::Start(old.len() as u64))?;
        f.write_all(&new[old.len()..])?;
        f.sync_all()?;
    }
    f.seek(SeekFrom::Start(0))?;
    f.write_all(&new[..new.len().min(old.len())])?;
    f.set_len(new.len() as u64)?;
    f.sync_all()
}

/// Where the new contents wait for the elevated process.
pub fn scratch_dir() -> PathBuf {
    crate::dirs::config_dir().join("elevate")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn dir(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("litebrisk elevate \u{444} {name} {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(crate::fs::canonicalize(&d))
    }

    fn call(target: &Path, old: &[u8], new: &[u8], source: &Path) -> i32 {
        run_as_helper(&[FLAG.into(), target.into(), hash(old).into(), hash(new).into(), source.into()]).unwrap()
    }

    #[test]
    fn replaces_that_file_and_only_with_what_was_agreed() {
        let d = dir("replace");
        let (t, s) = (d.0.join("hosts"), d.0.join("new.tmp"));
        for (old, new) in [(&b"127.0.0.1 localhost\n"[..], &b"127.0.0.1 localhost\n10.0.0.1 db\n"[..]), (b"long long text", b"x"), (b"", b"first"), (b"gone", b"")] {
            std::fs::write(&t, old).unwrap();
            std::fs::write(&s, new).unwrap();
            assert_eq!(call(&t, old, new, &s), 0);
            assert_eq!(std::fs::read(&t).unwrap(), new);
        }
        // The temporary file was swapped after the user agreed.
        std::fs::write(&t, b"old").unwrap();
        std::fs::write(&s, b"evil").unwrap();
        assert_eq!(call(&t, b"old", b"good", &s), Refusal::Contents as i32);
        // The file changed meanwhile.
        std::fs::write(&s, b"good").unwrap();
        assert_eq!(call(&t, b"older", b"good", &s), Refusal::Changed as i32);
        assert_eq!(std::fs::read(&t).unwrap(), b"old");
        // It makes no new file and writes to no folder.
        assert_eq!(call(&d.0.join("none"), b"", b"good", &s), Refusal::NotTheFile as i32);
        assert_eq!(call(&d.0, b"", b"good", &s), Refusal::NotTheFile as i32);
        assert!(!d.0.join("none").exists());
        assert_eq!(call(&t, b"old", b"good", &d.0.join("no source")), Refusal::Contents as i32);
    }

    #[test]
    fn strange_command_lines_do_nothing() {
        let d = dir("usage");
        let t = d.0.join("a");
        std::fs::write(&t, b"old").unwrap();
        let ok = [FLAG.into(), t.clone().into_os_string(), hash(b"old").into(), hash(b"old").into(), t.clone().into_os_string()];
        assert_eq!(run_as_helper(&ok[1..]), None);
        assert_eq!(run_as_helper(&[]), None);
        assert_eq!(run_as_helper(&ok[..4]), Some(64));
        assert_eq!(run_as_helper(&[&ok[..], &["more".into()]].concat()), Some(64));
        for (i, bad) in [(1, "relative.txt"), (1, r"\\srv\share\x"), (1, "//srv/share/x"), (1, r"\\.\pipe\x"), (2, "abc"), (3, "zz"), (4, r"\\srv\share\x")] {
            let mut a = ok.clone();
            a[i] = bad.into();
            assert_eq!(run_as_helper(&a), Some(64), "{bad}");
        }
        let dots = d.0.join("x").join("..").join("a");
        assert_eq!(call(&dots, b"old", b"old", &t), 64);
        if cfg!(windows) {
            assert_eq!(call(&d.0.join("a:stream"), b"", b"old", &t), 64);
        }
    }

    #[test]
    fn links_are_not_followed() {
        let d = dir("links");
        let (real, s) = (d.0.join("real"), d.0.join("new.tmp"));
        std::fs::create_dir(&real).unwrap();
        std::fs::write(real.join("f"), b"old").unwrap();
        std::fs::write(&s, b"new").unwrap();
        // The last part of the path is a link, and a folder on the way is one.
        if sys::test_link(&real.join("f"), &d.0.join("link"), false) {
            assert_eq!(call(&d.0.join("link"), b"old", b"new", &s), Refusal::NotTheFile as i32);
        }
        if sys::test_link(&real, &d.0.join("way"), true) {
            assert_eq!(call(&d.0.join("way").join("f"), b"old", b"new", &s), Refusal::NotTheFile as i32);
        }
        assert_eq!(std::fs::read(real.join("f")).unwrap(), b"old");
    }

    #[test]
    fn a_failed_write_leaves_the_old_bytes() {
        let d = dir("failed");
        let t = d.0.join("a");
        std::fs::write(&t, b"0123456789").unwrap();
        // Opened for reading only: the write fails as on a full disk, before anything is lost.
        let mut f = File::open(&t).unwrap();
        assert!(overwrite(&mut f, b"0123456789", b"0123456789 and more").is_err());
        assert_eq!(std::fs::read(&t).unwrap(), b"0123456789");
    }

    #[test]
    fn which_errors_it_helps_with() {
        assert!(!may_help(&std::io::Error::new(std::io::ErrorKind::PermissionDenied, "a is read-only")));
        assert!(!may_help(&std::io::Error::from_raw_os_error(2)));
    }
}
