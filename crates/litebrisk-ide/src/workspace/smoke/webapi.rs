//! `LITEBRISK_IDE_SMOKE_WEBAPI=1` on an empty scratch folder (only 127.0.0.1 is contacted): work
//! with web frameworks. A small server of its own gives an OpenAPI schema, wants a token and
//! remembers what it was sent. Then: the Endpoints window by file and by method, a request with
//! data from a Pydantic model, the page of an API (a file and the server), the TypeScript
//! client and its update, received webhooks, a page that loads again, the Deployment report,
//! and schemas, routes and tests for a model with one Undo. No Python package is needed:
//! what only a real framework can say is checked by hand (docs/testing.md).
//! `=<stage>` stops with that stage on the screen: `endpoints`, `file`, `page`, `answer`,
//! `client`, `changes`, `old`, `hook`, `live`, `deploy`, `entity`, `balloon`.
//! Prints `smoke-webapi:` lines; exits 1 on a failure.

use crate::net_view::NetTool as _;
use crate::workspace::net_ui::Tool;
use crate::workspace::quality_ui::Report;
use crate::workspace::services_ui::Item;
use crate::workspace::Workspace;
use gpui::{point, px, AsyncWindowContext, Context, WeakEntity, Window};
use http_client::{send, Cancel, Prepared, Response};
use keymap::Action;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SCHEMA: &str = r##"{"openapi": "3.1.0", "info": {"title": "Крамниця", "version": "1.0", "description": "Orders of a small shop."}, "paths": {
  "/items": {
    "get": {"summary": "List items", "tags": ["items"], "parameters": [{"name": "limit", "in": "query", "schema": {"type": "integer", "default": 20, "maximum": 100}}], "responses": {"200": {"description": "All items", "content": {"application/json": {"schema": {"type": "array", "items": {"$ref": "#/components/schemas/Item"}}}}}}},
    "post": {"summary": "Add an item", "description": "The **name** must be new.", "tags": ["items"], "security": [{"login": []}], "requestBody": {"required": true, "content": {"application/json": {"schema": {"$ref": "#/components/schemas/ItemCreate"}}}}, "responses": {"201": {"description": "Made", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Item"}}}}, "422": {"description": "Not valid"}}}
  },
  "/items/{item_id}": {"get": {"summary": "One item", "tags": ["items"], "parameters": [{"name": "item_id", "in": "path", "required": true, "schema": {"type": "integer", "example": 7}}], "responses": {"200": {"description": "The item", "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Item"}}}}}}},
  "/orders": {"get": {"summary": "List orders", "tags": ["orders"], "responses": {"200": {"description": "Orders"}}}}@MORE@
}, "components": {"securitySchemes": {"login": {"type": "http", "scheme": "bearer"}}, "schemas": {
  "ItemCreate": {"type": "object", "required": ["name", "price"], "properties": {"name": {"type": "string", "maxLength": 40, "example": "Чай"}, "price": {"type": "number", "minimum": 0, "example": 12.5}, "tags": {"type": "array", "items": {"type": "string"}}, "size": {"type": "string", "enum": ["s", "m", "l"]}}},
  "Item": {"allOf": [{"$ref": "#/components/schemas/ItemCreate"}, {"type": "object", "required": ["id"], "properties": {"id": {"type": "integer"}, "parent": {"$ref": "#/components/schemas/Item"}}}]}
}}}"##;
const MORE: &str = r#", "/stock": {"get": {"summary": "What is left", "tags": ["orders"], "responses": {"200": {"description": "Numbers"}}}}"#;

