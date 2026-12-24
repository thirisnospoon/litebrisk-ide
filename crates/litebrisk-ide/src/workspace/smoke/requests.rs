//! `LITEBRISK_IDE_SMOKE_REQUESTS=1` (empty folder; needs a Python, only 127.0.0.1 is
//! contacted): the requests of a server that runs here. The site runs on a small stand-in for
//! Django, so no package is needed. Its requests in Services, the way to the handler, refused
//! input, the queries after a line and their N+1 mark, asking before a POST is sent again,
//! sending as a user from the list and from an `.http` file, a repeat under the debugger,
//! the switch in Settings, and a server that is not in its debug mode.
//! `=list`, `sql`, `refused`, `confirm`, `users`, `debug` stop there, for screenshots.
//! Prints `smoke-requests:` lines; exits 1 on a failure.

use crate::net_view::requests::{RequestsEvent, RequestsView};
use crate::workspace::services_ui::Item;
use crate::workspace::{PopupKind, Workspace};
use gpui::{AsyncWindowContext, Context, Entity, WeakEntity, Window};
use http_client::{Cancel, Prepared};
use keymap::Action;
use run::{RunConfig, RunKind};
use std::path::Path;
use std::time::Duration;

const PACKAGES: &str = include_str!("../../../../run/src/requests/django_standin.txt");
const SITE: &str = include_str!("../../../../run/src/requests/standin_site.txt");
const NAME: &str = "Сайт 1";

fn check(ok: bool, what: &str, got: impl std::fmt::Debug) {
    if ok {
        eprintln!("smoke-requests: ok {what}");
    } else {
        eprintln!("smoke-requests: FAIL {what}: {got:?}");
        std::process::exit(1);
    }
}

fn unpack(text: &str, to: &Path) -> std::io::Result<()> {
    for part in text.split("\n=== ").skip(1) {
        let (name, body) = part.split_once('\n').unwrap_or((part, ""));
        let file = to.join(name.trim());
        std::fs::create_dir_all(file.parent().unwrap_or(to))?;
        std::fs::write(file, body)?;
    }
    Ok(())
}

type This = WeakEntity<Workspace>;

async fn pause(cx: &AsyncWindowContext, ms: u64) {
    cx.background_executor().timer(Duration::from_millis(ms)).await;
}

/// Wait until `get` gives something, 60 s at most.
async fn until<T>(this: &This, cx: &mut AsyncWindowContext, get: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) -> Option<T>) -> Option<T> {
    for _ in 0..600 {
        if let Some(v) = this.update_in(cx, |t, w, cx| get(t, w, cx)).ok().flatten() {
            return Some(v);
        }
        pause(cx, 100).await;
    }
    None
}

fn view(t: &Workspace) -> Option<(u64, Entity<RequestsView>)> {
    t.net.requests().next().map(|(id, v)| (id, v.clone()))
}

/// How many requests the list has.
fn count(t: &Workspace, cx: &gpui::App) -> usize {
    view(t).map_or(0, |(_, v)| v.read(cx).log.len())
}

/// The newest request, its number and the text of the record.
fn newest(t: &Workspace, cx: &gpui::App) -> Option<(u64, run::requests::Seen)> {
    let (_, v) = view(t)?;
    let log = &v.read(cx).log;
    log.at(log.len().checked_sub(1)?).map(|(id, s)| (id, s.clone()))
}

fn line_text(t: &Workspace, line: usize, cx: &gpui::App) -> Option<Vec<String>> {
    t.active_editor()?.read(cx).line_ends_for_smoke(line)
}

/// A request of a browser: nothing of the IDE is in it.
async fn send(cx: &AsyncWindowContext, port: u16, method: &str, path: &str, body: &str) -> Option<(u16, String)> {
    let p = Prepared {
        method: method.into(),
        url: format!("http://127.0.0.1:{port}{path}"),
        headers: vec![("Cookie".into(), "sessionid=hunter2".into()), ("X-CSRFToken".into(), "1".into())],
        body: body.as_bytes().to_vec(),
        follow_redirects: false,
        timeout: Duration::from_secs(30),
        connect_timeout: Duration::from_secs(5),
    };
    let answer = cx.background_executor().spawn(async move { http_client::send(&p, &Cancel::default()).ok() }).await?;
    Some((answer.status, String::from_utf8_lossy(&answer.body).into_owned()))
}

