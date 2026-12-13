//! Smoke of requests and routes on a small FastAPI project: the endpoint icons next to the
//! handlers, Ctrl+B from an `.http` request line and from a test-client call to the
//! handler, Find Requests of a route, and Search Everywhere by URL path. Exits with 1 on a
//! failed check.

use crate::workspace::Workspace;
use gpui::{Context, Window};
use keymap::Action;

const FILES: &[(&str, &str)] = &[
    ("app/__init__.py", ""),
    ("app/main.py", "from fastapi import FastAPI\n\nfrom .routers import items\n\napp = FastAPI()\napp.include_router(items.router, prefix=\"/api\")\n\n\n@app.get(\"/\")\nasync def root():\n    return {}\n"),
    ("app/routers/__init__.py", ""),
    (
        "app/routers/items.py",
        "from fastapi import APIRouter\n\nrouter = APIRouter(prefix=\"/items\")\n\n\n@router.get(\"/{item_id}\")\nasync def read_item(item_id: int):\n    return {\"id\": item_id}\n\n\n@router.post(\"/\")\nasync def create_item(item: dict):\n    return item\n",
    ),
    ("requests.http", "### One item\nGET http://127.0.0.1:8000/api/items/42\n\n### Create\nPOST http://127.0.0.1:8000/api/items/\nContent-Type: application/json\n\n{}\n"),
    ("tests/test_items.py", "def test_read(client):\n    assert client.get(\"/api/items/7\").status_code == 200\n"),
];

fn check(ok: bool, what: &str, got: impl std::fmt::Debug) {
    if ok {
        eprintln!("smoke-fastapi: ok {what}");
    } else {
        eprintln!("smoke-fastapi: FAIL {what}: {got:?}");
        std::process::exit(1);
    }
}

impl Workspace {
    /// LITEBRISK_IDE_SMOKE_FASTAPI=1|hold on an empty folder.
    pub(in crate::workspace) fn fastapi_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (rel, text) in FILES {
            let p = self.root.join(rel);
            let _ = std::fs::create_dir_all(p.parent().unwrap());
            let _ = std::fs::write(p, text);
        }
        self.web.stale = true;
        self.scan_web(Some(window), cx);
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(std::time::Duration::from_millis(ms));
            let here = |this: &Workspace, cx: &gpui::App| {
                this.active_editor().map(|e| {
                    let e = e.read(cx);
                    format!("{}:{}", e.title(), e.caret_line_col().0 + 1)
                })
            };
            let open_at = |this: &mut Workspace, rel: &str, needle: &str, window: &mut Window, cx: &mut Context<Workspace>| {
                let p = this.root.join(rel);
                this.open_file(&p, window, cx);
                if let Some(ed) = this.active_editor().cloned() {
                    ed.update(cx, |e, cx| {
                        let text = e.text_string();
                        if let Some(b) = text.find(needle) {
                            let before = &text[..b + 1];
                            let line = before.matches('\n').count();
                            let col = before[before.rfind('\n').map(|i| i + 1).unwrap_or(0)..].chars().count();
                            e.select_on_line(line, col..col, cx);
                        }
                    });
                }
            };
            pause(1200).await;
            let _ = this.update_in(cx, |this, window, cx| {
                open_at(this, "app/routers/items.py", "router", window, cx);
            });
            pause(400).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let ed = this.active_editor().unwrap().clone();
                let marks: Vec<usize> = (0..ed.read(cx).buffer.len_lines()).filter(|&l| ed.read(cx).is_route_line(l)).map(|l| l + 1).collect();
                check(marks == [7, 12], "endpoint icons on the def lines of the handlers", &marks);
                open_at(this, "requests.http", "/api/items/42", window, cx);
                this.dispatch(Action::GotoDeclaration, window, cx);
            });
            pause(600).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let got = here(this, cx);
                check(got.as_deref() == Some("items.py:7"), "Ctrl+B on the GET request line opens read_item", &got);
                open_at(this, "requests.http", "/api/items/\n", window, cx);
                this.dispatch(Action::GotoDeclaration, window, cx);
            });
            pause(600).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let got = here(this, cx);
                check(got.as_deref() == Some("items.py:12"), "Ctrl+B on the POST request line opens create_item", &got);
                open_at(this, "tests/test_items.py", "/api/items/7", window, cx);
                this.dispatch(Action::GotoDeclaration, window, cx);
            });
            pause(600).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let got = here(this, cx);
                check(got.as_deref() == Some("items.py:7"), "Ctrl+B on client.get(...) opens read_item", &got);
                let route = this.web.index.as_ref().and_then(|i| i.routes.iter().find(|r| r.path == "/api/items/{item_id}").cloned());
                check(route.is_some(), "the route is indexed", "none");
                this.find_requests(route.unwrap(), window, cx);
            });
            pause(600).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let found = this.smoke_find_hits();
                check(found == ["requests.http:2", "tests/test_items.py:2"], "Find Requests lists the .http request and the test", &found);
                this.dispatch(Action::SearchEverywhere, window, cx);
                this.smoke_query("/api/items/5");
                let got = this.smoke_popup();
                check(got.contains("\"GET /api/items/{item_id}\""), "Search Everywhere finds the route of /api/items/5", &got);
                this.smoke_query("post /items");
                let got = this.smoke_popup();
                check(got.contains("[\"POST /api/items/\""), "Search Everywhere: post /items", &got);
                this.smoke_press("enter", window, cx);
                let got = here(this, cx);
                check(got.as_deref() == Some("items.py:12"), "Enter on the route opens its handler", &got);
                eprintln!("smoke-fastapi: done");
                if std::env::var("LITEBRISK_IDE_SMOKE_FASTAPI").as_deref() != Ok("hold") {
                    cx.quit();
                }
            });
        })
        .detach();
    }
}
