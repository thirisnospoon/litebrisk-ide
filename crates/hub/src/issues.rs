//! Issues, as the windows show them, and what starting work on one makes of it.

use i18n::{mark, tr, trf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub open: bool,
    /// Closed as not planned (or a duplicate).
    pub declined: bool,
    pub author: String,
    pub labels: Vec<Label>,
    pub assignees: Vec<String>,
    pub updated: String,
    pub url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Label {
    pub name: String,
    /// 0xRRGGBB, as the repository chose it.
    pub color: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IssueDetail {
    pub issue: Issue,
    pub body: String,
    pub created: String,
    pub milestone: String,
    pub comments: Vec<Comment>,
    pub pulls: Vec<LinkedPull>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Comment {
    pub author: String,
    pub body: String,
    pub created: String,
}

/// A pull request that mentions the issue.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkedPull {
    pub number: u64,
    pub title: String,
    pub merged: bool,
    pub open: bool,
    pub url: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IssueState {
    #[default]
    Open,
    Closed,
    All,
}

impl IssueState {
    pub const ALL: [IssueState; 3] = [IssueState::Open, IssueState::Closed, IssueState::All];

    pub fn label(self) -> &'static str {
        match self {
            IssueState::Open => mark("Open"),
            IssueState::Closed => mark("Closed"),
            IssueState::All => mark("All"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IssueQuery {
    pub state: IssueState,
    pub mine: bool,
    pub label: Option<String>,
    /// In the service's own search language.
    pub text: String,
}

/// What others see: sent only after its question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IssueWrite {
    Create { title: String, body: String, labels: Vec<String> },
    Comment { number: u64, body: String },
    Close { number: u64, declined: bool },
    Reopen { number: u64 },
    Assign { number: u64, user: String, on: bool },
}

impl IssueWrite {
    pub fn question(&self) -> String {
        let n = |n: &u64| n.to_string();
        match self {
            IssueWrite::Create { .. } => tr("Create this issue?").into(),
            IssueWrite::Comment { number, .. } => trf("Post this comment on #{number}?", &[("number", &n(number))]),
            IssueWrite::Close { number, declined: false } => trf("Close #{number} as completed?", &[("number", &n(number))]),
            IssueWrite::Close { number, .. } => trf("Close #{number} as not planned?", &[("number", &n(number))]),
            IssueWrite::Reopen { number } => trf("Reopen #{number}?", &[("number", &n(number))]),
            IssueWrite::Assign { number, user, on: true } => trf("Assign #{number} to {user}?", &[("number", &n(number)), ("user", user)]),
            IssueWrite::Assign { number, user, .. } => trf("Take {user} off #{number}?", &[("number", &n(number)), ("user", user)]),
        }
    }

    pub fn done(&self) -> String {
        let n = |n: &u64| n.to_string();
        match self {
            IssueWrite::Create { title, .. } => trf("Created “{title}”", &[("title", title)]),
            IssueWrite::Comment { number, .. } => trf("Commented on #{number}", &[("number", &n(number))]),
            IssueWrite::Close { number, .. } => trf("Closed #{number}", &[("number", &n(number))]),
            IssueWrite::Reopen { number } => trf("Reopened #{number}", &[("number", &n(number))]),
            IssueWrite::Assign { number, user, on: true } => trf("Assigned #{number} to {user}", &[("number", &n(number)), ("user", user)]),
            IssueWrite::Assign { number, user, .. } => trf("Took {user} off #{number}", &[("number", &n(number)), ("user", user)]),
        }
    }
}

/// In place of a template that names neither the number nor the title.
const BRANCH_TEMPLATE: &str = "{number}-{title}";
const MAX_TITLE: usize = 48;

/// The branch for an issue: `{number}`, `{title}` (words joined with `-`) and `{user}` in the
/// template are filled in. Always a name Git accepts.
pub fn branch_name(template: &str, number: u64, title: &str, user: &str) -> String {
    let template = if template.contains("{number}") || template.contains("{title}") { template } else { BRANCH_TEMPLATE };
    let filled = template.replace("{number}", &number.to_string()).replace("{title}", &words(title, MAX_TITLE)).replace("{user}", &words(user, MAX_TITLE));
    let mut out = String::new();
    for c in filled.chars() {
        let bad = c.is_whitespace() || c.is_control() || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\' | '{' | '}' | '@');
        let c = if bad { '-' } else { c };
        // `//`, `..` and `-` twice are refused or ugly; a part may not begin with a dot or dash.
        let after_edge = out.is_empty() || out.ends_with('/');
        if (after_edge && matches!(c, '-' | '.' | '/')) || (matches!(c, '-' | '.') && out.ends_with(c)) {
            continue;
        }
        out.push(c);
    }
    let out = out.split('/').map(|p| p.trim_end_matches(".lock").trim_end_matches(['-', '.'])).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("/");
    if out.is_empty() { format!("issue-{number}") } else { out }
}

/// Lower case letters and digits of any script, the rest as single dashes, cut at a word.
fn words(s: &str, max: usize) -> String {
    let mut out = String::new();
    for w in s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        let w = w.to_lowercase();
        if !out.is_empty() && out.chars().count() + 1 + w.chars().count() > max {
            break;
        }
        if !out.is_empty() {
            out.push('-');
        }
        out.extend(w.chars().take(max));
    }
    out
}

/// The title and text of an issue made of a comment line: `# TODO(ann): fix it` → "fix it".
pub fn title_of_comment(line: &str) -> String {
    let t = line.trim().trim_start_matches(['#', '/', '*', '-', '<', '!', ';', '%', ' ', '"', '\'']);
    let t = t.trim_end_matches("*/").trim_end_matches("-->").trim();
    let tag = t.find(|c: char| !c.is_ascii_uppercase()).unwrap_or(t.len());
    let rest = if tag >= 3 {
        let r = t[tag..].trim_start();
        // `TODO(ann)`
        let r = r.strip_prefix('(').and_then(|r| r.split_once(')')).map_or(r, |r| r.1);
        r.trim_start_matches([':', ' ', '-'])
    } else {
        t
    };
    let rest = if rest.is_empty() { t } else { rest };
    let mut c = rest.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// The text of an issue about lines of a file: the link and the code under it.
pub fn body_of_code(link: Option<&str>, place: &str, code: &str, lang: &str) -> String {
    let code = code.trim_end();
    // A fence longer than any in the code.
    let mut run = 0;
    let longest = code.chars().fold(0, |m, c| {
        run = if c == '`' { run + 1 } else { 0 };
        m.max(run)
    });
    let fence = "`".repeat(3.max(longest + 1));
    let head = link.map_or_else(|| format!("`{place}`"), str::to_string);
    if code.trim().is_empty() {
        return format!("\n\n{head}\n");
    }
    format!("\n\n{head}\n\n{fence}{lang}\n{code}\n{fence}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branches() {
        let b = |t: &str, title: &str| branch_name(t, 42, title, "Ann B");
        assert_eq!(b("{number}-{title}", "Fix: the *slow* start!"), "42-fix-the-slow-start");
        assert_eq!(b("feature/{user}/{number}", "x"), "feature/ann-b/42");
        assert_eq!(b("no placeholders", "Go"), "42-go");
        assert_eq!(b("{number}-{title}", "Не працює пошук 日本"), "42-не-працює-пошук-日本");
        assert_eq!(b("{number}-{title}", "🎉!"), "42");
        assert_eq!(b("{title}", "???"), "issue-42");
        assert_eq!(b("/.a..b//{title}.lock", "c@{d}"), "a.b/c-d");
        assert!(b("{title}", &"word ".repeat(40)).chars().count() <= MAX_TITLE);
        assert!(b("{title}", &"w".repeat(400)).chars().count() <= MAX_TITLE);
    }

    #[test]
    fn from_comments() {
        assert_eq!(title_of_comment("    # TODO: cache this"), "Cache this");
        assert_eq!(title_of_comment("// FIXME(ann): it breaks"), "It breaks");
        assert_eq!(title_of_comment("/* HACK - why */"), "Why");
        assert_eq!(title_of_comment("<!-- TODO -->"), "TODO");
        assert_eq!(title_of_comment("x = 1"), "X = 1");
        assert_eq!(title_of_comment(""), "");
    }

    #[test]
    fn code_in_the_text() {
        assert_eq!(body_of_code(Some("https://h/x#L1"), "a.py:1", "x = 1\n", "python"), "\n\nhttps://h/x#L1\n\n```python\nx = 1\n```\n");
        assert!(body_of_code(None, "a.md:1", "```\nx\n```", "").contains("\n````\n```\nx\n```\n````\n"));
        assert_eq!(body_of_code(None, "a.py:1", "  \n", ""), "\n\n`a.py:1`\n");
    }
}
