//! A GitLab server for tests: a few answers of the REST API at 127.0.0.1, and a record of
//! what was asked. It knows one project, `team/app`, with the merge requests !7 and !8.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

pub const TOKEN: &str = "glpat-fake-token";
/// The head commit of !7.
pub const HEAD: &str = "1111111111111111111111111111111111111111";

#[derive(Clone, Debug, PartialEq)]
pub struct Asked {
    pub method: String,
    pub path: String,
    pub body: Value,
}

pub struct Fake {
    /// `127.0.0.1:<port>`
    pub host: String,
    asked: Arc<Mutex<Vec<Asked>>>,
}

impl Fake {
    pub fn start() -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let host = listener.local_addr()?.to_string();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (h, a) = (host.clone(), asked.clone());
        // It lives as long as the test's process.
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let (h, a) = (h.clone(), a.clone());
                std::thread::spawn(move || answer(s, &h, &a));
            }
        });
        Ok(Self { host, asked })
    }

    /// The changes that were asked for, in order.
    pub fn writes(&self) -> Vec<Asked> {
        self.asked.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|a| a.method != "GET").cloned().collect()
    }
}

fn answer(mut s: TcpStream, host: &str, asked: &Mutex<Vec<Asked>>) -> Option<()> {
    let mut r = BufReader::new(s.try_clone().ok()?);
    let mut line = String::new();
    r.read_line(&mut line).ok()?;
    let mut words = line.split_whitespace();
    let (method, target) = (words.next()?.to_string(), words.next()?.to_string());
    let (mut length, mut token) = (0, String::new());
    loop {
        let mut h = String::new();
        r.read_line(&mut h).ok()?;
        let Some((name, value)) = h.trim_end().split_once(':') else { break };
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.trim().parse().ok()?,
            "private-token" => token = value.trim().to_string(),
            _ => {}
        }
    }
    let mut body = vec![0; length];
    r.read_exact(&mut body).ok()?;
    let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let path = target.strip_prefix("/api/v4/").unwrap_or(&target).to_string();
    let (status, next, value) = match token == TOKEN {
        true => reply(&method, &path, &body, host),
        // A server that repeats what it was sent.
        false => (401, "", json!({"message": format!("401 Unauthorized {token}")})),
    };
    asked.lock().ok()?.push(Asked { method, path, body });
    let text = value.to_string();
    write!(s, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nX-Next-Page: {next}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len()).ok()
}

fn user(name: &str) -> Value {
    json!({"username": name})
}

fn request(number: u64, host: &str) -> Value {
    let ready = number == 7;
    json!({
        "iid": number, "title": if ready { "Поиск по каталогу" } else { "Try a new cache" }, "description": "Adds **search**.\r\n<!-- template -->",
        "author": user("ana"), "state": "opened", "draft": !ready, "source_branch": if ready { "search" } else { "cache" }, "target_branch": "main",
        "source_project_id": 1, "target_project_id": 1,
        "created_at": "2026-12-01T10:00:00.000Z", "updated_at": "2026-12-02T10:00:00.000Z",
        "web_url": format!("http://{host}/team/app/-/merge_requests/{number}"),
        "sha": HEAD, "has_conflicts": false, "detailed_merge_status": if ready { "not_approved" } else { "draft_status" },
        "diff_refs": {"base_sha": "b0", "start_sha": "s0", "head_sha": HEAD},
        "head_pipeline": {"id": 90, "project_id": 1, "status": "failed", "web_url": format!("http://{host}/team/app/-/pipelines/90")},
    })
}

fn note(id: u64, who: &str, body: &str, position: Value) -> Value {
    let on_line = !position.is_null();
    json!({"id": id, "author": user(who), "body": body, "created_at": format!("2026-12-01T1{}:00:00.000Z", id % 10), "system": false,
        "resolvable": on_line, "resolved": false, "position": position})
}

