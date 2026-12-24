//! The requests of the servers started here (`run::requests`): each server has a row under the
//! runs in Services (`net_view/requests.rs`). From there a request is sent again, also with
//! the program under the debugger, and the IDE's requests are sent as a user of the site. The
//! editor shows what each line sent to the database.

use super::menu_ui::Entry as MenuEntry;
use super::net_ui::Tool;
use super::run_marks_ui::norm;
use super::{Popup, PopupItem, PopupKind, Target, Workspace};
use crate::editor::sql_hints::SqlHint;
use crate::editor::Editor;
use crate::net_view::requests::{RequestsEvent, RequestsView};
use gpui::prelude::*;
use gpui::{Context, Entity, Window};
use http_client::{Cancel, Prepared};
use i18n::{tr, trf};
use run::requests::{self, place, Listener, Refusal, Seen, User, Users, Watch, SIGN_IN_HEADER};
use run::RunConfig;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A server with its Before launch steps may take a while to start.
const START: Duration = Duration::from_secs(120);
const LOOK: Duration = Duration::from_millis(200);
const ANSWER: Duration = Duration::from_secs(60);
/// The user walks through the handler meanwhile.
const DEBUGGED_ANSWER: Duration = Duration::from_secs(4 * 3600);

/// The user of a server that requests are sent as.
#[derive(Clone)]
pub struct SignIn {
    watch: Arc<Watch>,
    user: User,
}

impl SignIn {
    /// Adds the ticket when the request goes to this server. Waits for the server.
    pub fn apply(&self, p: &mut Prepared) -> Result<bool, String> {
        match self.watch.sign_in(&self.user.id, &p.method, &p.url) {
            None => Ok(false),
            Some(Ok(ticket)) => {
                p.headers.push((SIGN_IN_HEADER.into(), ticket));
                // The ticket is for this address only.
                p.follow_redirects = false;
                Ok(true)
            }
            Some(Err(why)) => Err(cannot_sign_in(&self.user.name, &why)),
        }
    }
}

fn cannot_sign_in(name: &str, why: &Refusal) -> String {
    trf("Cannot sign in as {name}: {why}", &[("name", name), ("why", &why.text())])
}

fn listens(port: u16) -> bool {
    [std::net::IpAddr::from([127, 0, 0, 1]), std::net::Ipv6Addr::LOCALHOST.into()]
        .iter()
        .any(|a| TcpStream::connect_timeout(&(*a, port).into(), Duration::from_millis(300)).is_ok())
}

/// The first line that runs in the handler, in its file as it is now.
fn first_line(root: &Path, handler: &requests::Place) -> Option<(PathBuf, usize)> {
    let path = PathBuf::from(&handler.file);
    let text = super::run_notes_ui::project_source(root, &path)?;
    let line = place::find(&text, &handler.name, handler.line)?.first?;
    // The breakpoints of the editor are kept by the path as the project has it.
    let own = path.strip_prefix(root).map(|p| root.join(p)).unwrap_or(path);
    Some((own, line))
}

impl Workspace {
    fn requests_views(&self) -> impl Iterator<Item = (u64, &Entity<RequestsView>)> {
        self.net.requests()
    }

    fn requests_view(&self, row: u64) -> Option<Entity<RequestsView>> {
        self.requests_views().find(|(id, _)| *id == row).map(|(_, v)| v.clone())
    }

    /// A run or debug session of `cfg` starts with `cmd`: a server tells its requests.
    pub(super) fn requests_for(&mut self, cfg: &RunConfig, cmd: &mut run::Command, window: &Window, cx: &mut Context<Self>) {
        self.net.window = Some(window.window_handle());
        let read = |p: &Path| std::fs::metadata(p).ok().filter(|m| m.len() <= 1 << 20).and_then(|_| std::fs::read_to_string(p).ok());
        if !settings::current().server_requests || run::ssh::is_remote(cmd) || !requests::is_server(cfg, &self.root, &read) {
            return requests::detach(cmd);
        }
        if let Err(e) = self.attach_requests(cfg, cmd, cx) {
            // The server runs without it.
            requests::detach(cmd);
            eprintln!("litebrisk: the server cannot show its requests: {e}");
        }
    }

