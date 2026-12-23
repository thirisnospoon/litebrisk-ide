//! A draft of a pull request's description, from the commits, the changed files and the issues
//! they name, laid out by the repository's own template if it has one.
//!
//! The text is English: it goes to the service, not to the window. It says what is there and
//! does not claim that tests were run.

use crate::github::Service;
use crate::{FileChange, FileStatus, GitError, Repo, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

const MAX_TEMPLATE: u64 = 64 * 1024;
/// Commits and files named one by one.
const SHOWN: usize = 30;
const SHOWN_FILES: usize = 12;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Description {
    pub text: String,
    pub commits: usize,
    /// The template it follows, relative to the repository.
    pub template: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Message {
    subject: String,
    body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Issue {
    /// "#12", "PROJ-7"
    name: String,
    /// A message says that the change closes it.
    closes: bool,
}

/// The template of the service, in the places it looks at.
fn template(root: &Path, service: Service) -> Option<(String, String)> {
    let find = |dir: &str, name: &str| -> Option<PathBuf> {
        // The names are found in any case, as the services do.
        std::fs::read_dir(root.join(dir)).ok()?.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name)))
    };
    let places: &[(&str, &str)] = match service {
        Service::GitHub => &[(".github", "pull_request_template.md"), ("", "pull_request_template.md"), ("docs", "pull_request_template.md")],
        Service::GitLab => &[(".gitlab/merge_request_templates", "default.md")],
    };
    let path = places.iter().find_map(|(d, n)| find(d, n))?;
    // Not through a link: what it points to could be any file of this computer.
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX_TEMPLATE {
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?.replace("\r\n", "\n");
    let rel = path.strip_prefix(root).ok()?.to_string_lossy().replace('\\', "/");
    (!text.trim().is_empty()).then(|| (rel, text.trim_start_matches('\u{feff}').to_string()))
}

/// Issues named in the branch and the messages, in the order they are met.
fn issues(branch: &str, messages: &[Message]) -> Vec<Issue> {
    let mut all: Vec<Issue> = Vec::new();
    let mut add = |name: String, closes: bool| match all.iter_mut().find(|i| i.name == name) {
        Some(i) => i.closes |= closes,
        None => all.push(Issue { name, closes }),
    };
    for m in messages {
        for line in m.subject.lines().chain(m.body.lines()) {
            let mut before = "";
            for w in line.split_whitespace() {
                let bare = w.trim_matches(|c: char| !c.is_alphanumeric() && c != '#');
                let number = bare.strip_prefix('#').filter(|n| !n.is_empty() && n.len() <= 9 && n.bytes().all(|b| b.is_ascii_digit()));
                let closes = matches!(
                    before.trim_end_matches(':').to_ascii_lowercase().as_str(),
                    "fix" | "fixes" | "fixed" | "close" | "closes" | "closed" | "resolve" | "resolves" | "resolved"
                );
                if number.is_some() {
                    add(bare.to_string(), closes);
                } else if is_key(bare) {
                    add(bare.to_string(), false);
                }
                before = w;
            }
        }
    }
    // `123-totals`, `feature/123`, `issue-123`, `fix/PROJ-7-totals`
    for piece in branch.split('/') {
        let words: Vec<&str> = piece.split(['-', '_']).collect();
        let digits = |w: &str| !w.is_empty() && w.len() <= 7 && w.bytes().all(|b| b.is_ascii_digit());
        if let [a, b, ..] = words[..] {
            let key = format!("{a}-{b}");
            if is_key(&key) {
                add(key, false);
                continue;
            }
            if matches!(a.to_ascii_lowercase().as_str(), "issue" | "gh" | "fix" | "bug") && digits(b) {
                add(format!("#{b}"), false);
                continue;
            }
        }
        if digits(words[0]) {
            add(format!("#{}", words[0]), false);
        }
    }
    all
}

/// "PROJ-123" of a tracker, not "UTF-8" and the like.
fn is_key(w: &str) -> bool {
    let Some((name, n)) = w.split_once('-') else { return false };
    let known = ["UTF", "SHA", "ISO", "RFC", "CVE", "CWE", "PEP", "BASE", "WINDOWS", "CP", "GPT", "HTTP", "TLS", "X"];
    name.len() >= 2
        && name.len() <= 10
        && name.bytes().next().is_some_and(|b| b.is_ascii_uppercase())
        && name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        && !known.contains(&name)
        && !n.is_empty()
        && n.len() <= 7
        && n.bytes().all(|b| b.is_ascii_digit())
}

fn is_test(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = name.split('.').next().unwrap_or(name);
    stem.starts_with("test_") || stem.ends_with("_test") || name.contains(".test.") || name.contains(".spec.") || path.split('/').rev().skip(1).any(|d| matches!(d, "tests" | "test" | "__tests__"))
}

/// A path as code in Markdown, whatever is in its name.
fn code(path: &str) -> String {
    let fence = if path.contains('`') { "``" } else { "`" };
    format!("{fence}{path}{fence}")
}

struct Sections {
    what: String,
    files: String,
    tests: String,
    issues: String,
}

fn sections(messages: &[Message], files: &[FileChange], named: &[Issue]) -> Sections {
    let what = match messages {
        [only] if !only.body.trim().is_empty() => format!("{}\n\n{}", only.subject, only.body.trim()),
        _ => {
            let mut lines: Vec<String> = messages.iter().take(SHOWN).map(|m| format!("- {}", m.subject)).collect();
            if messages.len() > SHOWN {
                lines.push(format!("- and {} more commits", messages.len() - SHOWN));
            }
            lines.join("\n")
        }
    };
    // "Fixes #12" in the messages above is not said twice.
    let said = issues("", &[Message { subject: what.clone(), body: String::new() }]);
    let open = named.iter().filter(|i| !(i.closes && said.contains(i)));
    let list = |of: &[&FileChange]| {
        let mut lines: Vec<String> = of
            .iter()
            .take(SHOWN_FILES)
            .map(|f| match f.status {
                FileStatus::Added => format!("- {} (new)", code(&f.path)),
                FileStatus::Deleted => format!("- {} (removed)", code(&f.path)),
                FileStatus::Renamed => format!("- {} (was {})", code(&f.path), code(f.old_path.as_deref().unwrap_or_default())),
                _ => format!("- {}", code(&f.path)),
            })
            .collect();
        if of.len() > SHOWN_FILES {
            lines.push(format!("- and {} more files", of.len() - SHOWN_FILES));
        }
        lines.join("\n")
    };
    let (tests, other): (Vec<&FileChange>, Vec<&FileChange>) = files.iter().partition(|f| is_test(&f.path));
    let changed: Vec<&FileChange> = tests.iter().filter(|f| f.status != FileStatus::Deleted).copied().collect();
    Sections {
        what,
        files: list(&other),
        tests: if tests.is_empty() {
            "No tests were changed.".into()
        } else if changed.is_empty() {
            format!("Tests were removed:\n{}", list(&tests))
        } else {
            format!("Tests in this change:\n{}", list(&tests))
        },
        issues: open.map(|i| format!("{} {}", if i.closes { "Closes" } else { "Related to" }, i.name)).collect::<Vec<_>>().join("\n"),
    }
}

/// The sections in the order a description has without a template.
fn plain(s: &Sections) -> String {
    let mut out = String::new();
    for (title, text) in [("What changes", &s.what), ("Files", &s.files), ("Tests", &s.tests), ("Issues", &s.issues)] {
        if !text.is_empty() {
            out.push_str(&format!("## {title}\n\n{text}\n\n"));
        }
    }
    out.trim_end().to_string()
}

/// The template with each section under the heading that asks for it. The template's own text,
/// comments and check boxes stay as they are; what no heading asks for comes at the end.
fn fill(template: &str, s: &Sections) -> String {
    let wants = |heading: &str| -> Option<usize> {
        let h = heading.to_lowercase();
        let has = |words: &[&str]| h.split(|c: char| !c.is_alphanumeric()).any(|w| words.contains(&w));
        // "Type of change" and "Checklist" are questions for the author.
        if has(&["type", "checklist", "breaking", "screenshots"]) {
            None
        } else if has(&["test", "tests", "testing", "tested"]) {
            Some(2)
        } else if has(&["issue", "issues", "related", "ticket", "tickets", "closes", "fixes", "links"]) {
            Some(3)
        } else if has(&["files"]) {
            Some(1)
        } else if has(&["description", "summary", "what", "change", "changes", "overview", "purpose", "motivation", "about"]) {
            Some(0)
        } else {
            None
        }
    };
    let texts = [&s.what, &s.files, &s.tests, &s.issues];
    let mut placed = [false; 4];
    let mut out = String::new();
    let (mut fenced, mut comment) = (false, false);
    for line in template.lines() {
        out.push_str(line);
        out.push('\n');
        let t = line.trim_start();
        if t.starts_with("```") && !comment {
            fenced = !fenced;
        }
        let in_comment = comment;
        if let Some(i) = line.rfind("<!--") {
            comment = !line[i..].contains("-->");
        } else if line.contains("-->") {
            comment = false;
        }
        if fenced || in_comment || !t.starts_with('#') {
            continue;
        }
        if let Some(i) = wants(t).filter(|&i| !placed[i] && !texts[i].is_empty()) {
            placed[i] = true;
            out.push_str(&format!("\n{}\n", texts[i]));
        }
    }
    let rest = Sections {
        what: if placed[0] { String::new() } else { s.what.clone() },
        // A template without a place for the files does not want them.
        files: String::new(),
        tests: String::new(),
        issues: if placed[3] { String::new() } else { s.issues.clone() },
    };
    let out = out.trim_end();
    match plain(&rest) {
        r if r.is_empty() => out.to_string(),
        r => format!("{out}\n\n{r}"),
    }
}

impl Repo {
    /// A description of what the current branch adds to `base` (a branch name as the service
    /// knows it).
    pub fn describe_request(&self, remote: &str, base: &str, service: Service, cancel: &AtomicBool) -> Result<Description> {
        let known = |r: &str| self.run(&["rev-parse", "--verify", "--quiet", "--end-of-options", &format!("{r}^{{commit}}")]).is_ok_and(|o| o.status.success());
        let base = [format!("refs/remotes/{remote}/{base}"), format!("refs/heads/{base}")]
            .into_iter()
            .find(|r| known(r))
            .ok_or_else(|| GitError(i18n::trf("There is no branch {branch} here to compare with: fetch first", &[("branch", base)])))?;
        let range = format!("{base}..HEAD");
        let log = self.git_until(&["log", "--reverse", "--no-merges", "-n1000", "--format=%s%x1f%b%x1e", &range], cancel)?;
        let messages: Vec<Message> = log
            .split('\x1e')
            .filter_map(|r| {
                let (subject, body) = r.trim_start_matches('\n').split_once('\x1f')?;
                // Trailers name people and tools.
                let body: Vec<&str> = body.lines().filter(|l| !["Signed-off-by:", "Co-authored-by:", "Change-Id:"].iter().any(|t| l.get(..t.len()).is_some_and(|h| h.eq_ignore_ascii_case(t)))).collect();
                Some(Message { subject: subject.trim().to_string(), body: body.join("\n").trim().to_string() })
            })
            .collect();
        if messages.is_empty() {
            return Err(GitError(i18n::tr("The branch has no commits of its own to describe").into()));
        }
        let mut files = Vec::new();
        let names = self.git_until(&["diff", "--name-status", "-z", "-M", "--no-ext-diff", &format!("{base}...HEAD")], cancel)?;
        let mut parts = names.split('\0');
        while let (Some(code), Some(first)) = (parts.next(), parts.next()) {
            let status = match code.as_bytes().first() {
                Some(b'A') => FileStatus::Added,
                Some(b'D') => FileStatus::Deleted,
                Some(b'R') => FileStatus::Renamed,
                _ => FileStatus::Modified,
            };
            let (path, old_path) = match code.starts_with(['R', 'C']) {
                true => (parts.next().unwrap_or_default(), Some(first.to_string())),
                false => (first, None),
            };
            files.push(FileChange { path: path.to_string(), old_path, status });
        }
        let found = issues(&self.head_name().unwrap_or_default(), &messages);
        let s = sections(&messages, &files, &found);
        let template = template(self.root(), service);
        let text = template.as_ref().map_or_else(|| plain(&s), |(_, t)| fill(t, &s));
        Ok(Description { text, commits: messages.len(), template: template.map(|t| t.0) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{sh, temp_repo};
    use std::fs;

    fn names(branch: &str, message: &str) -> Vec<String> {
        let m = Message { subject: message.into(), body: String::new() };
        issues(branch, &[m]).into_iter().map(|i| if i.closes { format!("+{}", i.name) } else { i.name }).collect()
    }

    #[test]
    fn issues_in_branches_and_messages() {
        assert_eq!(names("feature/123-totals", "x"), ["#123"]);
        assert_eq!(names("fix/PROJ-7-totals", "Fixes #4, see (#5) and PROJ-7."), ["+#4", "#5", "PROJ-7"]);
        assert_eq!(names("issue-9", "closes: #9"), ["+#9"]);
        assert_eq!(names("main", "Read UTF-8 and SHA-256, item # 3, #abc"), Vec::<String>::new());
        assert_eq!(names("release/1.2", "x"), Vec::<String>::new());
    }

    #[test]
    fn a_template_keeps_its_own_text() {
        let s = Sections { what: "- one".into(), files: "- `a`".into(), tests: "No tests were changed.".into(), issues: "Closes #1".into() };
        let t = "<!-- Thanks\n# Description in a comment\n-->\n## Description\n<!-- say what -->\n\n## Type of change\n- [ ] Fix\n\n## How has this been tested?\n\n```\n# summary\n```\n";
        let got = fill(t, &s);
        assert_eq!(
            got,
            "<!-- Thanks\n# Description in a comment\n-->\n## Description\n\n- one\n<!-- say what -->\n\n## Type of change\n- [ ] Fix\n\n\
             ## How has this been tested?\n\nNo tests were changed.\n\n```\n# summary\n```\n\n## Issues\n\nCloses #1"
        );
        assert!(fill("Say something", &s).starts_with("Say something\n\n## What changes\n\n- one"));
    }

    #[test]
    fn a_branch_is_described() {
        let (d, r) = temp_repo("describe");
        let go = AtomicBool::new(false);
        let commit = |m: &str| {
            sh(&d, &["add", "-A"]);
            sh(&d, &["commit", "-q", "-m", m]);
        };
        fs::write(d.join("a.py"), "x = 1\n").unwrap();
        commit("first");
        assert!(r.describe_request("origin", "main", Service::GitHub, &go).is_err(), "nothing of its own");
        assert!(r.describe_request("origin", "no-such", Service::GitHub, &go).is_err());
        sh(&d, &["checkout", "-q", "-b", "12-ціни"]);
        fs::create_dir_all(d.join("tests")).unwrap();
        fs::write(d.join("a.py"), "x = 2\n").unwrap();
        commit("Count prices\n\nWith taxes.\n\nCo-authored-by: Bob <bob@example.com>");
        let one = r.describe_request("origin", "main", Service::GitHub, &go).unwrap();
        assert_eq!(one.text, "## What changes\n\nCount prices\n\nWith taxes.\n\n## Files\n\n- `a.py`\n\n## Tests\n\nNo tests were changed.\n\n## Issues\n\nRelated to #12");
        fs::write(d.join("tests/test_a.py"), "").unwrap();
        commit("Test prices, fixes #12");
        fs::create_dir_all(d.join(".github")).unwrap();
        fs::write(d.join(".github/PULL_REQUEST_TEMPLATE.md"), "### Summary\r\n\r\n### Checklist\r\n- [ ] Docs\r\n").unwrap();
        let two = r.describe_request("origin", "main", Service::GitHub, &go).unwrap();
        assert_eq!((two.commits, two.template.as_deref()), (2, Some(".github/PULL_REQUEST_TEMPLATE.md")));
        assert_eq!(two.text, "### Summary\n\n- Count prices\n- Test prices, fixes #12\n\n### Checklist\n- [ ] Docs");
        // GitLab has its own place.
        assert_eq!(r.describe_request("origin", "main", Service::GitLab, &go).unwrap().template, None);
        fs::create_dir_all(d.join(".gitlab/merge_request_templates")).unwrap();
        fs::write(d.join(".gitlab/merge_request_templates/Default.md"), "## What\n").unwrap();
        assert!(r.describe_request("origin", "main", Service::GitLab, &go).unwrap().text.starts_with("## What\n\n- Count prices"));
        let _ = fs::remove_dir_all(&d);
    }
}
