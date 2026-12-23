//! Links to lines of a file at a commit on the repository's web site (Copy GitHub Link).

use crate::{line_changes, GitError, LineChangeKind, Repo};
use std::fmt::Write;

/// A link to lines of a file at a commit, and what its reader may not see behind it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permalink {
    pub url: String,
    /// A remote-tracking branch has the commit.
    pub pushed: bool,
    /// The text in the editor is not the commit's.
    pub differs: bool,
}

#[derive(Debug)]
pub enum LinkError {
    /// The repository has no commit yet.
    NoCommit,
    /// The commit does not have the file.
    NotInCommit,
    NoRemote,
    /// No remote is on a site whose link format is known (the first remote's host, if any).
    UnknownHost(Option<String>),
    Git(GitError),
}

impl From<GitError> for LinkError {
    fn from(e: GitError) -> Self {
        LinkError::Git(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Site {
    GitHub,
    GitLab,
    Bitbucket,
}

/// Where a remote's repository is on the web. Never holds the user name, password or token of
/// the remote's URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebRepo {
    scheme: &'static str,
    /// With the port, when it is a web port.
    pub host: String,
    /// "owner/repo"
    pub path: String,
}

impl WebRepo {
    pub fn parse(remote: &str) -> Option<WebRepo> {
        let remote = remote.trim();
        let (scheme, ssh, authority, path) = match remote.split_once("://") {
            Some((scheme, rest)) => {
                let (scheme, ssh) = match scheme.to_ascii_lowercase().as_str() {
                    "https" => ("https", false),
                    "http" => ("http", false),
                    "ssh" | "git+ssh" | "ssh+git" => ("https", true),
                    "git" => ("https", true),
                    _ => return None,
                };
                let (authority, path) = rest.split_once('/')?;
                (scheme, ssh, authority, path)
            }
            // git@host:owner/repo.git; one letter before the colon is a Windows drive.
            None => {
                let (authority, path) = remote.split_once(':')?;
                if authority.len() < 2 || authority.contains(['/', '\\']) {
                    return None;
                }
                ("https", true, authority, path)
            }
        };
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h).to_ascii_lowercase();
        // The port of an SSH server says nothing about the web site's.
        let host = match host.split_once(':') {
            Some((h, _)) if ssh => h.to_string(),
            _ => host,
        };
        let host = if ssh { web_host(&host)? } else { host };
        if host.is_empty() || !host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':')) {
            return None;
        }
        let path = path.split(['?', '#']).next()?.trim_matches('/');
        let path = path.strip_suffix(".git").unwrap_or(path).trim_end_matches('/');
        path.contains('/').then(|| WebRepo { scheme, host, path: encode(path, true) })
    }

    /// `gitlab`: the hosts that are known to be GitLab servers, whatever their names.
    fn site(&self, gitlab: &[String]) -> Option<Site> {
        if gitlab.contains(&self.host) {
            return Some(Site::GitLab);
        }
        let host = self.host.split(':').next()?;
        if host.contains("github") || host.ends_with(".ghe.com") {
            Some(Site::GitHub)
        } else if host.contains("gitlab") {
            Some(Site::GitLab)
        } else {
            // Bitbucket Data Center has other links than bitbucket.org.
            (host == "bitbucket.org").then_some(Site::Bitbucket)
        }
    }

    /// The page of `rel` at the commit `sha`, at the 1-based `lines` (first, last).
    fn blob_url(&self, sha: &str, rel: &str, (first, last): (usize, usize), gitlab: &[String]) -> Option<String> {
        let site = self.site(gitlab)?;
        let dir = match site {
            Site::GitHub => "blob",
            Site::GitLab => "-/blob",
            Site::Bitbucket => "src",
        };
        let mut url = format!("{}://{}/{}/{dir}/{sha}/{}", self.scheme, self.host, self.path, encode(rel, false));
        // A rendered Markdown page has no line numbers to go to.
        let lower = rel.to_ascii_lowercase();
        if site != Site::Bitbucket && (lower.ends_with(".md") || lower.ends_with(".markdown")) {
            url.push_str("?plain=1");
        }
        let (start, to) = match site {
            Site::GitHub => ("#L", "-L"),
            Site::GitLab => ("#L", "-"),
            Site::Bitbucket => ("#lines-", ":"),
        };
        let _ = write!(url, "{start}{first}");
        if last > first {
            let _ = write!(url, "{to}{last}");
        }
        Some(url)
    }
}

