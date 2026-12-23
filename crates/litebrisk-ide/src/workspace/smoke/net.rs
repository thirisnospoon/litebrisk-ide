//! `LITEBRISK_IDE_SMOKE_NET=1` (on an empty scratch folder, only 127.0.0.1 is contacted): what
//! the HTTP Client keeps running. A small server of its own answers `/openapi.json`, `/count`
//! (another number each time) and WebSocket at `/ws` (an echo). Then: requests from its schema
//! and from a schema file, a WebSocket session, comparing two answers, a mock route made of an
//! answer and served, a load check, and a link through a `cloudflared` that only pretends.
//! `=<stage>` stops with that stage on the screen: `openapi`, `ws`, `menu`, `diff`, `mock`,
//! `load-dialog`, `load`, `share`, `no-tunnel`, `link`.
//! Prints `smoke-net:` lines; exits 1 on a failure.

use crate::editor::run_marks::RunTarget;
use crate::net_view::ws::{Kind, Phase};
use crate::workspace::net_ui::Tool;
use crate::workspace::services_ui::Item;
use crate::workspace::{Tab, Workspace};
use gpui::{point, px, AsyncWindowContext, Context, WeakEntity, Window};
use http_client::{send, Cancel, Prepared};
use keymap::Action;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const SCHEMA: &str = r##"{"openapi": "3.1.0", "info": {"title": "Pets", "version": "1"}, "paths": {
  "/pets": {
    "get": {"summary": "List pets", "tags": ["pets"], "parameters": [{"name": "limit", "in": "query", "required": true, "schema": {"type": "integer", "example": 5}}]},
    "post": {"summary": "Add a pet", "tags": ["pets"], "requestBody": {"content": {"application/json": {"schema": {"$ref": "#/components/schemas/Pet"}}}}}
  },
  "/pets/{id}": {"get": {"summary": "One pet", "parameters": [{"name": "id", "in": "path", "required": true, "schema": {"type": "integer"}}]}}
}, "components": {"schemas": {"Pet": {"type": "object", "properties": {"name": {"type": "string"}, "friend": {"$ref": "#/components/schemas/Pet"}}}}}}"##;

fn check(ok: bool, what: &str, got: impl std::fmt::Debug) {
    if ok {
        eprintln!("smoke-net: ok {what}");
    } else {
        eprintln!("smoke-net: FAIL {what}: {got:?}");
        std::process::exit(1);
    }
}

fn serve() -> Option<u16> {
    let l = TcpListener::bind("127.0.0.1:0").ok()?;
    let port = l.local_addr().ok()?.port();
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            std::thread::spawn(move || {
                let _ = answer(s, &COUNT);
            });
        }
    });
    Some(port)
}

fn answer(mut s: TcpStream, count: &AtomicUsize) -> std::io::Result<()> {
    let mut r = BufReader::new(s.try_clone()?);
    let (mut head, mut line) = (String::new(), String::new());
    while r.read_line(&mut line)? > 2 {
        head.push_str(&line);
        line.clear();
    }
    if let Some(key) = head.lines().find_map(|l| l.split_once(": ").filter(|(k, _)| k.eq_ignore_ascii_case("sec-websocket-key"))) {
        let accept = http_client::ws::accept_key(key.1);
        write!(s, "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n")?;
        // Send each frame back without its mask; short messages only.
        loop {
            let mut h = [0; 6];
            r.read_exact(&mut h)?;
            let mut data = vec![0; usize::from(h[1] & 0x7f)];
            r.read_exact(&mut data)?;
            data.iter_mut().enumerate().for_each(|(i, b)| *b ^= h[2 + i % 4]);
            let kind = if h[0] & 0x0f == 9 { 0x8a } else { h[0] };
            s.write_all(&[kind, data.len() as u8])?;
            s.write_all(&data)?;
            if h[0] & 0x0f == 8 {
                return Ok(());
            }
        }
    }
    let body = if head.contains("/openapi.json") {
        SCHEMA.to_string()
    } else {
        std::thread::sleep(Duration::from_millis(5));
        format!("{{\"n\": {}, \"kind\": \"count\", \"tags\": [1, 2]}}", count.fetch_add(1, Ordering::Relaxed))
    };
    write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nSet-Cookie: session=hunter2\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
}

type This = WeakEntity<Workspace>;

async fn pause(cx: &AsyncWindowContext, ms: u64) {
    cx.background_executor().timer(Duration::from_millis(ms)).await;
}