    fn attach_requests(&mut self, cfg: &RunConfig, cmd: &mut run::Command, cx: &mut Context<Self>) -> std::io::Result<()> {
        let listener = match self.requests.take() {
            Some(l) => l,
            None => Listener::start()?,
        };
        let listener = self.requests.insert(listener);
        let same = |v: &RequestsView| v.cfg.name == cfg.name && !(cfg.allow_multiple && crate::net_view::NetTool::running(v));
        let old = self.net.requests().map(|(_, v)| v).find(|v| same(v.read(cx))).cloned();
        let view = old.clone().unwrap_or_else(|| {
            let (cfg, root) = (cfg.clone(), self.root.clone());
            cx.new(|cx| RequestsView::new(cfg, root, cx))
        });
        let watch = view.update(cx, |v, cx| v.watch_run(cfg.clone(), listener, cx))?;
        requests::attach(cmd, &self.root, &watch)?;
        if old.is_none() {
            let events = cx.subscribe(&view, |this: &mut Self, view, e: &RequestsEvent, cx| this.requests_event(view, e, cx));
            self.net_row(view.clone(), Tool::Requests(view), Some(events), cx);
        }
        Ok(())
    }

    fn requests_event(&mut self, view: Entity<RequestsView>, e: &RequestsEvent, cx: &mut Context<Self>) {
        let Some(row) = self.requests_views().find(|(_, v)| **v == view).map(|(id, _)| id) else { return };
        match e {
            RequestsEvent::Connected => {
                let name = view.read(cx).cfg.name.clone();
                if let Some(p) = &self.runs.panel {
                    p.update(cx, |p, cx| {
                        p.requests_of.insert(name);
                        cx.notify();
                    });
                }
            }
            RequestsEvent::Changed => {
                for ed in self.editors().cloned().collect::<Vec<_>>() {
                    self.push_sql_hints(&ed, cx);
                }
            }
            RequestsEvent::Repeat(id, debug) => self.repeat_request(row, *id, *debug, cx),
            RequestsEvent::ChooseUser => self.choose_request_user(row, String::new(), cx),
            RequestsEvent::Menu(id, at) => {
                let entry = |label: &'static str, debug: bool| {
                    let id = *id;
                    MenuEntry::Item { label: tr(label).into(), shortcut: String::new(), enabled: true, run: Rc::new(move |this: &mut Self, _, cx| this.repeat_request(row, id, debug, cx)) }
                };
                self.open_menu(*at, vec![entry(i18n::mark("Repeat"), false), entry(i18n::mark("Repeat Under Debugger"), true)], cx);
            }
        }
    }

    /// The Requests row of a run configuration, else the newest one.
    pub(super) fn show_requests(&mut self, name: Option<&str>, cx: &mut Context<Self>) {
        let row = self.requests_views().find(|(_, v)| {
            let v = v.read(cx);
            v.is_server() && name.is_none_or(|n| v.cfg.name == n)
        });
        match row.map(|(id, _)| id) {
            Some(id) => self.net_show(id, cx),
            None => self.show_toast(tr("Start a FastAPI, Django or Flask server first: its requests are listed in Services").into(), false, cx),
        }
    }

    /// A click on the queries of a line.
    pub(super) fn show_request(&mut self, row: u64, id: u64, cx: &mut Context<Self>) {
        if let Some(view) = self.requests_view(row) {
            view.update(cx, |v, cx| v.select(id, cx));
            self.net_show(row, cx);
        }
    }

    /// What the lines of the editor's file sent to the database, unless the file has changed
    /// since the server read it.
    pub(super) fn push_sql_hints(&self, ed: &Entity<Editor>, cx: &mut Context<Self>) {
        let hints = self.sql_hints_of(ed, cx).unwrap_or_default();
        ed.update(cx, |e, cx| e.set_sql_hints(&hints, cx));
    }

    fn sql_hints_of(&self, ed: &Entity<Editor>, cx: &gpui::App) -> Option<Vec<SqlHint>> {
        let e = ed.read(cx);
        let path = e.path.as_ref().filter(|_| e.is_python() && !e.buffer.is_dirty())?;
        let of = norm(path);
        self.requests_views().find_map(|(row, v)| {
            let v = v.read(cx);
            let (_, lines) = v.log.sql_files().find(|(f, _)| norm(f) == of)?;
            let changed = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
            let hint = |(line, (sql, id)): (&usize, &(requests::LineSql, u64))| SqlHint { line: *line, sql: *sql, at: (row, *id) };
            (changed <= v.loaded?).then(|| lines.iter().map(hint).collect())
        })
    }

    // --- Sending again --------------------------------------------------------------------

    /// Asks first when the request changes data.
    fn repeat_request(&mut self, row: u64, id: u64, debug: bool, cx: &mut Context<Self>) {
        let Some(view) = self.requests_view(row) else { return };
        let v = view.read(cx);
        let Some(seen) = v.log.get(id) else { return };
        let what = format!("{} {}", seen.method, requests::shown::path(seen));
        let refusal = if !seen.whole {
            Some(tr("The body of this request was not kept whole, so it cannot be sent again"))
        } else if seen.url().is_none() {
            Some(tr("The address of the server is not known, so the request cannot be sent again"))
        } else if debug && seen.handler.is_none() {
            Some(tr("This request did not get to a handler: there is no line to stop at"))
        } else if !debug && !crate::net_view::NetTool::running(v) {
            Some(tr("The server is not running"))
        } else {
            None
        };
        if let Some(why) = refusal {
            return self.show_toast(why.into(), true, cx);
        }
        let target = Target::RepeatRequest { row, id, debug };
        if !seen.changes_data() {
            return self.repeat_confirmed(row, id, debug, cx);
        }
        let items = vec![
            PopupItem {
                label: trf("Send {request} again", &[("request", &what)]),
                detail: tr("it may change data: what it did the first time is done once more").into(),
                hint: String::new(),
                target,
            },
            PopupItem { label: tr("Cancel").into(), detail: String::new(), hint: "Esc".into(), target: Target::Cancel },
        ];
        self.popup = Some(Popup { kind: PopupKind::Confirm, query: String::new(), selected: 1, items });
        cx.notify();
    }

    pub(super) fn repeat_confirmed(&mut self, row: u64, id: u64, debug: bool, cx: &mut Context<Self>) {
        let Some(view) = self.requests_view(row) else { return };
        let Some(seen) = view.read(cx).log.get(id).cloned() else { return };
        if !debug {
            return self.send_again(&view, seen, ANSWER, cx).detach();
        }
        let (this, window) = (cx.entity(), self.net.window);
        // Starting the debugger needs the window, which is busy with the click.
        cx.defer(move |cx| {
            if let Some(w) = window {
                let _ = w.update(cx, |_, window, cx| this.update(cx, |t, cx| t.repeat_under_debugger(view, seen, window, cx)));
            }
        });
    }

    /// Sends it; the task ends with the answer.
    fn send_again(&mut self, view: &Entity<RequestsView>, seen: Seen, timeout: Duration, cx: &mut Context<Self>) -> gpui::Task<()> {
        let Some(url) = seen.url() else { return gpui::Task::ready(()) };
        let what = format!("{} {}", seen.method, requests::shown::path(&seen));
        let sign_in = self.sign_in_of(view, cx);
        let mut p = Prepared {
            method: seen.method.clone(),
            url,
            headers: seen.headers_again(),
            body: seen.body,
            follow_redirects: false,
            timeout,
            connect_timeout: Duration::from_secs(5),
        };
        self.status = trf("Sending {request}…", &[("request", &what)]);
        cx.notify();
        let sent = cx.background_executor().spawn(async move {
            if let Some(s) = sign_in {
                s.apply(&mut p)?;
            }
            http_client::send(&p, &Cancel::default())
        });
        cx.spawn(async move |this, cx| {
            let answer = sent.await;
            let _ = this.update(cx, |this, cx| {
                match answer {
                    Ok(a) => this.status = format!("{what}: {} {}", a.status, a.reason),
                    Err(e) => this.show_toast(format!("{what}: {e}"), true, cx),
                }
                cx.notify();
            });
        })
    }

    fn repeat_under_debugger(&mut self, view: Entity<RequestsView>, seen: Seen, window: &mut Window, cx: &mut Context<Self>) {
        if !self.require_trust(cx) {
            return;
        }
        let (Some(handler), Some(port)) = (seen.handler.clone(), seen.port()) else { return };
        let cfg = view.read(cx).cfg.clone();
        // As it is now, when it is still there.
        let cfg = requests::without_reloader(self.runs.file.get(&cfg.name).unwrap_or(&cfg));
        let ready = self.debugged_without_reloader(&cfg, cx);
        if ready.as_ref().is_some_and(|d| d.read(cx).paused_thread().is_some()) {
            return self.show_toast(tr("The program is stopped in the debugger: resume it first").into(), true, cx);
        }
        if ready.is_none() {
            self.stop_configuration(&cfg.name, cx);
        }
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            if ready.is_none() {
                // The old server lets go of the port, or the new one cannot have it.
                let until = Instant::now() + Duration::from_secs(10);
                while bg.spawn(async move { listens(port) }).await && Instant::now() < until {
                    bg.timer(LOOK).await;
                }
                let _ = this.update_in(cx, |t, window, cx| t.start_debug_as(cfg.clone(), Default::default(), window, cx));
            }
            let place = bg.spawn(async move { first_line(&root, &handler) }).await;
            let Some((path, line)) = place else {
                let text = tr("The handler of this request is not in the project any more: there is no line to stop at");
                return drop(this.update(cx, |t, cx| t.show_toast(text.into(), true, cx)));
            };
            let until = Instant::now() + START;
            let mut debugged = ready;
            loop {
                if debugged.is_none() {
                    debugged = this.update(cx, |t, cx| t.debugged_without_reloader(&cfg, cx)).ok().flatten();
                }
                let connected = view.read_with(cx, |v, _| crate::net_view::NetTool::running(v)).unwrap_or(false);
                if let Some(d) = &debugged {
                    if !d.read_with(cx, |d, _| d.is_live()).unwrap_or(false) {
                        // Stopped, or it ended with an error that the Debug window shows.
                        return;
                    }
                    if connected && bg.spawn(async move { listens(port) }).await {
                        break;
                    }
                }
                if Instant::now() > until {
                    let text = trf("'{name}' did not start to listen on port {port}, so the request was not sent", &[("name", &cfg.name), ("port", &port.to_string())]);
                    return drop(this.update(cx, |t, cx| t.show_toast(text, true, cx)));
                }
                bg.timer(LOOK).await;
            }
            let Some(d) = debugged else { return };
            let _ = this.update(cx, |t, cx| t.stop_once_at(&d, &path, line, cx));
            // The debugger answers when the breakpoint is there.
            for _ in 0..50 {
                if d.read_with(cx, |d, _| d.has_breakpoints_of(&path)).unwrap_or(false) {
                    break;
                }
                bg.timer(LOOK / 2).await;
            }
            let Ok(sent) = this.update(cx, |t, cx| t.send_again(&view, seen, DEBUGGED_ANSWER, cx)) else { return };
            sent.await;
            let _ = this.update(cx, |t, cx| {
                if t.forget_stop_at(&d, &path, cx) {
                    t.show_toast(tr("The request was answered without a stop in its handler: another process may have answered it, or something before the handler").into(), true, cx);
                }
            });
        })
        .detach();
    }

    /// Ends what runs under a name, in the Run window and in the debugger.
    fn stop_configuration(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some(p) = self.runs.panel.clone() {
            p.update(cx, |p, cx| {
                p.stop_named(name);
                cx.notify();
            });
        }
        if let Some(d) = self.live_debug_of(name, cx) {
            d.update(cx, |d, cx| d.stop(cx));
        }
    }

    // --- Signing in -----------------------------------------------------------------------

    fn sign_in_of(&self, view: &Entity<RequestsView>, cx: &gpui::App) -> Option<SignIn> {
        let v = view.read(cx);
        Some(SignIn { watch: v.watch.clone()?, user: v.user.clone()? })
    }

    /// The users chosen for the servers of this window.
    pub(super) fn sign_ins(&self, cx: &gpui::App) -> Vec<SignIn> {
        self.requests_views().filter_map(|(_, v)| self.sign_in_of(v, cx)).collect()
    }

    /// Asks the server for its users whose name has `like` in it, and shows them.
    fn choose_request_user(&mut self, row: u64, like: String, cx: &mut Context<Self>) {
        let Some(view) = self.requests_view(row) else { return };
        let Some(watch) = view.read(cx).watch.clone() else { return };
        let asked = like.clone();
        let users = cx.background_executor().spawn(async move { watch.users(&asked) });
        cx.spawn(async move |this, cx| {
            let users = users.await;
            let _ = this.update(cx, |this, cx| match users {
                Ok(users) => {
                    view.update(cx, |v, _| v.users = Some(users));
                    this.popup = Some(Popup { kind: PopupKind::RequestUser(row), query: like, selected: 0, items: Vec::new() });
                    this.refresh_popup_in(cx);
                    cx.notify();
                }
                Err(why) => {
                    view.update(cx, |v, _| v.user = None);
                    this.show_toast(trf("Cannot sign in as a user: {why}", &[("why", &why.text())]), true, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn request_user_items(&self, row: u64, q: &str, cx: &gpui::App) -> Vec<PopupItem> {
        let Some(view) = self.requests_view(row) else { return Vec::new() };
        let v = view.read(cx);
        let (q, wanted) = (q.trim(), q.trim().to_lowercase());
        let item = |label: String, detail: String, user: Option<User>| {
            let chosen = user.as_ref().map(|u| &u.id) == v.user.as_ref().map(|u| &u.id);
            PopupItem { label, detail, hint: if chosen { "✓".into() } else { String::new() }, target: Target::RequestUser(row, user) }
        };
        let mut items = Vec::new();
        if q.is_empty() {
            items.push(item(tr("Nobody").into(), tr("requests are sent as they are").into(), None));
        }
        match &v.users {
            Some(Users::List(users)) => {
                items.extend(users.iter().filter(|u| u.name.to_lowercase().contains(&wanted)).map(|u| {
                    let kind = if u.superuser { tr("superuser") } else if u.staff { tr("staff") } else { "" };
                    item(u.name.clone(), kind.into(), Some(u.clone()))
                }));
                if !q.is_empty() {
                    items.push(PopupItem {
                        label: trf("Look for '{name}' among all users", &[("name", q)]),
                        detail: String::new(),
                        hint: String::new(),
                        target: Target::FindRequestUser(row, q.into()),
                    });
                }
            }
            Some(Users::ById) if q.is_empty() => items.push(PopupItem {
                label: tr("Type the id of a user").into(),
                detail: tr("Flask-Login has no list of users").into(),
                hint: String::new(),
                target: Target::Note,
            }),
            Some(Users::ById) => {
                let user = User { id: q.into(), name: q.into(), superuser: false, staff: false };
                items.push(item(trf("The user with id {id}", &[("id", q)]), String::new(), Some(user)));
            }
            None => {}
        }
        items
    }

    pub(super) fn set_request_user(&mut self, row: u64, user: Option<User>, cx: &mut Context<Self>) {
        if let Some(view) = self.requests_view(row) {
            view.update(cx, |v, cx| {
                v.user = user;
                cx.notify();
            });
        }
    }

    pub(super) fn find_request_user(&mut self, row: u64, like: String, cx: &mut Context<Self>) {
        self.choose_request_user(row, like, cx);
    }

    /// Services shows a Requests row.
    #[cfg(feature = "smoke")]
    pub(super) fn requests_shown(&self) -> bool {
        self.bottom == Some(super::BottomTool::Services) && matches!(self.services.selected, Some(super::services_ui::Item::Tool(id)) if self.requests_view(id).is_some())
    }
}
