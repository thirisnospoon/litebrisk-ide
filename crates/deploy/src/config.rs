//! Where a project is deployed, and how its files were on both sides after the last transfer.
//! Both are kept outside the project: a cloned repository cannot say where files are sent.

use i18n::{tr, trf};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

const CONFIG: &str = "deployment.json";
const MEMORY: &str = "deployment-state.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    /// What `ssh` takes: an alias from `~/.ssh/config` or `user@host`, optionally `:port`.
    pub host: String,
    /// The project's folder on the server: absolute, or in the home folder.
    pub folder: String,
    /// Globs of files and folders that are never transferred or compared.
    #[serde(default)]
    pub excluded: Vec<String>,
    #[serde(default)]
    pub upload_on_save: bool,
}

impl Default for Config {
    fn default() -> Self {
        // A server has its own environment and secrets.
        let excluded = [".env", "venv", ".litebrisk-ide", ".idea", ".vscode"].map(String::from).to_vec();
        Self { host: String::new(), folder: String::new(), excluded, upload_on_save: false }
    }
}

impl Config {
    /// None when the project is not set up for deployment.
    pub fn load(root: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(project::state_file(root, CONFIG)).ok()?;
        serde_json::from_str::<Self>(&text).ok().filter(|c| c.check().is_ok())
    }

    pub fn save(&self, root: &Path) -> std::io::Result<()> {
        project::create_state_dir(root)?;
        platform::fs::write_atomic(&project::state_file(root, CONFIG), serde_json::to_string_pretty(self)?.as_bytes())
    }

    pub fn remove(root: &Path) -> std::io::Result<()> {
        for f in [CONFIG, MEMORY] {
            match std::fs::remove_file(project::state_file(root, f)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }

    pub fn check(&self) -> Result<(), String> {
        let host = self.host.trim();
        if host.is_empty() {
            return Err(tr("Enter the server's host").into());
        }
        // Containers and WSL are places for interpreters, reached in other ways than SFTP.
        let other = run::wsl::distro_of(host).is_some() || run::ssh::container_of(host).is_some();
        if other || run::ssh::check_host(host).is_err() || host.contains(char::is_whitespace) {
            return Err(trf("{host} is not a host for SSH", &[("host", host)]));
        }
        if self.folder.trim().is_empty() {
            return Err(tr("Enter the folder on the server").into());
        }
        if self.folder.contains('\0') || self.folder.split('/').any(|p| p == "..") {
            return Err(tr("The folder on the server cannot have \"..\" in its path").into());
        }
        Ok(())
    }

    /// `host:/folder`, for messages.
    pub fn place(&self) -> String {
        format!("{}:{}", self.host, self.folder)
    }
}

/// A file's size and time as one side tells them (milliseconds here, whole seconds there).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub size: u64,
    pub mtime: i64,
}

impl Stamp {
    /// None when there is no file at `path`.
    pub fn local(path: &Path) -> std::io::Result<Option<Stamp>> {
        match std::fs::metadata(path) {
            Ok(m) if m.is_file() => Ok(Some(Stamp { size: m.len(), mtime: compare::mtime_ms(&m) })),
            Ok(_) => Err(std::io::Error::other(tr("There is a folder of this name"))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pair {
    pub local: Stamp,
    pub remote: Stamp,
}

/// Every transferred file as it was on both sides right after its last transfer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Memory {
    host: String,
    folder: String,
    pub files: BTreeMap<String, Pair>,
    /// Unfinished uploads under their temporary names, which a lost connection left there: the
    /// next upload removes them. Paths in the folder.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) left: Vec<String>,
}

impl Memory {
    /// What is known about this server; nothing when the memory is of another one.
    pub fn load(root: &Path, cfg: &Config) -> Self {
        std::fs::read_to_string(project::state_file(root, MEMORY))
            .ok()
            .and_then(|t| serde_json::from_str::<Self>(&t).ok())
            .filter(|m| m.host == cfg.host && m.folder == cfg.folder)
            .unwrap_or_else(|| Self { host: cfg.host.clone(), folder: cfg.folder.clone(), files: BTreeMap::new(), left: Vec::new() })
    }

    pub fn save(&self, root: &Path) -> std::io::Result<()> {
        project::create_state_dir(root)?;
        platform::fs::write_atomic(&project::state_file(root, MEMORY), serde_json::to_string(self)?.as_bytes())
    }

    /// Files that were transferred and changed here since, and those that are gone here.
    pub fn changed_here(&self, root: &Path) -> (Vec<String>, Vec<String>) {
        let (mut changed, mut gone) = (Vec::new(), Vec::new());
        for (rel, p) in &self.files {
            match Stamp::local(&root.join(rel)) {
                Ok(Some(s)) if s == p.local => {}
                Ok(None) => gone.push(rel.clone()),
                _ => changed.push(rel.clone()),
            }
        }
        (changed, gone)
    }
}