/// The web host of an SSH host: the services' SSH-over-443 hosts, and the usual names of a
/// second account in `~/.ssh/config` ("github.com-work"). None for other SSH aliases.
fn web_host(ssh: &str) -> Option<String> {
    for (site, alt) in [("github.com", "ssh.github.com"), ("gitlab.com", "altssh.gitlab.com"), ("bitbucket.org", "altssh.bitbucket.org")] {
        if ssh == alt || ssh.strip_prefix(site).is_some_and(|r| r.starts_with('-')) {
            return Some(site.to_string());
        }
    }
    ssh.contains('.').then(|| ssh.to_string())
}

/// Percent-encodes a path. `encoded`: it comes from a URL, so its `%` stay.
fn encode(path: &str, encoded: bool) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'.' | b'_' | b'~') || (encoded && b == b'%') {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// The line (0-based) of the base text that `line` of the changed text is, by the `changes`
/// between them (sorted, as [`line_changes`] gives them). None for an added or modified line.
pub fn base_line(changes: &[crate::LineChange], line: usize) -> Option<usize> {
    let mut shift = 0isize;
    for c in changes {
        if c.lines.start > line {
            break;
        }
        if c.kind != LineChangeKind::Deleted && c.lines.contains(&line) {
            return None;
        }
        shift += c.base.len() as isize - c.lines.len() as isize;
    }
    line.checked_add_signed(shift)
}

/// The other way round: the line of the changed text that `line` of the base is. None for a
/// line that was changed or deleted.
pub fn changed_line(changes: &[crate::LineChange], line: usize) -> Option<usize> {
    let mut shift = 0isize;
    for c in changes {
        if c.base.start > line {
            break;
        }
        if c.base.contains(&line) {
            return None;
        }
        shift += c.lines.len() as isize - c.base.len() as isize;
    }
    line.checked_add_signed(shift)
}

impl Repo {
    /// A link to the 1-based `lines` (first, last) of `rel` at `rev` (HEAD, or the commit an
    /// editor shows the file at). `text` is the editor's: its lines are looked up in the
    /// commit's text, so edits above the selection do not move the link. `gitlab`: hosts of the
    /// user's own GitLab servers.
    pub fn permalink(&self, rel: &str, rev: Option<&str>, text: &str, lines: (usize, usize), gitlab: &[String]) -> Result<Permalink, LinkError> {
        let commit = format!("{}^{{commit}}", rev.unwrap_or("HEAD"));
        let sha = self.git(&["rev-parse", "--verify", "--quiet", "--end-of-options", &commit]).map_err(|_| LinkError::NoCommit)?.trim().to_string();
        let base = self.file_at(&sha, rel)?.ok_or(LinkError::NotInCommit)?;
        let differs = base != text;
        let lines = match differs {
            false => lines,
            true => {
                let changes = line_changes(&base, text);
                let at = |l: usize| base_line(&changes, l.saturating_sub(1)).map(|l| l + 1);
                at(lines.0).zip(at(lines.1)).unwrap_or(lines)
            }
        };
        let (repo, pushed) = self.web_repo(&sha, gitlab)?;
        let url = repo.blob_url(&sha, rel, lines, gitlab).ok_or_else(|| LinkError::UnknownHost(Some(repo.host.clone())))?;
        Ok(Permalink { url, pushed, differs })
    }

    /// The remote to link to, and whether it has the commit `sha`: of the remotes on a known
    /// site one that has the commit, then the current branch's, then origin.
    fn web_repo(&self, sha: &str, gitlab: &[String]) -> Result<(WebRepo, bool), LinkError> {
        let remotes = self.remotes()?;
        if remotes.is_empty() {
            return Err(LinkError::NoRemote);
        }
        let having = self.git(&["for-each-ref", "--format=%(refname)", "--contains", sha, "refs/remotes"])?;
        let heads = self.git(&["for-each-ref", "--format=%(HEAD)%(upstream:remotename)", "refs/heads"])?;
        let upstream = heads.lines().find_map(|l| l.strip_prefix('*')).unwrap_or("").trim();
        let mut found: Vec<(bool, bool, bool, WebRepo)> = Vec::new();
        let mut unknown = None;
        for name in &remotes {
            let Some(repo) = self.git(&["remote", "get-url", "--", name]).ok().and_then(|u| WebRepo::parse(&u)) else { continue };
            if repo.site(gitlab).is_none() {
                unknown.get_or_insert(repo.host);
                continue;
            }
            let prefix = format!("refs/remotes/{name}/");
            let pushed = having.lines().any(|r| r.starts_with(&prefix));
            found.push((!pushed, name != upstream, name != "origin", repo));
        }
        found.sort_by_key(|f| (f.0, f.1, f.2));
        found.into_iter().next().map(|(missing, _, _, repo)| (repo, !missing)).ok_or(LinkError::UnknownHost(unknown))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    fn link(remote: &str, rel: &str, lines: (usize, usize)) -> Option<String> {
        WebRepo::parse(remote)?.blob_url(SHA, rel, lines, &["git.own.example".to_string()])
    }

    #[test]
    fn links_of_the_known_sites() {
        let gh = format!("https://github.com/o/r/blob/{SHA}/src/a.py#L3-L8");
        for remote in [
            "https://github.com/o/r.git",
            "https://github.com/o/r/",
            "git@github.com:o/r.git",
            "ssh://git@github.com/o/r.git",
            "ssh://git@ssh.github.com:443/o/r.git",
            "git@github.com-work:o/r.git",
        ] {
            assert_eq!(link(remote, "src/a.py", (3, 8)).as_deref(), Some(gh.as_str()), "{remote}");
        }
        assert_eq!(link("git@github.com:o/r.git", "a.py", (3, 3)), Some(format!("https://github.com/o/r/blob/{SHA}/a.py#L3")));
        assert_eq!(link("git@gitlab.com:g/sub/r.git", "a.py", (3, 8)), Some(format!("https://gitlab.com/g/sub/r/-/blob/{SHA}/a.py#L3-8")));
        assert_eq!(link("git@bitbucket.org:o/r.git", "a.py", (3, 8)), Some(format!("https://bitbucket.org/o/r/src/{SHA}/a.py#lines-3:8")));
        assert_eq!(link("ssh://git@github.corp.example:2222/o/r", "a.py", (1, 1)), Some(format!("https://github.corp.example/o/r/blob/{SHA}/a.py#L1")));
        assert_eq!(link("http://gitlab:8080/o/r.git", "a.py", (1, 1)), Some(format!("http://gitlab:8080/o/r/-/blob/{SHA}/a.py#L1")));
        assert_eq!(link("https://acme.ghe.com/o/r", "README.md", (2, 2)), Some(format!("https://acme.ghe.com/o/r/blob/{SHA}/README.md?plain=1#L2")));
    }

    #[test]
    fn lines_there_and_back() {
        let (base, now) = ("a\nb\nc\nd\ne\n", "new\na\nB\nc\ne\n");
        let c = crate::line_changes(base, now);
        assert_eq!((0..5).map(|l| changed_line(&c, l)).collect::<Vec<_>>(), [Some(1), None, Some(3), None, Some(4)]);
        for l in 0..5 {
            if let Some(n) = changed_line(&c, l) {
                assert_eq!(base_line(&c, n), Some(l));
            }
        }
        assert_eq!(changed_line(&[], 7), Some(7));
    }

    #[test]
    fn credentials_stay_out() {
        for remote in [
            "https://user:s3cret@github.com/o/r.git",
            "https://s3cret@github.com/o/r.git",
            "https://user:s3cret@x@github.com/o/r.git",
            "https://github.com/o/r.git?token=s3cret",
        ] {
            assert_eq!(link(remote, "a.py", (1, 1)), Some(format!("https://github.com/o/r/blob/{SHA}/a.py#L1")), "{remote}");
        }
    }

    #[test]
    fn an_own_gitlab_server_by_its_known_host() {
        let url = format!("https://git.own.example/g/sub/r/-/blob/{SHA}/a.py#L1-3");
        assert_eq!(link("git@git.own.example:g/sub/r.git", "a.py", (1, 3)), Some(url));
        assert_eq!(link("git@git.other.example:g/r.git", "a.py", (1, 3)), None);
    }

    #[test]
    fn no_link_without_a_known_site() {
        for remote in ["C:\\repos\\r.git", "C:/repos/o/r.git", "/srv/o/r.git", "../o/r", "file:///srv/o/r.git", "work:o/r.git", "https://git.example.com/o/r.git", "https://github.com/r"] {
            assert_eq!(link(remote, "a.py", (1, 1)), None, "{remote}");
        }
    }

    #[test]
    fn paths_are_encoded() {
        assert_eq!(link("git@github.com:o/r.git", "a b/#1?.py", (1, 1)), Some(format!("https://github.com/o/r/blob/{SHA}/a%20b/%231%3F.py#L1")));
        assert_eq!(encode("é%", false), "%C3%A9%25");
    }

    #[test]
    fn lines_of_the_base_text() {
        let base = "a\nb\nc\nd\ne\n";
        let changes = line_changes(base, "new\na\nB\nc\ne\n");
        let at = |l| base_line(&changes, l);
        assert_eq!((at(0), at(1), at(2), at(3), at(4)), (None, Some(0), None, Some(2), Some(4)));
        assert_eq!(base_line(&[], 7), Some(7));
    }
}
