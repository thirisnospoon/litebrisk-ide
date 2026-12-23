//! GitHub Actions and issues through the GitHub CLI: `gh` is signed in and picks the
//! repository from the folder's remotes, so no token is known here. Actions are read with
//! `gh api --include`, for the headers that say how many calls are left and whether anything
//! changed (an answer "not changed" costs no call); issues mostly with `gh issue`.

use crate::issues::{Comment, Issue, IssueDetail, IssueQuery, IssueState, IssueWrite, Label, LinkedPull};
use crate::poll::Budget;
use crate::runs::{Act, Annotation, Artifact, Job, Level, Run, RunQuery, State, StatusFilter, Step, Workflow, PAGE};
use crate::{Failure, Fresh, Reply, Service};
use git::github::{error_text, Gh};
use serde_json::{json, Value};
use std::path::Path;

/// Issues the list asks for.
const ISSUES: usize = 100;
const REPO: &str = "repos/{owner}/{repo}";

pub struct GitHub {
    gh: Gh,
}

/// An answer of `gh api --include`.
struct Answer {
    status: u16,
    tag: Option<String>,
    budget: Budget,
    body: String,
}

impl GitHub {
    pub fn new(gh: Gh) -> Self {
        Self { gh }
    }

    fn api(&self, args: &[&str], input: Option<&str>) -> Reply<Answer> {
        let mut all = vec!["api".to_string(), "--include".into()];
        all.extend(args.iter().map(|a| a.to_string()));
        let out = self.gh.output(&all, input).map_err(|e| Failure::from(format!("cannot run gh: {e}")))?;
        let answer = parse_answer(&String::from_utf8_lossy(&out.stdout));
        match answer {
            Some(a) if (200..300).contains(&a.status) || a.status == 304 => Ok(a),
            Some(a) => {
                // Out of calls: 403 or 429 with nothing left.
                let text = if a.budget.remaining == Some(0) || a.budget.retry_after.is_some() {
                    i18n::tr("GitHub's limit of calls is used up. The window goes on by itself when there are new ones.").to_string()
                } else {
                    error_text(&a.body, &String::from_utf8_lossy(&out.stderr))
                };
                Err(Failure { text, budget: a.budget })
            }
            None => Err(error_text("", &String::from_utf8_lossy(&out.stderr)).into()),
        }
    }

    fn get(&self, endpoint: &str, known: Option<&str>) -> Reply<Answer> {
        let header = known.map(|k| format!("If-None-Match: {k}"));
        let mut args = vec![endpoint];
        if let Some(h) = &header {
            args.extend(["-H", h]);
        }
        self.api(&args, None)
    }

    fn list<T>(&self, endpoint: &str, key: &str, item: fn(&Value) -> T) -> Reply<Vec<T>> {
        items(&self.get(endpoint, None)?.body, key, item)
    }

    fn fresh<T>(&self, endpoint: &str, key: &str, known: Option<&str>, item: fn(&Value) -> T) -> Reply<Fresh<Vec<T>>> {
        let a = self.get(endpoint, known)?;
        let value = if a.status == 304 { None } else { Some(items(&a.body, key, item)?) };
        Ok(Fresh { value, tag: a.tag.or_else(|| known.map(str::to_string)), budget: a.budget })
    }

    /// A command other than `api`.
    fn gh(&self, args: &[&str]) -> Reply<String> {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let out = self.gh.output(&args, None).map_err(|e| Failure::from(format!("cannot run gh: {e}")))?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        if out.status.success() {
            Ok(text)
        } else {
            Err(error_text(&text, &String::from_utf8_lossy(&out.stderr)).into())
        }
    }

    fn send(&self, method: &str, endpoint: &str, body: Value) -> Reply<Answer> {
        self.api(&["--method", method, endpoint, "--input", "-"], Some(&body.to_string()))
    }
}

impl Service for GitHub {
    fn runs(&self, q: &RunQuery, page: usize, known: Option<&str>) -> Reply<Fresh<Vec<Run>>> {
        self.fresh(&runs_endpoint(q, page), "workflow_runs", known, run)
    }

    fn run(&self, id: u64) -> Reply<Run> {
        Ok(run(&value(&self.get(&format!("{REPO}/actions/runs/{id}"), None)?.body)?))
    }

    fn workflows(&self) -> Reply<Vec<Workflow>> {
        self.list(&format!("{REPO}/actions/workflows?per_page=100"), "workflows", |v| Workflow {
            id: n(v, "id"),
            name: s(v, "name"),
            path: s(v, "path"),
            enabled: s(v, "state") == "active",
        })
    }

