//! Which service the project is on, from the remotes in `.git/config`. Read from the disk,
//! without a process: it decides whether the stripe shows the window's button.

use git::github::Service;
use git::WebRepo;
use std::path::{Path, PathBuf};

/// The project's repository on a service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// None: no known service, but a remote on a host that may be a GitLab server.
    pub service: Option<Service>,
    /// The remote's name in Git.
    pub remote: String,
    pub host: String,
    /// `group/subgroup/project`.
    pub path: String,
}

/// The configuration of the repository at `root` (a worktree's is the main one's).
fn config_file(root: &Path) -> Option<PathBuf> {
    let dot = root.join(".git");
    if dot.is_dir() {
        return Some(dot.join("config"));
    }
    // A worktree or submodule: `gitdir: <dir>`, whose `commondir` names the main one.
    let text = std::fs::read_to_string(&dot).ok()?;
    let dir = root.join(text.strip_prefix("gitdir:")?.trim());
    Some(match std::fs::read_to_string(dir.join("commondir")) {
        Ok(c) => dir.join(c.trim()).join("config"),
        Err(_) => dir.join("config"),
    })
}

/// The remotes (name, URL) of a Git configuration.
fn remotes(config: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut remote: Option<String> = None;
    for line in config.lines().map(str::trim) {
        if let Some(section) = line.strip_prefix('[') {
            remote = section.strip_prefix("remote \"").and_then(|s| s.split_once("\"]")).map(|s| s.0.to_string());
        } else if let (Some(name), Some((key, value))) = (&remote, line.split_once('=')) {
            if key.trim().eq_ignore_ascii_case("url") {
                out.push((name.clone(), value.trim().trim_matches('"').to_string()));
            }
        }
    }
    out
}

/// None without a remote on the web. A github.com remote decides for GitHub; then a remote on
/// a known GitLab host; `origin` before the others.
pub fn detect(root: &Path) -> Option<Found> {
    detect_in(&std::fs::read_to_string(config_file(root)?).ok()?, &gitlab_hosts())
}

fn detect_in(config: &str, gitlab: &[String]) -> Option<Found> {
    let mut all: Vec<Found> = remotes(config)
        .into_iter()
        .filter_map(|(remote, url)| {
            let repo = WebRepo::parse(&url)?;
            let name = repo.host.split(':').next().unwrap_or_default();
            let service = if url.contains("github.com") {
                Some(Service::GitHub)
            } else if gitlab.contains(&repo.host) || name.contains("gitlab") {
                Some(Service::GitLab)
            } else {
                None
            };
            Some(Found { service, remote, host: repo.host, path: repo.path })
        })
        .collect();
    all.sort_by_key(|f| {
        let rank = match f.service {
            Some(Service::GitHub) => 0,
            Some(Service::GitLab) => 1,
            None => 2,
        };
        (rank, f.remote != "origin")
    });
    all.into_iter().next()
}

fn hosts_file() -> PathBuf {
    platform::dirs::config_dir().join("gitlab.json")
}

/// The user's own GitLab servers whose names do not say what they are.
pub fn gitlab_hosts() -> Vec<String> {
    std::fs::read_to_string(hosts_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Remembers `host` as a GitLab server, for every project.
pub fn remember_gitlab_host(host: &str) -> std::io::Result<()> {
    let mut hosts = gitlab_hosts();
    if host.contains("gitlab") || hosts.iter().any(|h| h == host) {
        return Ok(());
    }
    hosts.push(host.to_string());
    std::fs::create_dir_all(platform::dirs::config_dir())?;
    platform::fs::write_atomic(&hosts_file(), serde_json::to_string(&hosts)?.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(config: &str) -> Option<(Option<Service>, String, String, String)> {
        detect_in(config, &["git.own.example".into()]).map(|f| (f.service, f.remote, f.host, f.path))
    }

    #[test]
    fn the_service_of_the_remotes() {
        let lab = "[core]\n\tbare = false\n[remote \"up\"]\n\turl = https://gitlab.com/a/b.git\n[remote \"origin\"]\n\tfetch = +refs/heads/*\n\turl = git@gitlab.com:g/sub/r.git\n[branch \"main\"]\n\tremote = origin\n";
        assert_eq!(found(lab), Some((Some(Service::GitLab), "origin".into(), "gitlab.com".into(), "g/sub/r".into())));
        let both = format!("{lab}[remote \"gh\"]\r\n\turl = https://github.com/o/r\r\n");
        assert_eq!(found(&both).map(|f| f.0), Some(Some(Service::GitHub)));
        let own = "[remote \"origin\"]\n url = ssh://git@git.own.example:2222/g/r.git\n";
        assert_eq!(found(own), Some((Some(Service::GitLab), "origin".into(), "git.own.example".into(), "g/r".into())));
        let other = "[remote \"origin\"]\n url = https://user:secret@git.other.example:8443/g/r.git\n";
        assert_eq!(found(other), Some((None, "origin".into(), "git.other.example:8443".into(), "g/r".into())));
        assert_eq!(found("[remote \"origin\"]\n url = C:/repos/r.git\n"), None);
        assert_eq!(found("not a config"), None);
        assert_eq!(found(""), None);
    }
}