/// Wait until `get` gives something, 15 s at most.
async fn until<T>(this: &This, cx: &mut AsyncWindowContext, get: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) -> Option<T>) -> Option<T> {
    for _ in 0..150 {
        if let Some(v) = this.update_in(cx, |t, w, cx| get(t, w, cx)).ok().flatten() {
            return Some(v);
        }
        pause(cx, 100).await;
    }
    None
}

/// The tool that is shown in Services.
fn shown(t: &Workspace) -> Option<Tool> {
    match t.services.selected {
        Some(Item::Tool(id)) => t.net.tool(id).cloned(),
        _ => None,
    }
}

fn text(t: &Workspace, cx: &gpui::App) -> String {
    t.active_editor().map(|e| e.read(cx).text_string()).unwrap_or_default()
}

fn marks(t: &Workspace, cx: &mut Context<Workspace>) -> Vec<(usize, RunTarget)> {
    let marks = t.active_editor().cloned().map(|e| e.update(cx, |e, _| e.run_marks())).unwrap_or_default();
    marks.into_iter().map(|m| (m.line, m.target)).collect()
}

fn go_to(t: &mut Workspace, line: usize, cx: &mut Context<Workspace>) {
    if let Some(e) = t.active_editor().cloned() {
        e.update(cx, |e, cx| e.go_to_line(line, cx));
    }
}

/// A `cloudflared` that says what the real one does and then waits.
fn fake_tunnel(dir: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    if cfg!(windows) {
        let text = "@echo off\r\necho INF ^|  https://smoke-test-only.trycloudflare.com  ^| 1>&2\r\nping -n 120 127.0.0.1 >nul\r\n";
        std::fs::write(dir.join("cloudflared.cmd"), text)?;
    } else {
        super::write_script(&dir.join("cloudflared"), "#!/bin/sh\necho 'INF |  https://smoke-test-only.trycloudflare.com  |' >&2\nexec sleep 120\n")?;
    }
    let old = std::env::var_os("PATH").unwrap_or_default();
    let path = std::env::join_paths(std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&old))).map_err(std::io::Error::other)?;
    std::env::set_var("PATH", path);
    Ok(())
}

