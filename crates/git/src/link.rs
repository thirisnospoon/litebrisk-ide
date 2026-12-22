//! A link to a repository found in copied text: what to clone, without any secret in it.

/// Longer text is not a link.
const MAX_LEN: usize = 2048;

/// First path parts of the hosts' own pages, which look like an owner.
const SITE_PAGES: &[&str] = &[
    "about", "apps", "codespaces", "collections", "contact", "customer-stories", "dashboard", "enterprise", "events", "explore", "features", "groups", "help",
    "issues", "login", "marketplace", "new", "notifications", "orgs", "pricing", "product", "pulls", "search", "security", "settings", "signup", "site",
    "sponsors", "stars", "topics", "trending", "users", "account", "repo", "workspaces",
];

/// A repository to clone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoLink {
    /// The address for `git clone`, with no password or token in it.
    pub url: String,
    /// The copied link held a user name or a password that `url` leaves out.
    pub credentials: bool,
}

/// The repository `text` points to, if the text is nothing but such a link: a repository page
/// on GitHub, GitLab or Bitbucket (its root or a branch), any http(s), ssh or git address that
/// ends with `.git`, or the short ssh form `git@host:owner/repo.git`. `git clone <link>` is
/// taken too.
pub fn repo_link(text: &str) -> Option<RepoLink> {
    if text.len() > MAX_LEN {
        return None;
    }
    let text = text.trim();
    let text = text.strip_prefix("git clone ").map_or(text, str::trim);
    if text.is_empty() || text.starts_with('-') || !text.bytes().all(|b| b.is_ascii_graphic()) || text.contains(['"', '\'', '<', '>', '`', '\\']) {
        return None;
    }
    match text.split_once("://") {
        Some((scheme, rest)) => with_scheme(&scheme.to_ascii_lowercase(), rest),
        None => scp_form(text),
    }
}

fn with_scheme(scheme: &str, rest: &str) -> Option<RepoLink> {
    let web = matches!(scheme, "http" | "https");
    if !web && !matches!(scheme, "ssh" | "git+ssh" | "git") {
        return None;
    }
    let rest = rest.split(['?', '#']).next()?;
    let (authority, path) = rest.split_once('/')?;
    let (user, host) = authority.rsplit_once('@').map_or((None, authority), |(u, h)| (Some(u), h));
    if !is_host(host) {
        return None;
    }
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if web {
        let path = match hosted(host, &parts) {
            Some(p) => p,
            None => named_git(&parts)?,
        };
        return Some(RepoLink { url: format!("{scheme}://{host}/{path}"), credentials: user.is_some() });
    }
    // The user of an ssh address says who connects; only its password is a secret.
    let (name, password) = match user {
        Some(u) => u.split_once(':').map_or((u, false), |(n, _)| (n, true)),
        None => ("", false),
    };
    let path = if service(host).is_some() { hosted(host, &parts)? } else { named_git(&parts)? };
    let at = if name.is_empty() { String::new() } else { format!("{name}@") };
    Some(RepoLink { url: format!("{scheme}://{at}{host}/{path}"), credentials: password })
}

/// `git@github.com:owner/repo.git`.
fn scp_form(text: &str) -> Option<RepoLink> {
    let (user, rest) = text.split_once('@')?;
    let (host, path) = rest.split_once(':')?;
    if user.is_empty() || !user.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)) || !is_host(host) || host.contains(':') {
        return None;
    }
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let known = service(host).is_some() && parts.len() >= 2;
    if !known && !path.ends_with(".git") || path.starts_with('-') {
        return None;
    }
    named_git(&parts).or_else(|| known.then(String::new))?;
    Some(RepoLink { url: text.to_string(), credentials: false })
}

fn is_host(host: &str) -> bool {
    let (name, port) = host.split_once(':').unwrap_or((host, "0"));
    !name.is_empty() && !name.starts_with(['-', '.']) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-.".contains(&b)) && port.parse::<u16>().is_ok()
}

#[derive(Clone, Copy, PartialEq)]
enum Service {
    GitHub,
    GitLab,
    Bitbucket,
}

fn service(host: &str) -> Option<Service> {
    let host = host.to_ascii_lowercase();
    let host = host.split(':').next().unwrap_or_default().trim_start_matches("www.");
    match host {
        "github.com" => Some(Service::GitHub),
        "bitbucket.org" => Some(Service::Bitbucket),
        // Companies run GitLab under their own name, mostly `gitlab.<company>`.
        h if h == "gitlab.com" || h.starts_with("gitlab.") => Some(Service::GitLab),
        _ => None,
    }
}