fn reply(method: &str, path: &str, body: &Value, host: &str) -> (u16, &'static str, Value) {
    let ok = |v: Value| (200, "", v);
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    if path == "user" {
        return ok(user("ana"));
    }
    let Some(path) = path.strip_prefix("projects/") else { return (404, "", json!({"error": "404 Not Found"})) };
    if method == "GET" && path == "1/pipelines/90/jobs" {
        return ok(json!([
            {"name": "lint", "stage": "check", "status": "success", "web_url": "https://ci/1"},
            {"name": "test", "stage": "test", "status": "failed", "web_url": "https://ci/2"},
            {"name": "docs", "stage": "test", "status": "failed", "allow_failure": true},
            {"name": "deploy", "stage": "deploy", "status": "manual"},
        ]));
    }
    let Some(path) = path.strip_prefix("team%2Fapp") else { return (404, "", json!({"message": "404 Project Not Found"})) };
    match (method, path) {
        ("GET", "") => ok(json!({"default_branch": "main", "squash_option": "default_on", "remove_source_branch_after_merge": true, "merge_method": "merge"})),
        ("GET", "/merge_requests") if query.contains("state=opened") || query.contains("state=all") => ok(json!([request(7, host), request(8, host)])),
        ("GET", "/merge_requests") => ok(json!([])),
        ("POST", "/merge_requests") if body["source_branch"] == body["target_branch"] => {
            (409, "", json!({"message": {"base": ["You can't use same project/branch for source and target"]}}))
        }
        ("POST", "/merge_requests") => (201, "", request(9, host)),
        _ => {
            let Some((number, rest)) = path.strip_prefix("/merge_requests/").map(|p| p.split_once('/').unwrap_or((p, ""))) else {
                return (404, "", json!({"error": "404 Not Found"}));
            };
            match (method, rest) {
                ("GET", "") => ok(request(number.parse().unwrap_or(0), host)),
                ("GET", "notes") if query.ends_with("&page=1") => {
                    (200, "2", json!([note(1, "ana", "Ready for review", Value::Null), {"id": 2, "system": true, "body": "added 1 commit", "author": user("ana")}]))
                }
                ("GET", "notes") => ok(json!([note(3, "bob", "Looks good", Value::Null)])),
                ("GET", "approvals") => {
                    ok(json!({"approvals_required": 2, "approvals_left": 1, "approved_by": [{"user": user("bob"), "approved_at": "2026-12-02T09:00:00Z"}]}))
                }
                ("GET", "discussions") => {
                    let at = json!({"old_path": "app.py", "new_path": "app.py", "old_line": null, "new_line": 2});
                    ok(json!([
                        {"id": "aa11", "notes": [note(4, "bob", "Why this?", at.clone()), note(5, "ana", "For speed", at)]},
                        {"id": "cc33", "notes": [note(1, "ana", "Ready for review", Value::Null)]},
                    ]))
                }
                ("GET", "diffs") => ok(json!([
                    {"old_path": "app.py", "new_path": "app.py", "a_mode": "100644", "b_mode": "100644", "diff": "@@ -1,3 +1,3 @@\n import re\n-old = 1\n+new = 2\n end = 3\n"},
                    {"old_path": "a.py", "new_path": "пакет/b.py", "renamed_file": true, "diff": ""},
                    {"old_path": "logo.png", "new_path": "logo.png", "new_file": true, "b_mode": "100644", "too_large": true, "diff": ""},
                ])),
                ("POST", "discussions") if body["body"] == "refuse" => (400, "", json!({"message": "400 Bad request - Note {:line_code=>[\"can't be blank\"]}"})),
                ("PUT", "merge") if body["sha"] != HEAD => (409, "", json!({"message": "SHA does not match HEAD of source branch"})),
                ("PUT", "merge") if number == "8" => (405, "", json!({"message": "405 Method Not Allowed"})),
                ("POST", "approve") if number == "8" => (401, "", json!({"message": "You cannot approve your own merge request"})),
                ("POST" | "PUT", _) => (201, "", json!({"id": 100})),
                _ => (404, "", json!({"error": "404 Not Found"})),
            }
        }
    }
}
