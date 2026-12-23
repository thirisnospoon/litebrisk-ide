//! A stand-in for the GitHub CLI in smokes of the Pull Requests window's Issues and Actions:
//! this program itself, started as `gh` (`LITEBRISK_IDE_GH`) with the folder of its state in
//! `LITEBRISK_IDE_FAKE_GH`. It answers from a made-up repository and reaches no network. Each
//! call is a line of `calls.log`; `head` in the folder is the commit of the newest runs, and
//! `limit` holds the calls that are left; `prs.json` has the pull requests. The running run ends 12 seconds after `begin`.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub const DIR: &str = "LITEBRISK_IDE_FAKE_GH";
const LIVE: u64 = 12;

/// Answers a call and returns the exit code; None when the program was not started as `gh`.
pub fn run() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = PathBuf::from(std::env::var_os(DIR)?);
    if !matches!(args.first()?.as_str(), "api" | "issue" | "pr" | "repo") {
        return None;
    }
    let mut input = String::new();
    if args.iter().any(|a| a == "--input") {
        let _ = std::io::stdin().read_to_string(&mut input);
    }
    let line = format!("{} {}\n", args.join(" "), input.replace('\n', " "));
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("calls.log")) {
        let _ = f.write_all(line.as_bytes());
    }
    let hub = Hub::new(&dir);
    Some(match args[0].as_str() {
        "issue" => hub.issue_command(&args),
        "pr" => hub.pr_command(&args),
        "repo" if args.iter().any(|a| a == "defaultBranchRef") => {
            println!("{}", json!({ "defaultBranchRef": { "name": "main" } }));
            0
        }
        _ => hub.api(&args, &input),
    })
}

struct Hub {
    dir: PathBuf,
    now: u64,
    begin: u64,
    head: String,
}

fn iso(t: u64) -> String {
    let (days, s) = ((t / 86400) as i64, t % 86400);
    // Civil date from days since 1970 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{:02}T{:02}:{:02}:{:02}Z", doy - (153 * mp + 2) / 5 + 1, s / 3600, s / 60 % 60, s % 60)
}

const CI: &str = "name: CI
on:
  push:
  pull_request:
  workflow_dispatch:
    inputs:
      python:
        description: The Python to test with
        type: choice
        options: ['3.11', '3.12', '3.13']
        default: '3.12'
      suite:
        description: Folder with the tests
        required: true
        default: tests
      coverage:
        description: Upload the coverage report
        type: boolean
        default: true
jobs:
  lint:
    runs-on: ubuntu-latest
    steps:
      - run: ruff check .
  test:
    needs: lint
    strategy:
      matrix:
        os: [ubuntu-latest, windows-latest]
        python: ['3.11', '3.12', '3.13']
    runs-on: ${{ matrix.os }}
    steps:
      - run: pytest
  docs:
    needs: lint
    runs-on: ubuntu-latest
    steps:
      - run: mkdocs build
  package:
    needs: [test, docs]
    runs-on: ubuntu-latest
    steps:
      - run: python -m build
";

/// (step, seconds)
const STEPS: [(&str, u64); 6] =
    [("Set up job", 2), ("Run actions/checkout@v4", 3), ("Set up Python", 9), ("Install dependencies", 24), ("Run tests", 71), ("Complete job", 1)];