    fn jobs(&self, run: u64, known: Option<&str>) -> Reply<Fresh<Vec<Job>>> {
        let first = self.fresh(&format!("{REPO}/actions/runs/{run}/jobs?filter=latest&per_page=100"), "jobs", known, job)?;
        let Fresh { value: Some(mut jobs), tag, budget } = first else { return Ok(first) };
        // A big matrix has more than a page (256 jobs at most).
        let mut page = 2;
        while jobs.len() == (page - 1) * 100 && page <= 5 {
            jobs.extend(self.list(&format!("{REPO}/actions/runs/{run}/jobs?filter=latest&per_page=100&page={page}"), "jobs", job)?);
            page += 1;
        }
        // The tag is the first page's: with more pages an unchanged one proves nothing.
        let tag = tag.filter(|_| page == 2);
        Ok(Fresh { value: Some(jobs), tag, budget })
    }

    fn log(&self, job: u64) -> Reply<String> {
        // Without --include: the log is behind a redirect and may be big.
        self.gh(&["api", &format!("{REPO}/actions/jobs/{job}/logs")])
    }

    fn annotations(&self, job: u64) -> Reply<Vec<Annotation>> {
        // A job is a check run with the same id.
        self.list(&format!("{REPO}/check-runs/{job}/annotations?per_page=100"), "", |v| Annotation {
            path: s(v, "path"),
            line: n(v, "start_line") as usize,
            end_line: n(v, "end_line") as usize,
            level: match s(v, "annotation_level").as_str() {
                "failure" => Level::Error,
                "warning" => Level::Warning,
                _ => Level::Notice,
            },
            title: s(v, "title"),
            message: s(v, "message"),
        })
    }

    fn artifacts(&self, run: u64) -> Reply<Vec<Artifact>> {
        self.list(&format!("{REPO}/actions/runs/{run}/artifacts?per_page=100"), "artifacts", |v| Artifact {
            id: n(v, "id"),
            name: s(v, "name"),
            size: n(v, "size_in_bytes"),
            expired: v.get("expired").and_then(Value::as_bool).unwrap_or(false),
        })
    }

    fn file(&self, path: &str, rev: &str) -> Reply<String> {
        self.gh(&["api", "-H", "Accept: application/vnd.github.raw+json", &format!("{REPO}/contents/{}?ref={}", encode(path, true), encode(rev, false))])
    }

    fn act(&self, act: &Act) -> Reply<()> {
        let runs = format!("{REPO}/actions/runs");
        match act {
            Act::RerunAll { run, debug, .. } => self.send("POST", &format!("{runs}/{run}/rerun"), json!({ "enable_debug_logging": debug })),
            Act::RerunFailed { run, debug, .. } => self.send("POST", &format!("{runs}/{run}/rerun-failed-jobs"), json!({ "enable_debug_logging": debug })),
            Act::RerunJob { job, debug, .. } => self.send("POST", &format!("{REPO}/actions/jobs/{job}/rerun"), json!({ "enable_debug_logging": debug })),
            Act::Cancel { run, .. } => self.api(&["--method", "POST", &format!("{runs}/{run}/cancel")], None),
            Act::Start { workflow, branch, inputs, .. } => {
                let inputs: serde_json::Map<String, Value> = inputs.iter().map(|(k, v)| (k.clone(), v.as_str().into())).collect();
                self.send("POST", &format!("{REPO}/actions/workflows/{workflow}/dispatches"), json!({ "ref": branch, "inputs": inputs }))
            }
        }
        .map(drop)
    }

    fn download(&self, artifact: u64, to: &Path) -> Reply<()> {
        // Beside the target first: a download cut short leaves no archive that looks whole.
        let mut part = to.as_os_str().to_owned();
        part.push(".part");
        let file = std::fs::File::create(&part).map_err(|e| Failure::from(e.to_string()))?;
        let args = ["api".to_string(), format!("{REPO}/actions/artifacts/{artifact}/zip")];
        let done = self.gh.output_to(&args, file).and_then(|()| std::fs::rename(&part, to).map_err(|e| e.to_string()));
        done.map_err(|e| {
            let _ = std::fs::remove_file(&part);
            e.into()
        })
    }

    fn me(&self) -> Reply<String> {
        Ok(s(&value(&self.get("user", None)?.body)?, "login"))
    }