impl Workspace {
    pub(in crate::workspace) fn requests_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let packages = root.with_file_name("packages");
        let made = unpack(SITE, &root.join("сайт 1")).and_then(|_| unpack(PACKAGES, &packages));
        check(made.is_ok(), "a site on the stand-in", made);
        let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map_or(0, |a| a.port());
        check(port > 0, "a free port", port);
        let mut cfg = RunConfig { name: NAME.into(), kind: RunKind::Django, target: "сайт 1/manage.py".into(), parameters: port.to_string(), ..Default::default() };
        cfg.env.insert("PYTHONPATH".into(), packages.display().to_string());
        let stage = std::env::var("LITEBRISK_IDE_SMOKE_REQUESTS").unwrap_or_default();
        let shop = root.join("сайт 1").join("shop");
        cx.spawn_in(window, async move |this, cx| {
            let stop = |name: &str| stage == name;
            let python = until(&this, cx, |t, _, cx| t.interpreter(cx)).await;
            check(python.is_some(), "a Python", ());
            let start = |cx: &mut AsyncWindowContext, cfg: RunConfig| drop(this.update_in(cx, |t, w, cx| t.run_config(cfg, w, cx)));
            let ready = async |cx: &mut AsyncWindowContext| {
                for _ in 0..300 {
                    if send(cx, port, "GET", "/nothing", "").await.is_some() {
                        return true;
                    }
                    pause(cx, 100).await;
                }
                false
            };

            // 1. The list.
            start(cx, cfg.clone());
            check(ready(cx).await, "the server answers", ());
            let row = until(&this, cx, |t, _, cx| view(t).filter(|_| count(t, cx) >= 1)).await;
            let Some((row, v)) = row else { return check(false, "a row of the server's requests", ()) };
            let _ = this.update_in(cx, |t, w, cx| t.dispatch(Action::ShowServerRequests, w, cx));
            check(this.update(cx, |t, _| t.requests_shown()).unwrap_or(false), "Requests of the Server shows them", ());
            let icon = this.update(cx, |t, cx| t.runs.panel.as_ref().is_some_and(|p| p.read(cx).requests_of.contains(NAME))).unwrap_or(false);
            check(icon, "the Run window has the button", ());

            let books = send(cx, port, "GET", "/books?token=hunter2&page=2", "").await;
            check(books.as_ref().is_some_and(|b| b.0 == 200 && b.1.contains("Author 7")), "the site is as without the IDE", &books);
            let first = until(&this, cx, |t, _, cx| newest(t, cx).filter(|(_, s)| s.path.starts_with("/books"))).await;
            let Some((books, seen)) = first else { return check(false, "/books is listed", ()) };
            check(seen.queries() == 8 && seen.steps.len() == 4, "its queries and middleware", (&seen.sql, &seen.steps));

            // 2. A click opens the handler.
            let _ = v.update(cx, |v, cx| {
                v.select(books, cx);
                v.open_handler(books, cx);
            });
            let at = until(&this, cx, |t, _, cx| {
                let e = t.active_editor()?.read(cx);
                e.path.as_ref()?.ends_with("views.py").then(|| e.caret_line_col().0).filter(|l| *l == 6)
            })
            .await;
            check(at.is_some(), "the handler is open at its line", at);
            if stop("list") {
                return;
            }

            // 3. The queries after their lines.
            let _ = this.update_in(cx, |t, w, cx| t.open_file(&shop.join("models.py"), w, cx));
            let hint = until(&this, cx, |t, _, cx| line_text(t, 14, cx).filter(|h| !h.is_empty())).await;
            check(hint.as_ref().is_some_and(|h| matches!(&h[..], [one] if one.contains('7'))), "one text with the queries of the line, repeated", &hint);
            if stop("sql") {
                return;
            }
            let _ = this.update(cx, |t, cx| {
                if let Some(e) = t.active_editor().cloned() {
                    e.update(cx, |e, cx| {
                        e.go_to_line(0, cx);
                        e.type_for_smoke("\n", cx);
                    });
                }
            });
            let moved = until(&this, cx, |t, _, cx| line_text(t, 15, cx).filter(|h| !h.is_empty())).await;
            check(moved.is_some(), "the text goes with its line", moved);
            let _ = this.update_in(cx, |t, _, cx| t.save_all(cx));
            // The server does not run this text.
            let _ = send(cx, port, "GET", "/books", "").await;
            let gone = until(&this, cx, |t, _, cx| line_text(t, 15, cx).filter(|h| h.is_empty() && count(t, cx) >= 3)).await;
            check(gone.is_some(), "no queries in a file that has changed since", ());

            // 4. Refused input, and no secret on the screen.
            let bad = send(cx, port, "POST", "/add", "title=toolong&pages=x&password=hunter2").await;
            check(bad.as_ref().is_some_and(|b| b.0 == 400), "a form with errors", &bad);
            let refused = until(&this, cx, |t, _, cx| newest(t, cx).filter(|(_, s)| s.path == "/add")).await;
            let Some((add, seen)) = refused else { return check(false, "/add is listed", ()) };
            check(seen.problems.len() == 3, "three refused values", &seen.problems);
            let shown = seen.problems.iter().filter_map(run::requests::shown::got).collect::<Vec<_>>().join(" ");
            check(shown.contains("toolong") && !shown.contains("hunter2"), "a password is masked", &shown);
            let _ = this.update(cx, |t, cx| t.show_request(row, add, cx));
            if stop("refused") {
                return;
            }

            // 5. A request that changes data asks first.
            let before = this.update(cx, |t, cx| count(t, cx)).unwrap_or(0);
            let _ = v.update(cx, |_, cx| cx.emit(RequestsEvent::Repeat(add, false)));
            let asked = until(&this, cx, |t, _, _| t.popup.as_ref().filter(|p| p.kind == PopupKind::Confirm).map(|p| (p.selected, p.items.len()))).await;
            check(asked == Some((1, 2)), "a POST asks, with Cancel chosen", asked);
            if stop("confirm") {
                return;
            }
            let _ = this.update_in(cx, |t, w, cx| t.smoke_press("enter", w, cx));
            pause(cx, 700).await;
            let after = this.update(cx, |t, cx| count(t, cx)).unwrap_or(0);
            check(after == before, "Cancel sends nothing", (before, after));
            let _ = v.update(cx, |_, cx| cx.emit(RequestsEvent::Repeat(add, false)));
            let _ = until(&this, cx, |t, _, _| t.popup.is_some().then_some(())).await;
            let _ = this.update_in(cx, |t, w, cx| t.smoke_press("up enter", w, cx));
            let again = until(&this, cx, |t, _, cx| newest(t, cx).filter(|_| count(t, cx) == before + 1)).await;
            check(again.as_ref().is_some_and(|(_, s)| s.path == "/add" && s.status == Some(400) && s.body == seen.body), "confirmed: the same request came", again.map(|a| a.1.path));

            // 6. As a user.
            let _ = v.update(cx, |_, cx| cx.emit(RequestsEvent::ChooseUser));
            let users = until(&this, cx, |t, _, _| {
                t.popup.as_ref().filter(|p| p.kind == PopupKind::RequestUser(row)).map(|p| p.items.iter().map(|i| i.label.clone()).collect::<Vec<_>>())
            })
            .await;
            check(users.as_ref().is_some_and(|u| u.contains(&"admin".into()) && u.contains(&"олена".into())), "the users of the site", &users);
            if stop("users") {
                return;
            }
            let _ = this.update_in(cx, |t, w, cx| {
                if let Some(p) = &mut t.popup {
                    p.query = "оле".into();
                }
                t.refresh_popup_in(cx);
                t.smoke_press("enter", w, cx);
            });
            let user = until(&this, cx, |t, _, cx| view(t)?.1.read(cx).user.clone()).await;
            check(user.as_ref().is_some_and(|u| u.name == "олена"), "a user is chosen by a part of the name", &user);
            let _ = std::fs::write(root.join("me.http"), format!("### Who\nGET http://localhost:{port}/me\n"));
            let _ = this.update_in(cx, |t, w, cx| t.open_file(&root.join("me.http"), w, cx));
            let _ = this.update(cx, |t, cx| {
                if let Some(e) = t.active_editor().cloned() {
                    e.update(cx, |e, cx| e.go_to_line(1, cx));
                }
                t.http_run_current(cx);
            });
            let answer = until(&this, cx, |t, _, cx| match t.services.selected {
                Some(Item::Http(id)) => t.http.view(id)?.read(cx).saved.clone().filter(|s| s.status.is_some() || s.error.is_some()),
                _ => None,
            })
            .await;
            let who = answer.as_ref().map(|a| String::from_utf8_lossy(&a.body).into_owned());
            check(who.as_deref() == Some("олена"), "an .http request is sent as the user", (&who, answer.as_ref().and_then(|a| a.error.clone())));
            let ticket = answer.is_some_and(|a| a.request_headers.iter().any(|h| h.0.eq_ignore_ascii_case(run::requests::SIGN_IN_HEADER)));
            check(!ticket, "the ticket is not kept with the answer", ());
            let me = until(&this, cx, |t, _, cx| newest(t, cx).filter(|(_, s)| s.path == "/me")).await;
            check(me.is_some_and(|(_, s)| s.signed_in), "the list says who it was sent as", ());
            let stranger = send(cx, port, "GET", "/me", "").await;
            check(stranger.is_some_and(|s| s.1 == "nobody"), "others are not signed in", ());

            // 7. Under the debugger, at the first line of the handler.
            let _ = v.update(cx, |_, cx| cx.emit(RequestsEvent::Repeat(books, true)));
            let stopped = until(&this, cx, |t, _, cx| {
                let d = t.debug.read(cx);
                d.paused_thread()?;
                let f = d.frames.get(d.frame)?;
                Some((f.path.clone()?, f.line))
            })
            .await;
            check(stopped.as_ref().is_some_and(|(p, l)| p.ends_with("views.py") && *l == 7), "the debugger stops in the handler", &stopped);
            if stop("debug") {
                return;
            }
            let _ = this.update_in(cx, |t, w, cx| t.dispatch(Action::Resume, w, cx));
            let done = until(&this, cx, |t, _, cx| newest(t, cx).filter(|(id, s)| *id > books && s.path.starts_with("/books?") && s.status == Some(200))).await;
            check(done.is_some(), "it is answered after Resume", ());
            let _ = this.update_in(cx, |t, w, cx| t.dispatch(Action::Stop, w, cx));
            check(until(&this, cx, |t, _, cx| (!t.any_debug_live(cx)).then_some(())).await.is_some(), "the debugger ends", ());

            // 8. A server that is not in its debug mode signs nobody in.
            let mut live = cfg.clone();
            live.env.insert("SHOP_DEBUG".into(), "0".into());
            start(cx, live);
            check(ready(cx).await, "the server runs again", ());
            // It may answer on its port a moment before it is known here.
            let known = until(&this, cx, |_, _, cx| v.read(cx).watch.as_ref().filter(|w| w.is_live()).map(|_| ())).await;
            check(known.is_some(), "the window knows it", ());
            let _ = this.update(cx, |t, _| t.toast = None);
            let _ = v.update(cx, |_, cx| cx.emit(RequestsEvent::ChooseUser));
            let said = until(&this, cx, |t, _, _| t.toast.clone()).await;
            check(said.as_ref().is_some_and(|s| s.1 && s.0.contains("DEBUG")), "it says why nobody can be signed in", &said);

            // 9. Switched off.
            let _ = this.update(cx, |t, cx| {
                if let Some(p) = t.runs.panel.clone() {
                    p.update(cx, |p, _| p.stop_named(NAME));
                }
            });
            check(until(&this, cx, |t, _, cx| (!crate::net_view::NetTool::running(view(t)?.1.read(cx))).then_some(())).await.is_some(), "the server is gone", ());
            let mut s = settings::current();
            s.server_requests = false;
            settings::apply(&s);
            let before = this.update(cx, |t, cx| count(t, cx)).unwrap_or(0);
            start(cx, cfg.clone());
            check(ready(cx).await, "the server runs with the list switched off", ());
            pause(cx, 500).await;
            let after = this.update(cx, |t, cx| count(t, cx)).unwrap_or(0);
            check(after == before, "nothing is listed", (before, after));
            eprintln!("smoke-requests: done");
            let _ = this.update_in(cx, |t, _, cx| {
                if let Some(p) = t.runs.panel.clone() {
                    p.update(cx, |p, _| p.stop_named(NAME));
                }
                cx.quit();
            });
        })
        .detach();
    }
}