const MAIN: &str = "from fastapi import FastAPI\nfrom fastapi.middleware.cors import CORSMiddleware\nfrom pydantic import BaseModel, Field\n\nfrom .database import get_db\n\napp = FastAPI(debug=True)\napp.add_middleware(CORSMiddleware, allow_origins=[\"*\"], allow_credentials=True)\nSECRET_KEY = \"changeme-hunter2\"\n\n\nclass ItemIn(BaseModel):\n    title: str = Field(examples=[\"Чай\"])\n    price: float = Field(gt=0)\n    tags: list[str] = []\n\n\n@app.get(\"/items\")\ndef items(limit: int = 20):\n    return []\n\n\n@app.post(\"/items\")\ndef add_item(item: ItemIn):\n    return item\n";
const DATABASE: &str = "from sqlalchemy import create_engine\nfrom sqlalchemy.orm import DeclarativeBase, sessionmaker\n\nengine = create_engine(\"sqlite:///./app.db\")\nSessionLocal = sessionmaker(engine)\n\n\nclass Base(DeclarativeBase):\n    pass\n\n\ndef get_db():\n    db = SessionLocal()\n    try:\n        yield db\n    finally:\n        db.close()\n";
const MODELS: &str = "from sqlalchemy import String\nfrom sqlalchemy.orm import Mapped, mapped_column\n\nfrom .database import Base\n\n\nclass Customer(Base):\n    __tablename__ = \"customers\"\n    id: Mapped[int] = mapped_column(primary_key=True)\n    name: Mapped[str] = mapped_column(String(40))\n    note: Mapped[str | None]\n";
const VIEWS: &str = "from rest_framework import viewsets\n\n\nclass BookViewSet(viewsets.ModelViewSet):\n    queryset = None\n";
const URLS: &str = "from django.urls import include, path\nfrom rest_framework.routers import DefaultRouter\n\nfrom .views import BookViewSet\n\nrouter = DefaultRouter()\nrouter.register(\"books\", BookViewSet, basename=\"book\")\n\nurlpatterns = [path(\"api/\", include(router.urls))]\n";

type This = WeakEntity<Workspace>;

fn check(ok: bool, what: &str, got: impl std::fmt::Debug) {
    if ok {
        eprintln!("smoke-webapi: ok {what}");
    } else {
        eprintln!("smoke-webapi: FAIL {what}: {got:?}");
        std::process::exit(1);
    }
}

#[derive(Default)]
struct Shop {
    more: AtomicBool,
    /// Every request that is not for the schema: its head and body.
    got: Mutex<Vec<String>>,
}

fn serve(shop: Arc<Shop>) -> Option<u16> {
    let l = TcpListener::bind("127.0.0.1:0").ok()?;
    let port = l.local_addr().ok()?.port();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let shop = shop.clone();
            std::thread::spawn(move || {
                let _ = answer(s, &shop);
            });
        }
    });
    Some(port)
}

fn answer(mut s: TcpStream, shop: &Shop) -> std::io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    let (mut all, mut buf) = (Vec::new(), [0; 4096]);
    let text = loop {
        let n = s.read(&mut buf)?;
        all.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&all).into_owned();
        if let Some((head, _)) = text.split_once("\r\n\r\n") {
            let len = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:")?.trim().parse().ok()).unwrap_or(0);
            if all.len() >= head.len() + 4 + len {
                break text;
            }
        }
        if n == 0 {
            return Ok(());
        }
    };
    let line = text.lines().next().unwrap_or_default();
    let (status, kind, body) = if line.contains("/openapi.json") {
        let more = if shop.more.load(Ordering::SeqCst) { MORE } else { "" };
        ("200 OK", "application/json", SCHEMA.replace("@MORE@", more))
    } else {
        if let Ok(mut g) = shop.got.lock() {
            g.push(text.clone());
        }
        if line.starts_with("GET /page") {
            ("200 OK", "text/html; charset=utf-8", "<html><body>Крамниця</body></html>".into())
        } else if line.starts_with("POST /items") && !text.contains("Bearer hunter2") {
            ("401 Unauthorized", "application/json", "{\"detail\": \"Not authenticated\"}".into())
        } else if line.starts_with("POST /items") {
            ("201 Created", "application/json", "{\"id\": 1, \"name\": \"Чай\"}".into())
        } else {
            ("200 OK", "application/json", "{\"ok\": true}".into())
        }
    };
    write!(s, "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
}

async fn pause(cx: &AsyncWindowContext, ms: u64) {
    cx.background_executor().timer(Duration::from_millis(ms)).await;
}

/// Waits until `get` gives something; none in 20 s is a failure.
async fn until<T>(this: &This, cx: &mut AsyncWindowContext, what: &str, get: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) -> Option<T>) -> T {
    for _ in 0..200 {
        if let Some(v) = this.update_in(cx, |t, w, cx| get(t, w, cx)).ok().flatten() {
            return v;
        }
        pause(cx, 100).await;
    }
    let status = this.update(cx, |t, _| t.status.clone()).unwrap_or_default();
    check(false, what, format!("nothing in 20 seconds; the status is {status:?}"));
    std::process::exit(1);
}

