//! `LITEBRISK_IDE_SMOKE_CONFIGS=1` on an empty folder: Dockerfile, Compose, pyproject.toml and
//! files with a schema (problems, completion, documentation, Go to Declaration, the name in
//! the status bar), and vulnerable packages. The schema site and the vulnerability database are
//! a server on 127.0.0.1 inside the smoke. `=docker`, `=schema` and `=vulns` stay open there.
//! Exits with code 1 on a failed check.

use super::refine::Smoke;
use crate::workspace::problems_ui::ProblemsTab;
use crate::workspace::{BottomTool, Workspace};
use gpui::{AsyncWindowContext, Context, Window};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const DOCKERFILE: &str = "FROM python AS base\r\nCOPY app.py missing.py /app/\r\nRUN cd /app\r\nCOPPY x y\r\nFROM base AS last\r\nCOPY --from=base /app /app\r\nCMD python app.py\r\n";
const COMPOSE: &str = "services:\n  web:\n    build: .\n    depends_on: [db, gone]\n    image: \"x:${TAG}\"\n    restart: sometimes\n  db:\n    image: postgres:16\n";
const SCHEMA: &str = r#"{"title": "Жук settings", "type": "object", "properties": {"color": {"enum": ["red", "green"], "description": "The color of the bug."}, "size": {"type": "integer"}}, "additionalProperties": false}"#;

/// Answers every request; `asked` gets their first lines and bodies.
fn serve(asked: Arc<Mutex<Vec<String>>>) -> std::io::Result<u16> {
    let l = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = l.local_addr()?.port();
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            let asked = asked.clone();
            std::thread::spawn(move || {
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let mut got = Vec::new();
                let mut buf = [0; 8192];
                // The head, then as much as it says.
                loop {
                    let n = s.read(&mut buf).unwrap_or(0);
                    got.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&got).into_owned();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        if n == 0 {
                            return;
                        }
                        continue;
                    };
                    let length = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:")?.trim().parse::<usize>().ok()).unwrap_or(0);
                    if body.len() >= length || n == 0 {
                        let answer = answer(head.lines().next().unwrap_or_default(), body);
                        if let Ok(mut a) = asked.lock() {
                            a.push(format!("{} {body}", head.lines().next().unwrap_or_default()));
                        }
                        let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len()).as_bytes());
                        return;
                    }
                }
            });
        }
    });
    Ok(port)
}

fn answer(line: &str, body: &str) -> String {
    if line.contains("/s.json") {
        return SCHEMA.into();
    }
    if line.contains("/querybatch") {
        let asked: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
        let results = asked["queries"].as_array().into_iter().flatten().map(|q| match q["package"]["name"].as_str() {
            Some("litebrisk-smoke-old") => serde_json::json!({"vulns": [{"id": "GHSA-aaaa", "modified": "1"}]}),
            _ => serde_json::json!({}),
        });
        return serde_json::json!({ "results": results.collect::<Vec<_>>() }).to_string();
    }
    serde_json::json!({
        "id": "GHSA-aaaa", "modified": "1", "aliases": ["CVE-2026-0001"], "summary": "Runs what it should not",
        "database_specific": {"severity": "HIGH"},
        "affected": [{"package": {"name": "litebrisk-smoke-old", "ecosystem": "PyPI"}, "ranges": [{"type": "ECOSYSTEM", "events": [{"introduced": "0"}, {"fixed": "1.4.2"}]}]}]
    })
    .to_string()
}

impl Workspace {
    pub(in crate::workspace) fn configs_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let hold = std::env::var("LITEBRISK_IDE_SMOKE_CONFIGS").unwrap_or_default();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let port = match serve(asked.clone()) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("smoke-configs: FAIL no local server: {e}");
                std::process::exit(1);
            }
        };
        std::env::set_var("LITEBRISK_IDE_OSV_API", format!("http://127.0.0.1:{port}/v1"));
        // The update must not reach a real package index.
        std::env::set_var("PIP_NO_INDEX", "1");
        std::env::set_var("UV_OFFLINE", "1");
        cx.spawn_in(window, async move |this, cx| {
            let mut s = Smoke { name: "configs", this, failed: false };
            s.until(cx, |t, cx| t.interpreter(cx).is_some()).await;
            if matches!(hold.as_str(), "1" | "docker") {
                docker(&mut s, &root, cx).await;
            }
            if matches!(hold.as_str(), "1" | "schema") {
                schema(&mut s, &root, port, &asked, cx).await;
            }
            if matches!(hold.as_str(), "1" | "vulns") {
                vulns(&mut s, &root, &asked, hold == "vulns", cx).await;
            }
            if hold == "1" {
                std::process::exit(i32::from(s.failed));
            }
        })
        .detach();
    }
}