    fn issues(&self, q: &IssueQuery) -> Reply<Vec<Issue>> {
        let limit = ISSUES.to_string();
        let state = match q.state {
            IssueState::Open => "open",
            IssueState::Closed => "closed",
            IssueState::All => "all",
        };
        // `--flag=value`: a search that begins with a dash is not taken for an option.
        let label = q.label.as_ref().map(|l| format!("--label={l}"));
        let search = Some(q.text.trim()).filter(|t| !t.is_empty()).map(|t| format!("--search={t}"));
        let mut args = vec!["issue", "list", "--state", state, "--limit", &limit, "--json", "number,title,state,stateReason,author,labels,assignees,updatedAt,url"];
        if q.mine {
            args.push("--assignee=@me");
        }
        args.extend(label.as_deref().into_iter().chain(search.as_deref()));
        items(&self.gh(&args)?, "", issue)
    }

    fn issue(&self, number: u64) -> Reply<IssueDetail> {
        let id = number.to_string();
        let fields = "number,title,state,stateReason,author,labels,assignees,updatedAt,url,body,createdAt,milestone,comments";
        let mut d = detail(&value(&self.gh(&["issue", "view", &id, "--json", fields])?)?);
        // The pull requests are extra: without them the issue is still worth reading.
        d.pulls = self.list(&format!("{REPO}/issues/{number}/timeline?per_page=100"), "", linked_pull).unwrap_or_default().into_iter().flatten().fold(
            Vec::new(),
            |mut all: Vec<LinkedPull>, p| {
                if !all.iter().any(|a| a.url == p.url) {
                    all.push(p);
                }
                all
            },
        );
        Ok(d)
    }

    fn labels(&self) -> Reply<Vec<Label>> {
        self.list(&format!("{REPO}/labels?per_page=100"), "", label)
    }

    fn assignees(&self) -> Reply<Vec<String>> {
        self.list(&format!("{REPO}/assignees?per_page=100"), "", |v| s(v, "login"))
    }

    fn write(&self, w: &IssueWrite) -> Reply<String> {
        let at = |n: &u64| format!("{REPO}/issues/{n}");
        let a = match w {
            IssueWrite::Create { title, body, labels } => self.send("POST", &format!("{REPO}/issues"), json!({ "title": title, "body": body, "labels": labels })),
            IssueWrite::Comment { number, body } => self.send("POST", &format!("{}/comments", at(number)), json!({ "body": body })),
            IssueWrite::Close { number, declined } => {
                let reason = if *declined { "not_planned" } else { "completed" };
                self.send("PATCH", &at(number), json!({ "state": "closed", "state_reason": reason }))
            }
            IssueWrite::Reopen { number } => self.send("PATCH", &at(number), json!({ "state": "open" })),
            IssueWrite::Assign { number, user, on } => {
                self.send(if *on { "POST" } else { "DELETE" }, &format!("{}/assignees", at(number)), json!({ "assignees": [user] }))
            }
        }?;
        Ok(s(&value(&a.body)?, "html_url"))
    }
}

fn runs_endpoint(q: &RunQuery, page: usize) -> String {
    let base = q.workflow.map_or_else(|| format!("{REPO}/actions/runs"), |w| format!("{REPO}/actions/workflows/{w}/runs"));
    let mut url = format!("{base}?per_page={PAGE}&page={page}");
    let status = q.status.map(|s| match s {
        StatusFilter::Failed => "failure",
        StatusFilter::Passed => "success",
        StatusFilter::Running => "in_progress",
        StatusFilter::Queued => "queued",
        StatusFilter::Cancelled => "cancelled",
    });
    for (k, v) in [("branch", q.branch.as_deref()), ("status", status), ("actor", q.actor.as_deref()), ("head_sha", q.sha.as_deref())] {
        if let Some(v) = v {
            url.push_str(&format!("&{k}={}", encode(v, false)));
        }
    }
    url
}

fn encode(s: &str, path: bool) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') || (path && b == b'/') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Status line, headers, blank line, body.
fn parse_answer(out: &str) -> Option<Answer> {
    let mut rest = out;
    let mut next = || {
        let (line, r) = rest.split_once('\n')?;
        rest = r;
        Some(line.trim_end_matches('\r'))
    };
    let first = next()?;
    if !first.starts_with("HTTP/") {
        return None;
    }
    let mut a = Answer { status: first.split_whitespace().nth(1)?.parse().ok()?, tag: None, budget: Budget::default(), body: String::new() };
    while let Some(line) = next().filter(|l| !l.is_empty()) {
        let Some((k, v)) = line.split_once(':') else { continue };
        let v = v.trim();
        match k.to_ascii_lowercase().as_str() {
            "etag" => a.tag = Some(v.to_string()),
            "x-ratelimit-limit" => a.budget.limit = v.parse().ok(),
            "x-ratelimit-remaining" => a.budget.remaining = v.parse().ok(),
            "x-ratelimit-reset" => a.budget.reset = v.parse().ok(),
            "retry-after" => a.budget.retry_after = v.parse().ok(),
            _ => {}
        }
    }
    a.body = rest.to_string();
    Some(a)
}