/// The repository's path of a page on a known host: its root or a branch, not an issue, a file
/// or a page of the site.
fn hosted(host: &str, parts: &[&str]) -> Option<String> {
    let service = service(host)?;
    if parts.len() < 2 || SITE_PAGES.contains(&parts[0].to_ascii_lowercase().as_str()) || parts.iter().any(|p| matches!(*p, "." | "..")) {
        return None;
    }
    let repo = match service {
        Service::GitHub if parts.len() == 2 || parts[2] == "tree" => &parts[..2],
        Service::Bitbucket if parts.len() == 2 || parts.len() <= 4 && parts[2] == "src" => &parts[..2],
        // Groups nest; `/-/` ends the project's path.
        Service::GitLab => match parts.iter().position(|p| *p == "-") {
            Some(at) if at >= 2 && parts.get(at + 1) == Some(&"tree") => &parts[..at],
            Some(_) => return None,
            None => parts,
        },
        _ => return None,
    };
    let path = repo.join("/");
    Some(if path.ends_with(".git") { path } else { format!("{path}.git") })
}

fn named_git(parts: &[&str]) -> Option<String> {
    let last = parts.last()?;
    (last.len() > 4 && last.ends_with(".git") && !parts.contains(&"..")).then(|| parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Option<String> {
        repo_link(text).map(|l| l.url)
    }

    #[test]
    fn pages_and_addresses() {
        for (text, want) in [
            ("https://github.com/psf/requests", "https://github.com/psf/requests.git"),
            ("  https://github.com/psf/requests/ \r\n", "https://github.com/psf/requests.git"),
            ("https://www.github.com/psf/requests?tab=readme#install", "https://www.github.com/psf/requests.git"),
            ("https://github.com/psf/requests/tree/main/docs", "https://github.com/psf/requests.git"),
            ("https://gitlab.com/group/sub/app/-/tree/main", "https://gitlab.com/group/sub/app.git"),
            ("https://gitlab.company.org/team/app", "https://gitlab.company.org/team/app.git"),
            ("https://bitbucket.org/team/app/src/master/", "https://bitbucket.org/team/app.git"),
            ("https://git.example.org:8443/a/b.git", "https://git.example.org:8443/a/b.git"),
            ("git@github.com:psf/requests.git", "git@github.com:psf/requests.git"),
            ("git@github.com:psf/requests", "git@github.com:psf/requests"),
            ("me@host.example:repos/app.git", "me@host.example:repos/app.git"),
            ("ssh://git@host.example:2222/a/app.git", "ssh://git@host.example:2222/a/app.git"),
            ("git clone https://github.com/psf/requests.git", "https://github.com/psf/requests.git"),
        ] {
            assert_eq!(url(text).as_deref(), Some(want), "{text}");
        }
    }

    #[test]
    fn secrets_are_left_out() {
        for text in ["https://user:ghp_secret@github.com/a/b", "https://ghp_secret@github.com/a/b.git", "https://x:p@ss@github.com/a/b.git"] {
            let l = repo_link(text).unwrap();
            assert_eq!(l, RepoLink { url: "https://github.com/a/b.git".into(), credentials: true }, "{text}");
        }
        let l = repo_link("ssh://git:hunter2@host.example/a.git").unwrap();
        assert_eq!(l, RepoLink { url: "ssh://git@host.example/a.git".into(), credentials: true });
        // A token in the query goes as well.
        assert_eq!(url("https://git.example.org/a.git?private_token=abc").as_deref(), Some("https://git.example.org/a.git"));
    }

    #[test]
    fn everything_else_is_no_link() {
        let long = format!("https://github.com/a/{}", "b".repeat(MAX_LEN));
        for text in [
            "",
            "hello",
            "https://github.com",
            "https://github.com/psf",
            "https://github.com/settings/tokens",
            "https://github.com/psf/requests/issues/1",
            "https://github.com/psf/requests/blob/main/setup.py",
            "https://example.org/a/b",
            "https://github.com/a/b and more",
            "https://github.com/a/b\nhttps://github.com/c/d",
            "https://github.com/a/../b.git",
            "file:///C:/repo.git",
            "ext::sh -c touch% /tmp/x.git",
            "--upload-pack=x@h:a.git",
            "https://-oProxyCommand=x/a.git",
            "me@-host:a.git",
            "C:\\repo.git",
            "someone@example.org",
            "https://github.com/автор/репозиторий",
            "https:///a.git",
            long.as_str(),
        ] {
            assert_eq!(url(text), None, "{text}");
        }
    }
}