/// The messages of the active file.
fn messages(t: &Workspace, cx: &gpui::App) -> Vec<String> {
    t.active_editor().map(|e| e.read(cx).diagnostics.iter().map(|d| d.message.clone()).collect()).unwrap_or_default()
}

async fn has_problems(s: &mut Smoke, wanted: &[&str], what: &str, cx: &mut AsyncWindowContext) {
    let ok = s.until(cx, |t, cx| wanted.iter().all(|w| messages(t, cx).iter().any(|m| m.contains(w)))).await;
    let got = s.this.update(cx, |t, cx| messages(t, cx)).unwrap_or_default();
    s.check(ok, what, got);
}

async fn offers(s: &mut Smoke, typed: &str, wanted: &str, what: &str, cx: &mut AsyncWindowContext) {
    let Some(ed) = s.this.update(cx, |t, _| t.active_editor().cloned()).ok().flatten() else { return };
    // One key at a time: the list opens at the first one.
    for c in typed.chars() {
        let _ = ed.update(cx, |e, cx| e.type_for_smoke(c.encode_utf8(&mut [0; 4]), cx));
        cx.background_executor().timer(Duration::from_millis(30)).await;
    }
    let ok = s.until(cx, |_, cx| ed.read(cx).completion_labels_for_smoke().iter().any(|l| l == wanted)).await;
    let got = ed.update(cx, |e, _| e.completion_labels_for_smoke()).unwrap_or_default();
    s.check(ok, what, got);
}

async fn docker(s: &mut Smoke, root: &Path, cx: &mut AsyncWindowContext) {
    let _ = std::fs::write(root.join("app.py"), "");
    let _ = std::fs::write(root.join(".env"), "TAG=1\n");
    let Some(ed) = s.open(&root.join("Dockerfile"), DOCKERFILE, cx) else { return s.check(false, "a Dockerfile", ()) };
    has_problems(s, &["'COPPY'", "'missing.py'", "WORKDIR", "'python'", "stop signal"], "a Dockerfile's problems", cx).await;
    s.caret(&ed, "--from=ba", cx);
    s.press("ctrl-b", cx);
    let ok = s.until(cx, |_, cx| ed.read(cx).caret_line_col().0 == 0).await;
    s.check(ok, "Ctrl+B goes to the stage", ());
    s.caret(&ed, "CMD python app.py\n", cx);
    offers(s, "wor", "WORKDIR", "instructions are completed", cx).await;
    s.press("enter", cx);
    s.text_has(&ed, "\nWORKDIR ", "and written", cx).await;

    let Some(ed) = s.open(&root.join("compose.yaml"), COMPOSE, cx) else { return s.check(false, "a Compose file", ()) };
    has_problems(s, &["'gone'", "Should be"], "a Compose file's problems", cx).await;
    let name = ed.update(cx, |e, _| e.schema_name.clone()).ok().flatten();
    s.check(name.as_deref() == Some("Compose file"), "the schema's name", &name);
    s.caret(&ed, "depends_on: [d", cx);
    s.press("ctrl-b", cx);
    let ok = s.until(cx, |_, cx| ed.read(cx).caret_line_col().0 == 6).await;
    s.check(ok, "Ctrl+B goes to the service", ());
    s.caret(&ed, "${TA", cx);
    s.press("ctrl-b", cx);
    let ok = s.until(cx, |t, cx| t.active_editor().is_some_and(|e| e.read(cx).path.as_deref().is_some_and(|p| p.ends_with(".env")))).await;
    s.check(ok, "and to the variable's .env file", ());
    let Some(ed) = s.open(&root.join("compose.yaml"), COMPOSE, cx) else { return };
    s.caret(&ed, "postgres:16\n", cx);
    offers(s, "    heal", "healthcheck", "keys of a service are completed", cx).await;
}