fn value(text: &str) -> Reply<Value> {
    serde_json::from_str(text).map_err(|e| Failure::from(i18n::trf("The answer from GitHub cannot be read: {error}", &[("error", &e.to_string())])))
}

/// The items of the list `key` in `text`, or of `text` itself when `key` is empty.
fn items<T>(text: &str, key: &str, item: fn(&Value) -> T) -> Reply<Vec<T>> {
    let v = value(text)?;
    let list = if key.is_empty() { v.as_array() } else { v.get(key).and_then(Value::as_array) };
    Ok(list.into_iter().flatten().map(item).collect())
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn n(v: &Value, k: &str) -> u64 {
    v.get(k).and_then(Value::as_u64).unwrap_or(0)
}

fn login(v: &Value, k: &str) -> String {
    v.get(k).map(|a| s(a, "login")).unwrap_or_default()
}

fn state(v: &Value) -> State {
    State::parse(&s(v, "status"), &s(v, "conclusion"))
}

fn run(v: &Value) -> Run {
    let title = s(v, "display_title");
    let actor = login(v, "triggering_actor");
    Run {
        id: n(v, "id"),
        number: n(v, "run_number"),
        attempt: n(v, "run_attempt").max(1),
        workflow: n(v, "workflow_id"),
        workflow_name: s(v, "name"),
        // `.github/workflows/ci.yml@main` when another branch's file ran.
        path: s(v, "path").split('@').next().unwrap_or_default().to_string(),
        title: if title.is_empty() { s(v, "name") } else { title },
        branch: s(v, "head_branch"),
        sha: s(v, "head_sha"),
        actor: if actor.is_empty() { login(v, "actor") } else { actor },
        event: s(v, "event"),
        state: state(v),
        created: s(v, "created_at"),
        started: Some(s(v, "run_started_at")).filter(|t| !t.is_empty()).unwrap_or_else(|| s(v, "created_at")),
        updated: s(v, "updated_at"),
        url: s(v, "html_url"),
    }
}

fn job(v: &Value) -> Job {
    let list = |k: &str| v.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
    Job {
        id: n(v, "id"),
        name: s(v, "name"),
        state: state(v),
        started: s(v, "started_at"),
        completed: s(v, "completed_at"),
        runner: s(v, "runner_name"),
        labels: list("labels").iter().filter_map(Value::as_str).map(str::to_string).collect(),
        url: s(v, "html_url"),
        steps: list("steps")
            .iter()
            .map(|v| Step { number: n(v, "number"), name: s(v, "name"), state: state(v), started: s(v, "started_at"), completed: s(v, "completed_at") })
            .collect(),
    }
}

fn label(v: &Value) -> Label {
    Label { name: s(v, "name"), color: u32::from_str_radix(s(v, "color").trim_start_matches('#'), 16).unwrap_or(0x888888) & 0xffffff }
}

fn issue(v: &Value) -> Issue {
    let list = |k: &str| v.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
    Issue {
        number: n(v, "number"),
        title: s(v, "title"),
        open: s(v, "state").eq_ignore_ascii_case("open"),
        declined: matches!(s(v, "stateReason").as_str(), "NOT_PLANNED" | "DUPLICATE"),
        author: login(v, "author"),
        labels: list("labels").iter().map(label).collect(),
        assignees: list("assignees").iter().map(|a| s(a, "login")).collect(),
        updated: s(v, "updatedAt"),
        url: s(v, "url"),
    }
}

fn detail(v: &Value) -> IssueDetail {
    IssueDetail {
        issue: issue(v),
        body: s(v, "body"),
        created: s(v, "createdAt"),
        milestone: v.get("milestone").map(|m| s(m, "title")).unwrap_or_default(),
        comments: v
            .get("comments")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|c| Comment { author: login(c, "author"), body: s(c, "body"), created: s(c, "createdAt") })
            .collect(),
        pulls: Vec::new(),
    }
}