impl Hub {
    fn new(dir: &Path) -> Self {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).ok().map(|t| t.trim().to_string());
        let begin = read("begin").and_then(|t| t.parse().ok()).unwrap_or_else(|| {
            let _ = std::fs::write(dir.join("begin"), now.to_string());
            now
        });
        Hub { dir: dir.into(), now, begin, head: read("head").unwrap_or_else(|| "0".repeat(40)) }
    }

    /// Whether something was sent before that `calls.log` has a trace of.
    fn sent(&self, what: &str) -> usize {
        std::fs::read_to_string(self.dir.join("calls.log")).map_or(0, |t| t.lines().filter(|l| l.contains(what)).count())
    }

    fn run_of(&self, i: u64) -> Value {
        let titles = [
            "Read the settings once per start",
            "Keep the order of the columns",
            "Fix the parser for empty lines",
            "Перевірка назв з кирилицею",
            "Bump ruff from 0.6.1 to 0.6.4",
            "Add a page about plugins to the docs",
        ];
        let (workflow, name, path) = match i % 5 {
            3 => (12, "Release", "release.yml"),
            4 => (13, "Nightly checks", "nightly.yml"),
            _ => (11, "CI", "ci.yml"),
        };
        let took = 150 + (i * 37) % 90 + if workflow == 11 { 60u64.saturating_sub(i * 3) } else { 0 };
        let live = i == 0 && self.now < self.begin + LIVE;
        let rerun = i == 1 && self.sent("rerun") > 0;
        let conclusion = match i {
            _ if live || rerun => "",
            1 | 6 | 17 => "failure",
            4 => "cancelled",
            _ => "success",
        };
        let started = if i == 0 { self.begin.saturating_sub(95) } else { self.begin - i * 7300 - 400 };
        let ended = if i == 0 { self.begin + LIVE } else { started + took };
        let sha = if i < 2 { self.head.clone() } else { format!("{:040x}", 0x9e37_79b9_7f4a_7c15_f39c_c060_5ced_c834_u128.wrapping_mul(u128::from(i) + 3)).chars().rev().collect::<String>() };
        json!({
            "id": 9000 - i, "run_number": 482 - i, "run_attempt": if rerun { 2 } else { 1 }, "workflow_id": workflow, "name": name,
            "path": format!(".github/workflows/{path}"), "display_title": titles[(i % 6) as usize],
            "head_branch": if i % 7 == 5 { "feature/columns" } else { "main" }, "head_sha": sha,
            "actor": { "login": if i % 3 == 2 { "petra" } else { "ann" } }, "event": if workflow == 13 { "schedule" } else { "push" },
            "status": if live || rerun { "in_progress" } else { "completed" }, "conclusion": conclusion,
            "created_at": iso(started), "run_started_at": iso(started), "updated_at": iso(ended),
            "html_url": format!("https://github.com/example/shop/actions/runs/{}", 9000 - i),
        })
    }

    fn jobs(&self, run: u64) -> Value {
        let i = 9000 - run.min(9000);
        let run = self.run_of(i);
        let live = run["status"] == "in_progress";
        let failed = run["conclusion"] == "failure";
        let start = git::github::parse_iso(run["run_started_at"].as_str().unwrap_or_default()).unwrap_or(0);
        let mut jobs = Vec::new();
        let mut add = |name: String, after: u64, scale: u64, fails: bool, waits: bool| {
            let mut at = start + after;
            let going = live && waits;
            let steps: Vec<Value> = STEPS
                .iter()
                .enumerate()
                .map(|(n, (step, secs))| {
                    let (from, to) = (at, at + (secs * scale / 10).max(1));
                    at = to;
                    let (status, conclusion) = match (going, fails) {
                        (true, _) if n < 4 => ("completed", "success"),
                        (true, _) if n == 4 => ("in_progress", ""),
                        (true, _) => ("queued", ""),
                        (_, true) if n == 4 => ("completed", "failure"),
                        _ => ("completed", "success"),
                    };
                    json!({ "number": n + 1, "name": step, "status": status, "conclusion": conclusion, "started_at": iso(from), "completed_at": if status == "completed" { iso(to) } else { String::new() } })
                })
                .collect();
            let id = 9_000_000 - i * 100 + jobs.len() as u64;
            jobs.push(json!({
                "id": id, "name": name, "status": if going { "in_progress" } else { "completed" },
                "conclusion": if going { "" } else if fails { "failure" } else { "success" },
                "started_at": iso(start + after), "completed_at": if going { String::new() } else { iso(at) }, "runner_name": "GitHub Actions 7",
                "labels": ["ubuntu-latest"], "steps": steps, "html_url": format!("https://github.com/example/shop/actions/runs/{}/job/{id}", 9000 - i),
            }));
        };
        add("lint".into(), 2, 3, false, false);
        for (o, os) in ["ubuntu-latest", "windows-latest"].iter().enumerate() {
            for (p, py) in ["3.11", "3.12", "3.13"].iter().enumerate() {
                add(format!("test ({os}, {py})"), 38, 6 + 5 * o as u64 + p as u64, failed && o == 1 && p == 1, o == 1);
            }
        }
        add("docs".into(), 37, 4, false, false);
        if live {
            let id = 9_000_000 - i * 100 + jobs.len() as u64;
            jobs.push(json!({ "id": id, "name": "package", "status": "queued", "conclusion": "", "started_at": "", "completed_at": "", "steps": [], "labels": [] }));
        } else if failed {
            let id = 9_000_000 - i * 100 + jobs.len() as u64;
            jobs.push(json!({ "id": id, "name": "package", "status": "completed", "conclusion": "skipped", "started_at": iso(start + 170), "completed_at": iso(start + 170), "steps": [], "labels": [] }));
        } else {
            add("package".into(), 176, 4, false, false);
        }
        json!({ "total_count": jobs.len(), "jobs": jobs })
    }

    fn log(&self, job: u64) -> String {
        let back = 9_000_000u64.saturating_sub(job);
        let jobs = self.jobs(9000 - back.div_ceil(100));
        let Some(j) = jobs["jobs"].as_array().into_iter().flatten().find(|j| j["id"] == job).cloned() else { return String::new() };
        let mut out = String::from("\u{feff}");
        for s in j["steps"].as_array().into_iter().flatten() {
            let time = |k: &str| git::github::parse_iso(s[k].as_str().unwrap_or_default()).unwrap_or(0);
            let (mut ms, took) = (time("started_at") * 1000 + 12, time("completed_at").saturating_sub(time("started_at")));
            let mut say = |t: &str| {
                out.push_str(&format!("{}.{:03}4567Z {t}\r\n", iso(ms / 1000).trim_end_matches('Z'), ms % 1000));
                // The longest step here says less than thirty lines.
                ms += took * 1000 / 30;
            };
            let failed = s["conclusion"] == "failure";
            match s["name"].as_str().unwrap_or_default() {
                "Set up job" => {
                    say("Current runner version: '2.319.1'");
                    say("##[group]Operating System");
                    say("Ubuntu 24.04.1 LTS");
                    say("##[endgroup]");
                    say("Prepare workflow directory");
                }
                "Run actions/checkout@v4" => {
                    say("##[group]Run actions/checkout@v4");
                    say("with:");
                    say("  fetch-depth: 1");
                    say("##[endgroup]");
                    say("Syncing repository: example/shop");
                }
                "Set up Python" => {
                    say("##[group]Run actions/setup-python@v5");
                    say("with:");
                    say("  python-version: 3.12");
                    say("##[endgroup]");
                    say("Successfully set up CPython (3.12.5)");
                }
                "Install dependencies" => {
                    say("##[group]Run pip install -r requirements.txt");
                    say("\u{1b}[36;1mpip install -r requirements.txt\u{1b}[0m");
                    say("shell: /usr/bin/bash -e {0}");
                    say("##[endgroup]");
                    for p in ["attrs", "click", "httpx", "jinja2", "pytest", "ruff"] {
                        say(&format!("Collecting {p}"));
                    }
                    say("##[warning]The package index answered slowly, trying again");
                    say("Successfully installed attrs-24.2 click-8.1.7 httpx-0.27 jinja2-3.1.4 pytest-8.3.2 ruff-0.6.4");
                }
                "Run tests" => {
                    say("##[group]Run pytest --color=yes");
                    say("\u{1b}[36;1mpytest --color=yes\u{1b}[0m");
                    say("##[endgroup]");
                    say("\u{1b}[1m============================= test session starts ==============================\u{1b}[0m");
                    say("collected 214 items");
                    for f in ["cart", "orders", "prices", "settings", "stock"] {
                        say(&format!("tests/test_{f}.py \u{1b}[32m.\u{1b}[0m\u{1b}[32m.\u{1b}[0m\u{1b}[32m.\u{1b}[0m\u{1b}[32m.\u{1b}[0m                     \u{1b}[32m[ 40%]\u{1b}[0m"));
                    }
                    if failed {
                        say("=================================== FAILURES ===================================");
                        say("\u{1b}[31m\u{1b}[1m_______________________________ test_total_empty _______________________________\u{1b}[0m");
                        say("    def test_total_empty():");
                        say("\u{1b}[31m>       assert total([]) == 0\u{1b}[0m");
                        say("\u{1b}[31mE       TypeError: unsupported operand type(s) for +: 'NoneType' and 'int'\u{1b}[0m");
                        say("shop/prices.py:7: TypeError");
                        say("\u{1b}[31mFAILED\u{1b}[0m tests/test_prices.py::test_total_empty - TypeError: unsupported operand type(s)");
                        say("\u{1b}[31m======================== \u{1b}[1m1 failed\u{1b}[0m, \u{1b}[32m213 passed\u{1b}[0m\u{1b}[31m in 61.20s =========================\u{1b}[0m");
                        say("##[error]Process completed with exit code 1.");
                    } else {
                        say("\u{1b}[32m============================= \u{1b}[1m214 passed\u{1b}[0m\u{1b}[32m in 58.41s =============================\u{1b}[0m");
                    }
                }
                _ => say("Cleaning up orphan processes"),
            }
        }
        out
    }

    fn api(&self, args: &[String], input: &str) -> i32 {
        let include = args.iter().any(|a| a == "--include");
        let endpoint = args.iter().skip(1).find(|a| a.starts_with("repos/") || *a == "user").cloned().unwrap_or_default();
        let endpoint = endpoint.strip_prefix("repos/{owner}/{repo}/").unwrap_or(&endpoint).to_string();
        let (path, query) = endpoint.split_once('?').unwrap_or((&endpoint, ""));
        let arg = |k: &str| query.split('&').find_map(|p| p.strip_prefix(k)?.strip_prefix('=').map(str::to_string));
        let post = args.iter().any(|a| a == "POST" || a == "PATCH" || a == "DELETE");
        let parts: Vec<&str> = path.split('/').collect();
        let left: u64 = std::fs::read_to_string(self.dir.join("limit")).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(4870);
        let id = |i: usize| parts.get(i).and_then(|p| p.parse::<u64>().ok()).unwrap_or(0);
        let body = match (post, parts.as_slice()) {
            _ if left == 0 => return answer(403, None, 0, self.now, &json!({ "message": "API rate limit exceeded" }).to_string(), include),
            (true, ["issues"]) => {
                let v: Value = serde_json::from_str(input).unwrap_or_default();
                json!({ "number": 58, "title": v["title"], "html_url": "https://github.com/example/shop/issues/58" }).to_string()
            }
            (true, ["issues", n, ..]) => json!({ "html_url": format!("https://github.com/example/shop/issues/{n}") }).to_string(),
            (true, _) => return answer(if path.ends_with("dispatches") { 204 } else { 201 }, None, left, self.now, "", include),
            (_, ["user"]) => json!({ "login": "ann" }).to_string(),
            (_, ["actions", "workflows"]) => json!({ "workflows": [
                { "id": 11, "name": "CI", "path": ".github/workflows/ci.yml", "state": "active" },
                { "id": 12, "name": "Release", "path": ".github/workflows/release.yml", "state": "active" },
                { "id": 13, "name": "Nightly checks", "path": ".github/workflows/nightly.yml", "state": "active" },
            ] })
            .to_string(),
            (_, ["actions", "runs"] | ["actions", "workflows", _, "runs"]) => {
                let page: u64 = arg("page").and_then(|p| p.parse().ok()).unwrap_or(1);
                let is = |v: &Value, want: Option<String>| want.is_none_or(|w| v.as_str().is_some_and(|s| s == w.replace("%2F", "/")));
                let runs: Vec<Value> = (0..58u64)
                    .map(|i| self.run_of(i))
                    .filter(|r| parts.len() == 2 || r["workflow_id"] == id(2))
                    .filter(|r| is(&r["head_branch"], arg("branch")) && is(&r["head_sha"], arg("head_sha")) && is(&r["actor"]["login"], arg("actor")))
                    .filter(|r| arg("status").is_none_or(|s| r["status"] == s || r["conclusion"] == s))
                    .skip((page as usize - 1) * 50)
                    .take(50)
                    .collect();
                json!({ "total_count": 58, "workflow_runs": runs }).to_string()
            }
            (_, ["actions", "runs", _]) => self.run_of(9000 - id(2).min(9000)).to_string(),
            (_, ["actions", "runs", _, "jobs"]) => self.jobs(id(2)).to_string(),
            (_, ["actions", "runs", _, "artifacts"]) => json!({ "artifacts": [
                { "id": 71, "name": "wheels", "size_in_bytes": 4_812_330, "expired": false },
                { "id": 72, "name": "coverage-report", "size_in_bytes": 381_002, "expired": false },
                { "id": 73, "name": "old-logs", "size_in_bytes": 90_112, "expired": true },
            ] })
            .to_string(),
            (_, ["actions", "jobs", _, "logs"]) => self.log(id(2)),
            (_, ["actions", "artifacts", _, "zip"]) => "PK\u{5}\u{6}made up".into(),
            (_, ["check-runs", _, "annotations"]) => {
                let failed = self.log(id(1)).contains("##[error]");
                let slow = json!({ "path": "shop/settings.py", "start_line": 3, "end_line": 3, "annotation_level": "warning", "title": "", "message": "The settings are read twice" });
                let error = json!({ "path": "shop/prices.py", "start_line": 7, "end_line": 7, "annotation_level": "failure", "title": "test_total_empty", "message": "TypeError: unsupported operand type(s) for +: 'NoneType' and 'int'" });
                if failed { json!([error, slow]) } else { json!([]) }.to_string()
            }
            (_, ["contents", ..]) if path.ends_with("ci.yml") => CI.into(),
            (_, ["contents", ..]) => "name: Other\non: push\njobs:\n  all:\n    runs-on: ubuntu-latest\n".into(),
            (_, ["labels"]) => json!([label("bug"), label("good first issue"), label("speed")]).to_string(),
            (_, ["assignees"]) => json!([{ "login": "ann" }, { "login": "petra" }]).to_string(),
            (_, ["issues", _, "timeline"]) => json!([{ "event": "cross-referenced", "source": { "issue": {
                "number": 61, "title": "Take the first price as it is", "state": "open", "html_url": "https://github.com/example/shop/pull/61", "pull_request": { "merged_at": null } } } }])
            .to_string(),
            _ => return answer(404, None, left, self.now, &json!({ "message": "Not Found" }).to_string(), include),
        };
        let tag = format!("\"{:x}\"", body.bytes().fold(5381u64, |h, b| h.wrapping_mul(33) ^ u64::from(b)));
        if args.iter().any(|a| *a == format!("If-None-Match: {tag}")) {
            return answer(304, Some(&tag), left, self.now, "", include);
        }
        answer(200, Some(&tag), left, self.now, &body, include)
    }

    /// Pull requests are what the smoke wrote to `prs.json`, in the shape of `gh pr view --json`.
    fn pr_command(&self, args: &[String]) -> i32 {
        let all: Vec<Value> = std::fs::read_to_string(self.dir.join("prs.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let number: Option<u64> = args.get(2).and_then(|n| n.parse().ok());
        match (args.get(1).map(String::as_str), all.iter().find(|p| number.is_some() && p["number"].as_u64() == number)) {
            (Some("list"), _) => println!("{}", json!(all)),
            (Some("view"), Some(p)) => println!("{p}"),
            (Some("diff"), Some(p)) => println!("{}", p["diff"].as_str().unwrap_or_default()),
            _ => {
                eprintln!("GraphQL: Could not resolve to a PullRequest");
                return 1;
            }
        }
        0
    }

    fn issue_command(&self, args: &[String]) -> i32 {
        let all = self.issues();
        let flag = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned().or_else(|| args.iter().find_map(|a| a.strip_prefix(&format!("{k}=")).map(str::to_string)));
        if args.get(1).is_some_and(|a| a == "view") {
            let number = args.get(2).and_then(|n| n.parse().ok());
            let Some(i) = all.into_iter().find(|i| number.is_some() && i["number"].as_u64() == number) else {
                eprintln!("GraphQL: Could not resolve to an issue");
                return 1;
            };
            println!("{i}");
            return 0;
        }
        let search = flag("--search").unwrap_or_default().to_lowercase();
        let state = flag("--state").unwrap_or_default();
        let list: Vec<Value> = all
            .into_iter()
            .filter(|i| state == "all" || i["state"].as_str().is_some_and(|s| s.eq_ignore_ascii_case(&state)))
            .filter(|i| i["title"].as_str().is_some_and(|t| t.to_lowercase().contains(&search)))
            .filter(|i| flag("--label").is_none_or(|l| i["labels"].as_array().is_some_and(|a| a.iter().any(|x| x["name"] == l.as_str()))))
            .filter(|i| flag("--assignee").is_none() || i["assignees"].to_string().contains("ann"))
            .collect();
        println!("{}", Value::Array(list));
        0
    }

    fn issues(&self) -> Vec<Value> {
        let body = "The total of an **empty cart** fails:\n\n```python\nfrom shop.prices import total\n\ntotal([])  # TypeError\n```\n\n1. Open the shop\n2. Remove the last item\n\n- [x] a test that shows it\n- [ ] the fix\n\nSee [the docs](https://example.com/cart).";
        let rows: [(u64, &str, &[&str], &str, bool); 7] = [
            (57, "Total of an empty cart is an error", &["bug", "good first issue"], "ann", true),
            (55, "Settings are read twice at the start", &["speed"], "", true),
            (52, "Пошук не знаходить товари з «ї» у назві", &["bug"], "petra", true),
            (49, "Show the price before the discount", &[], "", true),
            (44, "Export orders as CSV with a header that the spreadsheet programs of our suppliers understand", &["good first issue"], "", true),
            (41, "Drop Python 3.9", &[], "ann", false),
            (38, "Dark theme for the invoice", &["speed"], "", false),
        ];
        let closed = |n: u64| self.sent(&format!("issues/{n} --input - {{\"state\":\"closed\"")) > 0;
        rows.iter()
            .enumerate()
            .map(|(i, (n, title, labels, who, open))| {
                let open = *open && !closed(*n);
                json!({
                    "number": n, "title": title, "state": if open { "OPEN" } else { "CLOSED" }, "stateReason": if *n == 38 { "NOT_PLANNED" } else { "" },
                    "author": { "login": if i % 2 == 0 { "petra" } else { "ann" } }, "labels": labels.iter().map(|l| label(l)).collect::<Vec<_>>(),
                    "assignees": if who.is_empty() { json!([]) } else { json!([{ "login": who }]) },
                    "updatedAt": iso(self.begin - 5000 - i as u64 * 90_000), "url": format!("https://github.com/example/shop/issues/{n}"),
                    "body": body, "createdAt": iso(self.begin - 300_000 - i as u64 * 200_000), "milestone": { "title": "1.4" },
                    "comments": [
                        { "author": { "login": "petra" }, "body": "It is `sum` that starts with `None`. I can look at it **tomorrow**.", "createdAt": iso(self.begin - 200_000) },
                        { "author": { "login": "ann" }, "body": "Thanks!\n\n> starts with `None`\n\nThe first price has to be taken as it is.", "createdAt": iso(self.begin - 100_000) },
                    ],
                })
            })
            .collect()
    }
}

fn label(name: &str) -> Value {
    json!({ "name": name, "color": match name { "bug" => "d73a4a", "speed" => "fbca04", _ => "7057ff" } })
}

fn answer(status: u16, tag: Option<&str>, left: u64, now: u64, body: &str, include: bool) -> i32 {
    let ok = status < 300;
    if include {
        let tag = tag.map(|t| format!("Etag: {t}\r\n")).unwrap_or_default();
        print!("HTTP/2.0 {status} x\r\n{tag}X-Ratelimit-Limit: 5000\r\nX-Ratelimit-Remaining: {left}\r\nX-Ratelimit-Reset: {}\r\n\r\n", now + 900);
    }
    print!("{body}");
    if !ok {
        eprintln!("gh: HTTP {status}");
    }
    i32::from(!ok)
}
