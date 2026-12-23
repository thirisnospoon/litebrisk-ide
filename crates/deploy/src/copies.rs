//! Files of the server that are open in the editor: each is a copy in a folder of its own in
//! the project's state folder, with a note of where it belongs and how both were after the last
//! transfer. The note is on the disk, so a copy that comes back with the last session still
//! goes to its server when it is saved.

use crate::browse::split;
use crate::config::{Config, Pair, Stamp};
use crate::server::Server;
use compare::Progress;
use i18n::trf;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const FOLDER: &str = "remote-files";
const NOTE: &str = ".server.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Copy {
    pub host: String,
    /// On the server, absolute.
    pub path: String,
    last: Pair,
    #[serde(skip)]
    pub file: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Sent {
    Done,
    /// The file here is as it was sent last.
    Nothing,
    /// The file on the server is not the one that was opened: nothing was written.
    Changed,
}

fn note_of(file: &Path) -> Option<PathBuf> {
    Some(file.parent()?.join(NOTE))
}

impl Copy {
    /// What `file` is a copy of; None for every other file.
    pub fn of(root: &Path, file: &Path) -> Option<Copy> {
        if !file.starts_with(project::state_file(root, FOLDER)) {
            return None;
        }
        let mut c: Copy = serde_json::from_str(&std::fs::read_to_string(note_of(file)?).ok()?).ok()?;
        c.file = file.to_path_buf();
        Some(c)
    }

    /// `host:/path`, for messages.
    pub fn place(&self) -> String {
        format!("{}:{}", self.host, self.path)
    }

    /// Changes that the server does not have.
    pub fn is_unsent(&self) -> bool {
        Stamp::local(&self.file).ok().flatten() != Some(self.last.local)
    }

    fn save(&self) -> Result<(), String> {
        let note = note_of(&self.file).unwrap_or_default();
        let text = serde_json::to_string(self).unwrap_or_default();
        platform::fs::write_atomic(&note, text.as_bytes()).map_err(|e| e.to_string())
    }

    /// Connects to the copy's own server, whatever the project is set up for now.
    pub fn connect(&self, progress: &Arc<Progress>) -> Result<Server, String> {
        Server::connect(&Config { host: self.host.clone(), folder: "/".into(), ..Config::default() }, progress)
    }

    /// Sends the file to its place on the server. `force`: over whatever is there now.
    pub fn send(&mut self, server: &mut Server, force: bool, progress: &Progress) -> Result<Sent, String> {
        if !force && !self.is_unsent() {
            return Ok(Sent::Nothing);
        }
        let known = if force { server.file_stat(&self.path) } else { Ok(Some(self.last.remote)) };
        match known.and_then(|k| server.send_over(&self.file, &self.path, k, progress)).map_err(|e| server.error(e))? {
            None => Ok(Sent::Changed),
            Some(pair) => {
                self.last = pair;
                self.save()?;
                Ok(Sent::Done)
            }
        }
    }
}

/// The server's file as a local copy to edit. A copy with changes that were not sent is given
/// as it is.
pub fn open(server: &mut Server, root: &Path, host: &str, path: &str, max: u64, progress: &Progress) -> Result<Copy, String> {
    let file = place_for(root, host, path);
    let known = Copy::of(root, &file);
    if let Some(c) = known.clone().filter(|c| c.file.is_file() && c.is_unsent()) {
        return Ok(c);
    }
    let there = server.file_stat(path).map_err(|e| server.error(e))?.ok_or_else(|| trf("{file} is not on the server", &[("file", path)]))?;
    if let Some(c) = known.filter(|c| c.last.remote == there && !c.is_unsent()) {
        return Ok(c);
    }
    if there.size > max {
        return Err(trf("{file} is too large to open from the server: download it", &[("file", path)]));
    }
    let over = Stamp::local(&file).map_err(|e| e.to_string())?;
    let last = server.fetch_file(path, &file, over, progress).map_err(|e| server.error(e))?;
    let copy = Copy { host: host.into(), path: path.into(), last, file };
    copy.save()?;
    Ok(copy)
}

/// The same place for the same file of the server, under its name where this system can have it.
fn place_for(root: &Path, host: &str, path: &str) -> PathBuf {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64; // FNV-1a: the name has to be the same in the next version too
    for b in host.bytes().chain([0]).chain(path.bytes()) {
        hash = (hash ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
    }
    let name = split(path).1;
    let name = if platform::fs::is_valid_name(name) { name.to_string() } else { name.replace(|c: char| !c.is_alphanumeric() && !"-_.".contains(c), "_").trim_end_matches('.').to_string() };
    let name = if platform::fs::is_valid_name(&name) && name != NOTE { name } else { "file".to_string() };
    project::state_file(root, FOLDER).join(format!("{hash:016x}")).join(name)
}

/// Removes the copies that the server has as they are, except those in `open`.
pub fn clean(root: &Path, open: &[PathBuf]) {
    let Ok(dirs) = std::fs::read_dir(project::state_file(root, FOLDER)) else { return };
    for dir in dirs.flatten().map(|d| d.path()) {
        if open.iter().any(|o| o.starts_with(&dir)) {
            continue;
        }
        let files = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|f| f.path());
        let copies: Vec<Option<Copy>> = files.filter(|f| f.file_name() != Some(NOTE.as_ref())).map(|f| Copy::of(root, &f)).collect();
        if copies.iter().all(|c| c.as_ref().is_some_and(|c| !c.is_unsent())) {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