async fn schema(s: &mut Smoke, root: &Path, port: u16, asked: &Arc<Mutex<Vec<String>>>, cx: &mut AsyncWindowContext) {
    let text = format!("{{\n  \"$schema\": \"http://127.0.0.1:{port}/s.json\",\n  \"color\": \"blue\",\n  \"size\": 1\n}}\n");
    let Some(ed) = s.open(&root.join("жук 1.json"), &text, cx) else { return s.check(false, "a file with a schema", ()) };
    let ok = s.until(cx, |_, cx| ed.read(cx).schema_name.as_deref().is_some_and(|n| n.contains("not loaded"))).await;
    s.check(ok && asked.lock().is_ok_and(|a| a.is_empty()), "nothing is loaded before the user agrees", asked);
    if !s.choose("Load schemas from 127.0.0.1", cx).await {
        return;
    }
    has_problems(s, &["Should be one of: red, green"], "then the schema checks the file", cx).await;
    let name = ed.update(cx, |e, _| e.schema_name.clone()).ok().flatten();
    s.check(name.as_deref() == Some("Жук settings"), "and gives its title", &name);
    s.caret(&ed, "\"colo", cx);
    s.press("ctrl-q", cx);
    let ok = s.until(cx, |_, cx| ed.read(cx).doc_shown_text().0.is_some_and(|t| t.contains("color of the bug"))).await;
    let got = ed.update(cx, |e, _| e.doc_shown_text().0).unwrap_or_default();
    s.check(ok, "Quick Documentation has the description", got);
    let _ = s.open(&root.join("pyproject.toml"), "[project]\nname = 5\n", cx);
    has_problems(s, &["Should be: string"], "pyproject.toml is checked by our own description", cx).await;
}

async fn vulns(s: &mut Smoke, root: &Path, asked: &Arc<Mutex<Vec<String>>>, hold: bool, cx: &mut AsyncWindowContext) {
    // Smokes run without a known package index: then only what the lock file ascribes to
    // pypi.org is asked about.
    let _ = std::fs::write(root.join("uv.lock"), "[[package]]\nname = \"litebrisk-smoke-old\"\nsource = { registry = \"https://pypi.org/simple\" }\n");
    let file = root.join("requirements.txt");
    let Some(ed) = s.open(&file, "# жук\nlitebrisk-smoke-old==1.0\nown==1+corp\n", cx) else { return s.check(false, "a requirements file", ()) };
    let _ = s.this.update_in(cx, |t, window, cx| t.dispatch(keymap::Action::VulnerableDependencies, window, cx));
    cx.background_executor().timer(Duration::from_millis(600)).await;
    let sent = |asked: &Arc<Mutex<Vec<String>>>| asked.lock().map(|a| a.iter().filter(|l| l.contains("/v1/")).cloned().collect::<Vec<_>>()).unwrap_or_default();
    let tab = s.this.update(cx, |t, _| t.bottom == Some(BottomTool::Problems) && t.problems.tab == ProblemsTab::Vulnerable).unwrap_or(false);
    s.check(tab && sent(asked).is_empty(), "the tab is open and nothing is sent before it is turned on", sent(asked));
    let _ = s.this.update(cx, |t, cx| t.turn_on_vulns_for_smoke(cx));
    let ok = s.until(cx, |t, _| t.vulns_for_smoke().is_some()).await;
    let got = s.this.update(cx, |t, _| t.vulns_for_smoke()).ok().flatten();
    s.check(ok && got == Some(vec![("litebrisk-smoke-old".into(), Some("1.4.2".into()), 1)]), "the vulnerable package and its fix", &got);
    let all = sent(asked).concat();
    s.check(!all.contains("corp") && !all.contains("requirements") && all.contains("litebrisk-smoke-old"), "only names and versions were sent", &all);
    has_problems(s, &["CVE-2026-0001"], "the requirement is marked", cx).await;
    if hold {
        return;
    }
    let _ = s.this.update_in(cx, |t, window, cx| t.focus_editor(window, cx));
    s.caret(&ed, "\nlitebrisk", cx);
    if s.choose("Update 'litebrisk-smoke-old' to 1.4.2", cx).await {
        s.text_has(&ed, "litebrisk-smoke-old==1.4.2", "the update changes the file", cx).await;
        let ok = s.until(cx, |t, _| t.status.starts_with("Failed:")).await;
        let got = s.this.update(cx, |t, _| t.status.clone()).unwrap_or_default();
        s.check(ok, "and goes through the package installer (which has no index here)", got);
    }
}