impl Workspace {
    pub(in crate::workspace) fn net_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(port) = serve() else { return check(false, "a local server", "cannot bind 127.0.0.1") };
        let root = self.root.clone();
        // Beside the project: no program is taken from inside it.
        let fake = fake_tunnel(&root.with_file_name("fake-bin"));
        check(fake.is_ok(), "a pretended cloudflared", fake);
        let base = format!("http://127.0.0.1:{port}");
        let write = |name: &str, text: &str| check(std::fs::write(root.join(name), text).is_ok(), &format!("{name} written"), ());
        write("схема.yaml", "openapi: 3.0.3\ninfo: {title: Місто}\npaths:\n  /streets/{name}:\n    get:\n      parameters:\n        - {name: name, in: path, required: true, schema: {type: string}}\n");
        write("other.json", "{\"a\": 1}\n");
        write(
            "live.http",
            &format!("### Count\nGET {base}/count\n\n### Echo\nWEBSOCKET ws://127.0.0.1:{port}/ws\n\n{{\"hello\": \"світ\"}}\n=== wait-for-server\nsecond\n"),
        );
        let stage = std::env::var("LITEBRISK_IDE_SMOKE_NET").unwrap_or_default();
        cx.spawn_in(window, async move |this, cx| {
            let stop = |name: &str| stage == name;
            pause(cx, 400).await;

            // 1. OpenAPI: the icon in a schema, none in other JSON, the dialog, the requests.
            let _ = this.update_in(cx, |t, w, cx| t.open_file(&root.join("other.json"), w, cx));
            let none = this.update(cx, |t, cx| marks(t, cx)).unwrap_or_default();
            check(none.is_empty(), "no icon in other JSON", none);
            let _ = this.update_in(cx, |t, w, cx| t.open_file(&root.join("схема.yaml"), w, cx));
            let m = this.update(cx, |t, cx| marks(t, cx)).unwrap_or_default();
            check(m == [(0, RunTarget::Schema)], "an icon in the schema", m);
            let _ = this.update_in(cx, |t, w, cx| t.dispatch(Action::RequestsFromOpenApi, w, cx));
            let read = until(&this, cx, |t, _, _| Some(t.net_dialog_for_smoke()).filter(|d| d.contains("1/1") || d.contains("error"))).await;
            check(read.as_deref().is_some_and(|d| d.contains("Місто")), "the schema of the open file is read", read);
            let _ = this.update_in(cx, |t, w, cx| t.smoke_press("escape", w, cx));
            let _ = this.update_in(cx, |t, w, cx| {
                t.open_openapi(Some(base.clone()), w, cx);
                t.smoke_press("enter", w, cx);
            });
            let read = until(&this, cx, |t, _, _| Some(t.net_dialog_for_smoke()).filter(|d| d.contains("3/3") || d.contains("error"))).await;
            check(read.as_deref().is_some_and(|d| d.contains("Pets")), "the schema of the running server is found", read);
            if stop("openapi") {
                return;
            }
            // To the filter, then Enter adds what is chosen.
            let _ = this.update_in(cx, |t, w, cx| t.smoke_press("tab enter", w, cx));
            pause(cx, 300).await;
            let made = this.update(cx, |t, cx| text(t, cx)).unwrap_or_default();
            check(
                made.contains(&format!("@baseUrl = {base}")) && made.contains("GET {{baseUrl}}/pets?limit=") && made.contains("POST {{baseUrl}}/pets") && made.contains("\"name\""),
                "requests.http has the requests",
                &made,
            );
            check(http_client::parse(&made).requests.len() == 3, "three requests", &made);

            // 2. WebSocket: the messages of the file, one by hand, ping, close, connect again.
            let _ = this.update_in(cx, |t, w, cx| t.open_file(&root.join("live.http"), w, cx));
            let _ = this.update(cx, |t, cx| {
                go_to(t, 4, cx);
                t.http_run_current(cx);
            });
            let ws = until(&this, cx, |t, _, cx| match shown(t)? {
                Tool::Ws(v) => (v.read(cx).messages.iter().filter(|m| m.kind == Kind::Received).count() == 2).then_some(v),
                _ => None,
            })
            .await;
            let Some(ws) = ws else { return check(false, "the echo of both messages", ()) };
            check(true, "the messages of the file came back", ());
            let _ = this.update_in(cx, |t, w, cx| {
                let input = t.net_fields(cx).first().cloned();
                if let Some(e) = input {
                    w.focus(&gpui::Focusable::focus_handle(e.read(cx), cx));
                }
                t.smoke_type("by hand", w, cx);
                t.smoke_press("enter", w, cx);
            });
            let echoed = until(&this, cx, |_, _, cx| ws.read(cx).messages.iter().any(|m| m.kind == Kind::Received && m.text == "by hand").then_some(())).await;
            check(echoed.is_some(), "a message typed by hand", ());
            let _ = this.update(cx, |_, cx| {
                ws.update(cx, |v, cx| {
                    let i = v.messages.iter().position(|m| m.kind == Kind::Received).unwrap_or(0);
                    v.select_for_smoke(i, cx);
                })
            });
            let detail = this.update(cx, |_, cx| ws.read(cx).detail_text(cx)).ok().flatten();
            check(detail.as_deref() == Some("{\n  \"hello\": \"світ\"\n}"), "a message in full, its JSON formatted", detail);
            if stop("ws") {
                return;
            }
            let _ = this.update_in(cx, |t, w, cx| {
                w.focus(&t.services.focus.clone());
                t.smoke_press("delete", w, cx);
            });
            let closed = until(&this, cx, |_, _, cx| (ws.read(cx).phase == Phase::Ended).then_some(())).await;
            check(closed.is_some(), "Delete closes the connection", ());
            let _ = this.update(cx, |_, cx| ws.update(cx, |v, cx| v.reconnect_for_smoke(cx)));
            let again = until(&this, cx, |_, _, cx| (ws.read(cx).phase == Phase::Open).then_some(())).await;
            check(again.is_some(), "connect again", ());

            // 3. Answers over time.
            for n in 1..=2 {
                let _ = this.update(cx, |t, cx| {
                    go_to(t, 1, cx);
                    t.http_run_current(cx);
                });
                let done = until(&this, cx, |t, _, cx| (t.http.entries.len() == n && t.http.running(cx) == 0).then_some(())).await;
                check(done.is_some(), &format!("answer {n}"), ());
            }
            pause(cx, 300).await;
            let saved = std::fs::read_dir(crate::workspace::http_ui::history_dir(&root)).into_iter().flatten().flatten();
            let leaks = saved.filter(|f| std::fs::read_to_string(f.path()).is_ok_and(|t| t.contains("hunter2"))).count();
            check(leaks == 0, "no cookie in the saved answers", leaks);
            let menu = this
                .update(cx, |t, cx| {
                    let ed = t.active_editor().cloned()?;
                    let at = ed.read(cx).gutter_point(0)?;
                    t.open_gutter_menu(ed, point(at.x - px(60.), at.y + px(5.)), cx);
                    Some(t.menu_labels())
                })
                .ok()
                .flatten()
                .unwrap_or_default();
            check(menu.iter().any(|l| l == "Send Request") && menu.iter().any(|l| l.starts_with("Check under Load")), "the gutter menu of a request", &menu);
            if stop("menu") {
                return;
            }
            let _ = this.update_in(cx, |t, w, cx| {
                t.menu = None;
                t.dispatch(Action::CompareWithPreviousAnswer, w, cx);
            });
            let diff = until(&this, cx, |t, _, _| t.active.and_then(|i| t.tabs.get(i)).is_some_and(|t| matches!(t, Tab::Diff(_))).then_some(())).await;
            check(diff.is_some(), "two answers in the diff", this.update(cx, |t, _| t.status.clone()));
            if stop("diff") {
                return;
            }

            // 4. A mock of the answer, started from its icon.
            let _ = this.update_in(cx, |t, w, cx| t.dispatch(Action::CreateMockFromAnswer, w, cx));
            let made = until(&this, cx, |t, _, cx| Some(text(t, cx)).filter(|t| t.contains("HTTP/1.1 200"))).await.unwrap_or_default();
            check(made.contains("GET /count") && made.contains("\"kind\": \"count\"") && !made.contains("hunter2"), "a route in server.mock.http", &made);
            // Another port than the usual one: the owner's may be taken.
            let _ = this.update(cx, |t, cx| {
                if let Some(e) = t.active_editor().cloned() {
                    e.update(cx, |e, cx| e.replace_all_text(&made.replace("@port = 8090\n", ""), cx));
                }
            });
            let _ = this.update_in(cx, |t, w, cx| {
                let line = marks(t, cx).first().map(|m| m.0);
                if let (Some(ed), Some(line)) = (t.active_editor().cloned(), line) {
                    t.run_mark_menu(ed, line, point(px(200.), px(200.)), w, cx);
                }
            });
            let mock = until(&this, cx, |t, _, cx| match shown(t)? {
                Tool::Mock(v) => (!v.read(cx).url.is_empty()).then_some(v),
                _ => None,
            })
            .await;
            let Some(mock) = mock else { return check(false, "the mock server runs", this.update(cx, |t, _| t.status.clone())) };
            let url = this.update(cx, |_, cx| mock.read(cx).url.clone()).unwrap_or_default();
            let ask = |target: &str| Prepared {
                method: "GET".into(),
                url: format!("{url}{target}"),
                headers: Vec::new(),
                body: Vec::new(),
                follow_redirects: false,
                timeout: Duration::from_secs(5),
                connect_timeout: Duration::from_secs(5),
            };
            let (a, b) = (ask("/count"), ask("/nothing"));
            let got = cx.background_executor().spawn(async move { (send(&a, &Cancel::default()), send(&b, &Cancel::default())) }).await;
            let status = (got.0.as_ref().map(|r| r.status), got.1.as_ref().map(|r| r.status));
            check(status == (Ok(200), Ok(404)) && got.0.as_ref().is_ok_and(|r| r.body.starts_with(b"{")), "the mock answers", status);
            let hits = until(&this, cx, |_, _, cx| (mock.read(cx).hits.len() == 2).then_some(())).await;
            check(hits.is_some(), "its requests are listed", ());
            if stop("mock") {
                return;
            }
            let _ = this.update_in(cx, |t, w, cx| t.dispatch(Action::StartMockServer, w, cx));
            let ended = until(&this, cx, |t, _, cx| (t.net.running(cx) == 1).then_some(())).await;
            check(ended.is_some(), "Start or Stop Mock Server stops it", ());
            let _ = this.update_in(cx, |t, w, cx| {
                platform::trust::set_restricted(true);
                t.dispatch(Action::StartMockServer, w, cx);
            });
            pause(cx, 300).await;
            let running = this.update(cx, |t, cx| t.net.running(cx)).ok();
            platform::trust::set_restricted(false);
            check(running == Some(1), "no mock server while the project is not trusted", running);

            // 5. The load check.
            let _ = this.update_in(cx, |t, w, cx| {
                t.open_file(&root.join("live.http"), w, cx);
                go_to(t, 1, cx);
                t.dispatch(Action::CheckUnderLoad, w, cx);
            });
            let dialog = until(&this, cx, |t, _, _| Some(t.net_dialog_for_smoke()).filter(|d| d.starts_with("load"))).await;
            check(dialog.as_deref() == Some("load own=true"), "the load dialog", dialog);
            if stop("load-dialog") {
                return;
            }
            let _ = this.update_in(cx, |t, w, cx| {
                t.smoke_type("1500", w, cx);
                t.smoke_press("enter", w, cx);
            });
            let load = until(&this, cx, |t, _, cx| match shown(t)? {
                Tool::Load(v) => v.read(cx).over.then_some(v),
                _ => None,
            })
            .await;
            let Some(load) = load else { return check(false, "the check ends", ()) };
            let (total, done, failed) = this
                .update(cx, |_, cx| {
                    let v = load.read(cx);
                    (v.plan().total, v.summary.done, v.summary.failed)
                })
                .unwrap_or_default();
            check((total, done, failed) == (1500, 1500, 0), "1500 requests, none failed", (total, done, failed));
            if stop("load") {
                return;
            }

            // 6. The link. ssh may be there too; only the pretended program is started.
            let _ = this.update(cx, |t, cx| t.address_menu(format!("{base}/docs"), 0, point(px(300.), px(300.)), cx));
            let menu = this.update(cx, |t, _| t.menu_labels()).unwrap_or_default();
            check(menu.last().is_some_and(|l| l == "Show Site by a Link…"), "the menu of an address", &menu);
            let _ = this.update_in(cx, |t, w, cx| t.smoke_press("up enter", w, cx));
            let dialog = until(&this, cx, |t, _, _| Some(t.net_dialog_for_smoke()).filter(|d| d.starts_with("share"))).await;
            check(dialog.as_deref().is_some_and(|d| d.starts_with("share [\"cloudflared\"")), "the tunnel programs are found", &dialog);
            if stop("share") {
                return;
            }
            let closed = this.update_in(cx, |t, w, cx| {
                t.smoke_press("escape", w, cx);
                let Some(site) = run::tunnel::Site::of(&base) else { return Vec::new() };
                let closed = t.net_dialog_for_smoke();
                t.show_share_dialog(site, None, Vec::new(), w, cx);
                t.smoke_press("enter down", w, cx);
                vec![closed, t.net_dialog_for_smoke()]
            });
            let closed = closed.unwrap_or_default();
            check(closed.len() == 2 && closed[0] == "none" && closed[1].starts_with("share []"), "Escape closes the dialog, without programs it only explains", closed);
            if stop("no-tunnel") {
                return;
            }
            // Tab 0 is no run: the link would end at once, so it is opened without one.
            let _ = this.update_in(cx, |t, w, cx| {
                t.smoke_press("escape", w, cx);
                let Some((program, exe)) = run::tunnel::installed().into_iter().next() else { return };
                let Some(site) = run::tunnel::Site::of(&base) else { return };
                check(exe.starts_with(root.with_file_name("fake-bin")), "the pretended cloudflared is first", &exe);
                t.share_start(program, exe, site, Default::default(), None, cx);
            });
            let link = until(&this, cx, |t, _, cx| match shown(t)? {
                Tool::Tunnel(v) => v.read(cx).address.is_some().then_some(v),
                _ => None,
            })
            .await;
            let Some(link) = link else { return check(false, "the link opens", ()) };
            let address = this.update(cx, |_, cx| link.read(cx).address.clone()).ok().flatten();
            check(address.as_deref() == Some("https://smoke-test-only.trycloudflare.com"), "the address of the link", address);
            if stop("link") {
                return;
            }
            let _ = this.update_in(cx, |t, w, cx| {
                w.focus(&t.services.focus.clone());
                t.smoke_press("delete", w, cx);
            });
            pause(cx, 500).await;
            let end = this.update(cx, |t, cx| (t.net.running(cx), link.read(cx).error.clone())).ok();
            check(end == Some((1, None)), "Delete closes the link, the WebSocket stays", end);
            eprintln!("smoke-net: OK");
            let _ = this.update(cx, |_, cx| cx.quit());
        })
        .detach();
    }
}