async fn ask(cx: &AsyncWindowContext, method: &str, url: String, headers: &[(&str, &str)], body: &[u8]) -> Result<Response, String> {
    let req = Prepared {
        method: method.into(),
        url,
        headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        body: body.to_vec(),
        follow_redirects: false,
        timeout: Duration::from_secs(5),
        connect_timeout: Duration::from_secs(5),
    };
    cx.background_executor().spawn(async move { send(&req, &Cancel::default()) }).await
}

fn text(t: &Workspace, cx: &gpui::App) -> String {
    t.active_editor().map(|e| e.read(cx).text_string()).unwrap_or_default()
}

fn page(t: &Workspace, cx: &gpui::App) -> Option<String> {
    Some(t.active_api(cx)?.read(cx).smoke_state(cx))
}

/// The tool that is shown in Services.
fn shown(t: &Workspace) -> Option<Tool> {
    match t.services.selected {
        Some(Item::Tool(id)) => t.net.tool(id).cloned(),
        _ => None,
    }
}

impl Workspace {
    pub(in crate::workspace) fn webapi_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shop = Arc::new(Shop::default());
        let Some(port) = serve(shop.clone()) else { return check(false, "a local server", "cannot bind 127.0.0.1") };
        let base = format!("http://127.0.0.1:{port}");
        let root = self.root.clone();
        let schema = SCHEMA.replace("@MORE@", "");
        let files = [
            ("app/__init__.py", ""),
            ("app/main.py", MAIN),
            ("app/database.py", DATABASE),
            ("app/models.py", MODELS),
            ("books/__init__.py", ""),
            ("books/views.py", VIEWS),
            ("books/urls.py", URLS),
            ("manage.py", "import os\nos.environ.setdefault('DJANGO_SETTINGS_MODULE', 'site1.settings')\n"),
            ("site1/settings.py", "ROOT_URLCONF = \"books.urls\"\nDEBUG = True\nALLOWED_HOSTS = []\nSECRET_KEY = \"django-insecure-hunter2\"\n"),
            ("Dockerfile", "FROM python:3.13\nCMD [\"fastapi\", \"dev\", \"app/main.py\"]\n"),
            ("docs/openapi схема.json", schema.as_str()),
            ("package.json", "{\"name\": \"front\"}\n"),
            ("src/index.ts", "export {};\n"),
        ];
        for (rel, text) in files {
            let p = root.join(rel);
            let done = p.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&p, text.replace('\n', "\r\n")));
            check(done.is_ok(), &format!("{rel} written"), done);
        }
        self.files_changed_on_disk(std::slice::from_ref(&root), cx);
        self.scan_web(None, cx);
        // Django itself is not here: the report must do without it.
        platform::trust::set_restricted(true);
        let stage = std::env::var("LITEBRISK_IDE_SMOKE_WEBAPI").unwrap_or_default();
        cx.spawn_in(window, async move |this, cx| {
            let stop = |name: &str| stage == name;
            let dispatch = |cx: &mut AsyncWindowContext, a: Action| {
                let _ = this.update_in(cx, |t, w, cx| t.dispatch(a, w, cx));
            };
            let press = |cx: &mut AsyncWindowContext, keys: &str| {
                let _ = this.update_in(cx, |t, w, cx| t.smoke_press(keys, w, cx));
            };

            // 1. Endpoints.
            until(&this, cx, "the project is read", |t, _, _| t.web.index.as_ref().filter(|i| i.routes.len() > 2).map(|_| ())).await;
            dispatch(cx, Action::ToggleEndpointsWindow);
            let lines = until(&this, cx, "the Endpoints window", |t, _, cx| Some(t.endpoints.smoke_model()?.read(cx).smoke_lines()).filter(|l| l.len() > 3)).await;
            let has = |all: &[String], line: &str| all.iter().any(|l| l == line);
            check(has(&lines, "app/main.py 2") && has(&lines, "GET /items") && has(&lines, "POST /items"), "endpoints are listed by file", &lines);
            check(lines.iter().any(|l| l.contains("api/books/<pk>/") || l.contains("/api/books/<str:pk>/")) && lines.iter().any(|l| l.contains("POST") && l.contains("/api/books/")), "the routes of DefaultRouter", &lines);
            let filtered = |cx: &mut AsyncWindowContext, words: &'static str, method: Option<&'static str>| {
                let got = this.update(cx, |t, cx| {
                    t.endpoints.smoke_model().map(|m| {
                        m.update(cx, |m, cx| {
                            m.smoke_filter(words, method, cx);
                            m.smoke_lines()
                        })
                    })
                });
                got.ok().flatten().unwrap_or_default()
            };
            let posts = filtered(cx, "", Some("POST"));
            check(has(&posts, "POST /items") && !has(&posts, "GET /items"), "only POST", &posts);
            let items = filtered(cx, "items", None);
            check(items.len() == 3, "a word in the filter", &items);
            filtered(cx, "", None);
            if stop("endpoints") {
                return;
            }
            dispatch(cx, Action::ToggleEndpointsWindow);
            // A request for the handler, with data for its model.
            let made = this.update_in(cx, |t, w, cx| {
                let r = t.web.index.as_ref().and_then(|i| i.routes.iter().find(|r| r.handler == "add_item").cloned());
                if let Some(r) = r {
                    t.http_generate("POST", &r, w, cx);
                }
            });
            check(made.is_ok(), "a request for a route", ());
            let made = until(&this, cx, "the request of a route", |t, _, cx| Some(text(t, cx)).filter(|t| t.contains("POST "))).await;
            check(made.contains("/items") && made.contains("\"title\": \"Чай\"") && made.contains("\"price\""), "the request has data for its Pydantic model", &made);

            // 2. The page of a schema file, then of the running server.
            let schema = root.join("docs").join("openapi схема.json");
            let _ = this.update_in(cx, |t, w, cx| t.open_file(&schema, w, cx));
            let shown_as_text = this.update(cx, |t, cx| t.active_api(cx).is_none()).unwrap_or(false);
            check(shown_as_text, "a schema opens as text", ());
            dispatch(cx, Action::ApiPage);
            let s = until(&this, cx, "the page of the file", |t, _, cx| page(t, cx).filter(|s| s.contains("orders"))).await;
            check(s.starts_with("Крамниця 1.0 | items 3, orders 1 |"), "operations by tag", &s);
            if stop("file") {
                return;
            }
            dispatch(cx, Action::ApiPage);
            let back = this.update(cx, |t, cx| t.active_api(cx).is_none()).unwrap_or(false);
            check(back, "and the text again", ());

            let _ = this.update_in(cx, |t, w, cx| t.open_api(&base, w, cx));
            until(&this, cx, "the page of the server", |t, _, cx| page(t, cx).filter(|s| s.contains("items 3"))).await;
            let on_page = |cx: &mut AsyncWindowContext, f: &dyn Fn(&mut crate::api_view::ApiView, &mut Context<crate::api_view::ApiView>)| {
                let _ = this.update(cx, |t, cx| {
                    if let Some(v) = t.active_api(cx) {
                        v.update(cx, |v, cx| f(v, cx));
                    }
                });
            };
            let operation = |method: &'static str, path: &'static str| {
                move |v: &mut crate::api_view::ApiView, cx: &mut Context<crate::api_view::ApiView>| match v.smoke_operation(method, path) {
                    Some(ix) => v.open(ix, cx),
                    None => check(false, "an operation of the schema", path),
                }
            };
            on_page(cx, &operation("POST", "/items"));
            if stop("page") {
                return;
            }
            on_page(cx, &|v, cx| v.send(cx));
            let s = until(&this, cx, "an answer without a token", |t, _, cx| page(t, cx).filter(|s| s.contains("401"))).await;
            check(s.contains("without token") && s.contains("Not authenticated"), "the page says that the token is missing", &s);
            on_page(cx, &|v, cx| {
                v.smoke_fill("token", "hunter2", cx);
                v.send(cx);
            });
            let s = until(&this, cx, "an answer", |t, _, cx| page(t, cx).filter(|s| s.contains("201"))).await;
            check(s.contains("Чай") && s.contains("without  |"), "the answer is shown in place", &s);
            let got = shop.got.lock().map(|g| g.last().cloned().unwrap_or_default()).unwrap_or_default();
            check(got.contains("\"name\": \"Чай\"") && got.contains("12.5"), "the body was the example of the schema", &got);
            let request = this.update(cx, |t, cx| t.active_api(cx)?.read(cx).text(cx)).ok().flatten().unwrap_or_default();
            check(request.contains("{{token}}") && !request.contains("hunter2"), "the request as text has no secret", &request);
            if stop("answer") {
                return;
            }
            on_page(cx, &operation("GET", "/items/{item_id}"));
            on_page(cx, &|v, cx| {
                v.smoke_fill("item_id", "a b/ї", cx);
                v.send(cx);
            });
            until(&this, cx, "an answer with a path", |t, _, cx| page(t, cx).filter(|s| s.contains("\"ok\""))).await;
            let got = shop.got.lock().map(|g| g.last().cloned().unwrap_or_default()).unwrap_or_default();
            check(got.starts_with("GET /items/a%20b%2F%D1%97 "), "a value in the path is escaped", got.lines().next());

            // 3. The TypeScript client.
            let _ = this.update_in(cx, |t, w, cx| t.open_ts_client(Some(base.clone()), false, w, cx));
            pause(cx, 200).await;
            if stop("client") {
                return;
            }
            press(cx, "enter");
            let changes = |t: &Workspace| t.changes.smoke_state(&t.root).map(|c| c.0);
            let c = until(&this, cx, "the client as a change", |t, _, _| changes(t)).await;
            check(c == ["+src/api-client.ts"], "one new file", &c);
            let client = root.join("src").join("api-client.ts");
            check(!client.exists(), "nothing is written yet", ());
            press(cx, "enter");
            let ts = until(&this, cx, "the client is written", |_, _, _| std::fs::read_to_string(&client).ok()).await;
            check(ts.contains("export interface ItemCreate") && !ts.contains("/stock") && ts.contains(&base), "types and functions", ts.len());
            until(&this, cx, "the client is open", |t, _, cx| text(t, cx).contains("ItemCreate").then_some(())).await;
            dispatch(cx, Action::UpdateTsClient);
            until(&this, cx, "the same schema changes nothing", |t, _, _| (t.ts_client.is_none() && t.changes.smoke_state(&t.root).is_none()).then_some(())).await;
            shop.more.store(true, Ordering::SeqCst);
            let _ = this.update_in(cx, |t, w, cx| t.open_api(&base, w, cx));
            let old = until(&this, cx, "the page sees that the client is old", |t, _, cx| t.active_api(cx)?.read(cx).old_client.clone()).await;
            check(old == "src/api-client.ts", "the old client is named", &old);
            if stop("old") {
                return;
            }
            dispatch(cx, Action::UpdateTsClient);
            let c = until(&this, cx, "the update as a change", |t, _, _| changes(t)).await;
            check(c == ["src/api-client.ts"], "the file changes", &c);
            if stop("changes") {
                return;
            }
            press(cx, "enter");
            until(&this, cx, "the update in the open editor", |t, _, cx| text(t, cx).contains("/stock").then_some(())).await;
            let left = until(&this, cx, "the page is content again", |t, _, cx| Some(t.api_pages().iter().filter(|v| v.read(cx).old_client.is_some()).count()).filter(|n| *n == 0)).await;
            check(left == 0, "no client is old", left);

            // 4. A webhook receiver.
            dispatch(cx, Action::ReceiveWebhooks);
            let hook = until(&this, cx, "the receiver", |t, _, cx| match shown(t)? {
                Tool::Webhook(v) => (!v.read(cx).url.is_empty()).then_some(v),
                _ => None,
            })
            .await;
            let url = this.update(cx, |_, cx| hook.read(cx).url.clone()).unwrap_or_default();
            check(url.starts_with("http://127.0.0.1:"), "it listens on this computer only", &url);
            let sent = ask(cx, "POST", format!("{url}/pay?id=5"), &[("Content-Type", "application/json"), ("X-Signature", "abc"), ("Authorization", "Bearer hunter2")], "{\"сума\": 5}".as_bytes()).await;
            check(sent.as_ref().is_ok_and(|r| r.status == 200), "the sender gets an answer", sent.map(|r| r.status));
            let _ = this.update(cx, |_, cx| {
                hook.update(cx, |v, cx| {
                    v.reply.update(cx, |e, cx| e.replace_all_text("HTTP/1.1 503 Busy\nRetry-After: 9\n\nпізніше\n", cx));
                    v.to.update(cx, |e, cx| e.replace_all_text(&base, cx));
                    cx.notify();
                })
            });
            pause(cx, 100).await;
            let sent = ask(cx, "PUT", format!("{url}/bytes"), &[], &[0, 255, 10]).await;
            check(sent.as_ref().is_ok_and(|r| r.status == 503 && r.header("retry-after") == Some("9")), "the answer that was set", sent.map(|r| r.status));
            until(&this, cx, "both are listed", |_, _, cx| (hook.read(cx).hits.len() == 2).then_some(())).await;
            let _ = this.update(cx, |_, cx| hook.update(cx, |v, cx| v.select(0, cx)));
            let detail = this.update(cx, |_, cx| hook.read(cx).detail_text(cx)).ok().flatten().unwrap_or_default();
            check(detail.contains("POST /pay?id=5") && detail.contains("X-Signature: •••") && detail.contains("\"сума\": 5") && !detail.contains("hunter2"), "headers and body, no token", &detail);
            let _ = this.update(cx, |_, cx| hook.update(cx, |v, cx| v.repeat(cx)));
            let again = until(&this, cx, "repeated to the local server", |_, _, cx| hook.read(cx).repeated.clone()).await;
            check(again.as_ref().is_ok_and(|a| a.starts_with("200")), "the server answered", &again);
            let got = shop.got.lock().map(|g| g.last().cloned().unwrap_or_default()).unwrap_or_default();
            check(got.starts_with("POST /pay?id=5 ") && got.contains("abc") && got.contains("{\"сума\": 5}") && got.contains(&format!("127.0.0.1:{port}")), "with the same headers and body", &got);
            if stop("hook") {
                return;
            }
            for i in 0..2 {
                let _ = this.update(cx, |_, cx| {
                    hook.update(cx, |v, cx| {
                        v.select(i, cx);
                        if let Some(r) = v.chosen() {
                            cx.emit(crate::net_view::webhook::WebhookEvent::Keep(r));
                        }
                    })
                });
                pause(cx, 300).await;
            }
            let kept = until(&this, cx, "the requests in a file", |t, _, cx| Some(text(t, cx)).filter(|t| t.contains("POST ") && t.contains("PUT "))).await;
            check(kept.contains(&format!("POST {base}/pay?id=5")) && kept.contains("< ./webhook-") && http_client::parse(&kept).requests.len() == 2, "both as requests, the bytes in a file beside", &kept);
            check(!kept.contains("hunter2"), "no token in the file", &kept);

            // 5. A page that loads again. The browser is not opened: this is what it would ask for.
            let live = this.update(cx, |t, cx| run::tunnel::Site::of(&base).map(|s| t.live_page_of(s, cx))).ok().flatten();
            let Some(live) = live else { return check(false, "the live page", ()) };
            let url = this.update(cx, |_, cx| live.read(cx).url.clone()).unwrap_or_default();
            let got = ask(cx, "GET", format!("{url}/page"), &[], b"").await;
            let html = got.map(|r| String::from_utf8_lossy(&r.body).into_owned()).unwrap_or_else(|e| e);
            check(html.contains("Крамниця<script src=\"/__litebrisk/reload.js\""), "the page of the site with the script", &html);
            let events = url.trim_start_matches("http://").to_string();
            let heard = Arc::new(Mutex::new(String::new()));
            let to = heard.clone();
            std::thread::spawn(move || -> std::io::Result<()> {
                let mut s = TcpStream::connect(&events)?;
                write!(s, "GET /__litebrisk/events HTTP/1.1\r\nHost: {events}\r\n\r\n")?;
                let mut buf = [0; 1024];
                loop {
                    let n = s.read(&mut buf)?;
                    if n == 0 {
                        return Ok(());
                    }
                    if let Ok(mut t) = to.lock() {
                        t.push_str(&String::from_utf8_lossy(&buf[..n]));
                    }
                }
            });
            let heard_now = || heard.lock().map(|t| t.clone()).unwrap_or_default();
            until(&this, cx, "the browser waits", |_, _, _| heard_now().contains(": open").then_some(())).await;
            let _ = this.update(cx, |t, cx| t.live_pages_saved(&[root.join("app/main.py")], cx));
            pause(cx, 500).await;
            check(!heard_now().contains("data:"), "Python code does not load it again", heard_now());
            let _ = this.update(cx, |t, cx| t.live_pages_saved(&[root.join("templates/a.html"), root.join("static/a.css")], cx));
            until(&this, cx, "a saved template loads it again", |_, _, _| heard_now().contains("data:").then_some(())).await;
            check(heard_now().matches("data:").count() == 1, "once for two files", heard_now());
            if stop("live") {
                return;
            }

            // 6. What to mend before deployment.
            dispatch(cx, Action::CheckDeployment);
            let rows = |t: &Workspace, cx: &gpui::App| -> Vec<String> { t.report_lines(cx).iter().map(|l| format!("{} | {}", l.text, l.note)).collect() };
            let found = until(&this, cx, "the Deployment report", |t, _, cx| Some(rows(t, cx)).filter(|r| !t.report_running(Report::Deploy) && r.len() > 6)).await;
            let in_file = |f: &str| found.iter().any(|r| r.contains(f));
            check(in_file("app/main.py:7") && in_file("site1/settings.py:2") && in_file("Dockerfile:2"), "debug modes and a development server", &found);
            check(in_file("app/main.py:9") && in_file("site1/settings.py:4") && !in_file("hunter2"), "keys in the source, their values not shown", &found);
            check(in_file("restricted mode"), "Django is not asked in restricted mode", &found);
            if stop("deploy") {
                return;
            }

            // 7. Schemas, routes and tests for a model.
            let models = root.join("app").join("models.py");
            let _ = this.update_in(cx, |t, w, cx| {
                t.open_file(&models, w, cx);
                if let Some(e) = t.active_editor().cloned() {
                    e.update(cx, |e, cx| e.go_to_line(8, cx));
                    w.focus(&gpui::Focusable::focus_handle(e.read(cx), cx));
                }
                t.dispatch(Action::Generate, w, cx);
            });
            let offered = this.update(cx, |t, _| t.problems.intents.iter().any(|i| i.label.starts_with("Schemas, Routes"))).unwrap_or(false);
            check(offered, "Generate offers it in a model", ());
            press(cx, "escape");
            dispatch(cx, Action::CreateEntity);
            let c = until(&this, cx, "the files to make", |t, _, _| changes(t)).await;
            check(c.iter().any(|f| f == "app/main.py") && c.iter().any(|f| f == "+app/schemas.py") && c.iter().any(|f| f == "+tests/test_customers.py") && c.len() >= 4, "schemas, routes, tests", &c);
            if stop("entity") {
                return;
            }
            // A file that changes meanwhile stops all of it.
            let main = root.join("app").join("main.py");
            let before = std::fs::read_to_string(&main).unwrap_or_default();
            check(std::fs::write(&main, format!("{before}# more\r\n")).is_ok(), "main.py changed outside", ());
            press(cx, "enter");
            let e = until(&this, cx, "the refusal", |t, _, _| t.changes.smoke_state(&t.root)?.2).await;
            check(e.contains("nothing was written") && !root.join("app/schemas.py").exists(), "all or nothing", &e);
            check(std::fs::write(&main, &before).is_ok(), "main.py as it was", ());
            pause(cx, 300).await;
            press(cx, "enter");
            until(&this, cx, "the files are made", |t, _, _| (t.changes.offers_undo() && t.changes.smoke_state(&t.root).is_none()).then_some(())).await;
            let now = std::fs::read_to_string(&main).unwrap_or_default();
            check(now.contains("include_router") && now.contains("\r\n") && !now.replace("\r\n", "").contains('\n'), "the router is added, the line ends stay", &now);
            check(root.join("app/schemas.py").exists() && root.join("tests/test_customers.py").exists(), "the new files are there", ());
            if stop("balloon") {
                return;
            }
            let _ = this.update_in(cx, |t, w, cx| t.undo_changes(w, cx));
            until(&this, cx, "one Undo", |_, _, _| (!root.join("app/schemas.py").exists() && std::fs::read_to_string(&main).ok().as_ref() == Some(&before)).then_some(())).await;
            check(!root.join("tests/test_customers.py").exists(), "takes everything back", ());

            // 8. The menus that lead to the page.
            let menu = this
                .update(cx, |t, cx| {
                    t.api_sources_menu(point(px(200.), px(200.)), cx);
                    t.menu_labels()
                })
                .unwrap_or_default();
            check(menu.iter().any(|l| l == "docs/openapi схема.json") && menu.last().is_some_and(|l| l.starts_with("Other Address")), "where a schema can be taken from", &menu);
            press(cx, "escape");
            let _ = this.update(cx, |_, cx| {
                hook.update(cx, |v, cx| v.stop(cx));
                live.update(cx, |v, cx| v.stop(cx));
            });
            let left = until(&this, cx, "all stopped", |t, _, cx| Some(t.net.running(cx)).filter(|n| *n == 0)).await;
            check(left == 0, "nothing runs any more", left);
            eprintln!("smoke-webapi: OK");
            let _ = this.update(cx, |_, cx| cx.quit());
        })
        .detach();
    }
}
