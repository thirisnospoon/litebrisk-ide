//! Writing a whole archive out into a folder. Nothing lands outside of it: a name that leads
//! out is refused, links are made after every file is written, hard ones first, and none is
//! made through another link.

use crate::{form, open_zip, shown, tar, with_tar, Error, Form, Kind, Limited};
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// A longer target is no link.
const MAX_LINK: u64 = 4096;

/// Unpacks a zip, a tar or a `.tar.gz` into the empty folder `dir`, and stops once more than
/// `limit` bytes came out, whatever the headers say. The others are [`Error::Unsupported`].
pub fn unpack(path: &Path, dir: &Path, limit: u64) -> Result<(), Error> {
    match form(path)? {
        Form::Zip => unpack_zip(path, dir, limit),
        Form::By(program) => Err(Error::Unsupported(program.get_program().to_string_lossy().into_owned())),
        form => unpack_tar(path, form, dir, limit),
    }
}

/// Where the entry `name` goes, with its folder made.
fn place(dir: &Path, name: &str) -> Result<PathBuf, Error> {
    let mut to = dir.to_path_buf();
    for c in Path::new(name).components() {
        match c {
            Component::CurDir => {}
            Component::Normal(part) => {
                // A device (`con`) or a stream of a file (`a:b`) on Windows.
                let part = part.to_string_lossy();
                if !platform::fs::is_valid_name(&part) {
                    return Err(Error::Broken(format!("{} cannot be the name of a file here", shown(&part))));
                }
                to.push(&*part);
            }
            _ => return Err(Error::Broken(format!("{} leads out of the folder", shown(name)))),
        }
    }
    if let Some(parent) = to.parent().filter(|_| to != dir) {
        std::fs::create_dir_all(parent)?;
    }
    Ok(to)
}

/// The file's mode as the archive has it; its owner can always read it, or it could be neither
/// opened nor searched.
#[cfg(unix)]
fn set_mode(to: &Path, mode: u32) -> Result<(), Error> {
    use std::os::unix::fs::PermissionsExt;
    Ok(std::fs::set_permissions(to, std::fs::Permissions::from_mode(mode & 0o777 | 0o400))?)
}

fn unpack_zip(path: &Path, dir: &Path, limit: u64) -> Result<(), Error> {
    let never = AtomicBool::new(false);
    let mut z = open_zip(path)?;
    let mut left = limit;
    let mut links = Vec::new();
    for i in 0..z.len() {
        let mut entry = z.by_index(i)?;
        let to = place(dir, entry.name())?;
        if entry.is_dir() {
            std::fs::create_dir_all(&to)?;
        } else if entry.is_symlink() {
            let mut target = String::new();
            Limited { inner: &mut entry, left: MAX_LINK, cancel: &never }.read_to_string(&mut target)?;
            links.push((to, target));
        } else {
            left -= std::io::copy(&mut Limited { inner: &mut entry, left, cancel: &never }, &mut File::create(&to)?)?;
            #[cfg(unix)]
            if let Some(mode) = entry.unix_mode() {
                set_mode(&to, mode)?;
            }
        }
    }
    links.iter().try_for_each(|(at, target)| make_link(at, target, dir))
}

fn unpack_tar(path: &Path, form: Form, dir: &Path, limit: u64) -> Result<(), Error> {
    let never = AtomicBool::new(false);
    with_tar(path, form, &never, |r| {
        let mut tar = tar::Reader::new(r);
        let mut left = limit;
        let (mut hard, mut links) = (Vec::new(), Vec::new());
        while let Some(h) = tar.next()? {
            let to = place(dir, &h.name)?;
            match (h.kind, h.flag) {
                (Kind::Dir, _) => std::fs::create_dir_all(&to)?,
                (Kind::Link, b'1') => hard.push((to, place(dir, &h.link)?)),
                (Kind::Link, _) => links.push((to, h.link)),
                // Devices and pipes are nothing a project has.
                (Kind::File, b'3' | b'4' | b'6') => {}
                (Kind::File, _) => {
                    left = left.checked_sub(h.size).ok_or(Error::TooLarge)?;
                    std::io::copy(&mut tar.contents(), &mut File::create(&to)?)?;
                    #[cfg(unix)]
                    set_mode(&to, h.mode)?;
                }
            }
        }
        for (to, target) in hard {
            std::fs::hard_link(target, to)?;
        }
        links.iter().try_for_each(|(at, target)| make_link(at, target, dir))
    })
}

/// A link inside `dir`; one that leads out of it is refused. Windows gives links only to those
/// with the right to make them, so there the file holds the path, as Git does it.
pub(crate) fn make_link(at: &Path, target: &str, dir: &Path) -> Result<(), Error> {
    let mut depth = 0i64;
    // Below another link the folder is not where its name says, and `..` counts from there.
    let parents = at.parent().into_iter().flat_map(Path::ancestors).take_while(|p| *p != dir && p.starts_with(dir));
    let mut plain = true;
    for p in parents {
        depth += 1;
        plain &= !p.is_symlink();
    }
    // After a name, which may be another link, `..` leads to nobody knows where.
    let mut named = false;
    let inside = Path::new(target).components().all(|c| {
        match c {
            Component::Normal(_) => named = true,
            Component::ParentDir if named => return false,
            Component::ParentDir => depth -= 1,
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return false,
        }
        depth >= 0
    });
    if !inside || !plain {
        return Err(Error::Broken(format!("the link {} leads out of the folder", at.display())));
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, at)?;
    #[cfg(not(unix))]
    std::fs::write(at, target)?;
    Ok(())
}