fn linked_pull(v: &Value) -> Option<LinkedPull> {
    let i = v.get("source").filter(|_| s(v, "event") == "cross-referenced")?.get("issue")?;
    let pull = i.get("pull_request").filter(|p| !p.is_null())?;
    Some(LinkedPull {
        number: n(i, "number"),
        title: s(i, "title"),
        merged: pull.get("merged_at").is_some_and(Value::is_string),
        open: s(i, "state") == "open",
        url: s(i, "html_url"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers() {
        let a = parse_answer("HTTP/2.0 200 OK\r\nEtag: W/\"abc\"\r\nX-Ratelimit-Limit: 5000\r\nX-Ratelimit-Remaining: 4990\r\nX-Ratelimit-Reset: 17\r\n\r\n{\"a\":\"\n\n\"}").unwrap();
        assert_eq!((a.status, a.tag.as_deref(), a.body.as_str()), (200, Some("W/\"abc\""), "{\"a\":\"\n\n\"}"));
        assert_eq!(a.budget, Budget { limit: Some(5000), remaining: Some(4990), reset: Some(17), retry_after: None });
        assert_eq!(parse_answer("HTTP/2.0 304 Not Modified\r\n\r\n").unwrap().status, 304);
        assert!(parse_answer("").is_none() && parse_answer("{}").is_none() && parse_answer("HTTP/2.0\n").is_none());
    }

    #[test]
    fn endpoints() {
        assert_eq!(runs_endpoint(&RunQuery::default(), 1), "repos/{owner}/{repo}/actions/runs?per_page=50&page=1");
        let q = RunQuery { workflow: Some(7), branch: Some("feat/a b&c".into()), status: Some(StatusFilter::Failed), actor: Some("ann".into()), sha: None };
        assert_eq!(runs_endpoint(&q, 2), "repos/{owner}/{repo}/actions/workflows/7/runs?per_page=50&page=2&branch=feat%2Fa%20b%26c&status=failure&actor=ann");
    }

    #[test]
    fn reads_runs_and_jobs() {
        let r = items(
            r#"{"total_count":1,"workflow_runs":[{"id":5,"name":"CI","run_number":12,"run_attempt":2,"workflow_id":3,"path":".github/workflows/ci.yml@main","display_title":"Fix it","head_branch":null,"head_sha":"abc","actor":{"login":"ann"},"triggering_actor":{"login":"bob"},"event":"push","status":"completed","conclusion":"failure","created_at":"2026-12-01T10:00:00Z","run_started_at":"2026-12-01T10:05:00Z","updated_at":"2026-12-01T10:06:00Z","html_url":"u"}]}"#,
            "workflow_runs",
            run,
        )
        .unwrap();
        assert_eq!((r[0].path.as_str(), r[0].actor.as_str(), r[0].branch.as_str(), r[0].seconds(0), r[0].state), (".github/workflows/ci.yml", "bob", "", Some(60), State::Failure));
        let j = items(
            r#"{"jobs":[{"id":9,"name":"test (1)","status":"in_progress","conclusion":null,"started_at":"2026-12-01T10:00:00Z","completed_at":null,"labels":["ubuntu-latest"],"steps":[{"name":"Set up job","status":"completed","conclusion":"success","number":1,"started_at":"2026-12-01T10:00:00Z","completed_at":"2026-12-01T10:00:02Z"}]},{}]}"#,
            "jobs",
            job,
        )
        .unwrap();
        assert_eq!((j[0].state, j[0].steps[0].span(0).map(|s| s.1 - s.0), j[0].labels.len()), (State::Running, Some(2), 1));
        assert_eq!(j.len(), 2);
        assert!(items("[]", "jobs", job).unwrap().is_empty());
        assert!(items("<html>", "jobs", job).is_err());
    }

    #[test]
    fn reads_issues() {
        let v = value(r#"{"number":4,"title":"T","state":"CLOSED","stateReason":"NOT_PLANNED","author":{"login":"ann"},"labels":[{"name":"bug","color":"d73a4a"},{"name":"x","color":"zz"}],"assignees":[{"login":"bob"}],"milestone":null,"body":"B","comments":[{"author":{"login":"c"},"body":"hi","createdAt":"t"}]}"#).unwrap();
        let d = detail(&v);
        assert!(!d.issue.open && d.issue.declined);
        assert_eq!((d.issue.labels[0].color, d.issue.labels[1].color, d.comments.len()), (0xd73a4a, 0x888888, 1));
        let p = value(r#"{"event":"cross-referenced","source":{"issue":{"number":8,"title":"P","state":"closed","html_url":"u","pull_request":{"merged_at":"2026-12-01T10:00:00Z"}}}}"#).unwrap();
        assert_eq!(linked_pull(&p).map(|p| (p.number, p.merged, p.open)), Some((8, true, false)));
        assert!(linked_pull(&value(r#"{"event":"cross-referenced","source":{"issue":{"number":8}}}"#).unwrap()).is_none());
        assert!(linked_pull(&value(r#"{"event":"closed"}"#).unwrap()).is_none());
    }
}
