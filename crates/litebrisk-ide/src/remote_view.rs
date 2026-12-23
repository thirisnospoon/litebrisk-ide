//! The files of the project's server as a tree, in a tab: folders are listed when they are
//! opened, over one connection that is closed a minute after its last use. Everything is asked
//! in the background, one question after another, so a slow or broken connection holds up only
//! this list. Opening, copying and deleting files are the workspace's
//! (`workspace/remote_files_ui.rs`).

use crate::editor::{annotate::date, Editor};
use crate::file_open::size_label;
use crate::theme::{ui_font, ui_px, Theme};
use crate::ui_kit::{self, OneLine as _};
use compare::Progress;
use deploy::browse::{self, Found, Listed};
use deploy::{Config, Server};
use gpui::prelude::*;
use gpui::{
    div, px, uniform_list, App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point, ScrollStrategy, Task,
    UniformListScrollHandle, Window,
};
use i18n::{tr, trf};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

const ROW_H: f32 = 24.;
/// An unused connection is closed after this time.
const REST: Duration = Duration::from_secs(60);
const MAX_FOUND: usize = 1000;

pub enum RemoteEvent {
    Open(String),
    /// Right click: the menu for the selection.
    Menu(Point<Pixels>),
    Delete(Vec<String>),
}

type Done = Box<dyn FnOnce(&mut RemoteView, &mut Context<RemoteView>) + Send>;
type Work = Box<dyn FnOnce(&mut Server, &Progress) -> Result<Done, String> + Send>;

/// A question of the line under the bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Prompt {
    NewFile(String),
    NewFolder(String),
    Rename(String),
    Permissions(Vec<String>),
}

struct Row {
    path: String,
    depth: usize,
    entry: Listed,
}

pub struct RemoteView {
    pub title: String,
    pub cfg: Config,
    /// The folder at the top; empty until the first connection.
    base: String,
    /// What is in the folders that were listed.
    folders: HashMap<String, Vec<Listed>>,
    open: BTreeSet<String>,
    /// The results of a search, which are shown instead of the tree.
    found: Option<(String, Found)>,
    rows: Vec<Row>,
    /// Chosen rows by path; the current row when there are none.
    chosen: BTreeSet<String>,
    cursor: usize,
    anchor: usize,
    server: Option<Server>,
    progress: Arc<Progress>,
    queue: VecDeque<(String, Work)>,
    /// What is being asked now, in words.
    busy: Option<String>,
    error: Option<String>,
    prompt: Option<Prompt>,
    path: Entity<Editor>,
    find: Entity<Editor>,
    answer: Entity<Editor>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _rest: Option<Task<()>>,
}

impl EventEmitter<RemoteEvent> for RemoteView {}

impl Focusable for RemoteView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for RemoteView {
    fn drop(&mut self) {
        self.progress.cancel();
        end(self.server.take());
    }
}

/// Ending ssh waits for the process.
fn end(server: Option<Server>) {
    if let Some(s) = server {
        std::thread::spawn(move || drop(s));
    }
}

impl RemoteView {
    pub fn new(cfg: Config, cx: &mut Context<Self>) -> Self {
        let mut field = || {
            cx.new(|cx| {
                let mut e = Editor::scratch("", cx);
                e.buffer.auto_pairs = false;
                e.is_field = true;
                e
            })
        };
        let (path, find, answer) = (field(), field(), field());
        for f in [&path, &find, &answer] {
            cx.observe(f, |_, _, cx| cx.notify()).detach();
        }
        let mut v = Self {
            title: trf("{host} (files)", &[("host", &cfg.host)]),
            cfg,
            base: String::new(),
            folders: HashMap::new(),
            open: BTreeSet::new(),
            found: None,
            rows: Vec::new(),
            chosen: BTreeSet::new(),
            cursor: 0,
            anchor: 0,
            server: None,
            progress: Arc::default(),
            queue: VecDeque::new(),
            busy: None,
            error: None,
            prompt: None,
            path,
            find,
            answer,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _rest: None,
        };
        v.refresh(cx);
        v
    }

    pub fn fields(&self) -> [&Entity<Editor>; 3] {
        [&self.path, &self.find, &self.answer]
    }

    // --- Questions to the server ----------------------------------------------------------

    fn ask(&mut self, what: String, work: impl FnOnce(&mut Server, &Progress) -> Result<Done, String> + Send + 'static, cx: &mut Context<Self>) {
        self.queue.push_back((what, Box::new(work)));
        self.next(cx);
    }

    fn next(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if self.busy.is_some() {
            return;
        }
        let Some((what, work)) = self.queue.pop_front() else {
            self._rest = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(REST).await;
                let _ = this.update(cx, |this, _| end(this.server.take()));
            }));
            return;
        };
        self._rest = None;
        self.busy = Some(what);
        self.error = None;
        let (server, cfg, progress) = (self.server.take(), self.cfg.clone(), self.progress.clone());
        progress.restart();
        let p = progress.clone();
        let task = cx.background_executor().spawn(async move {
            let mut server = match server.filter(Server::is_connected) {
                Some(s) => s,
                None => match Server::connect(&cfg, &p) {
                    Ok(s) => s,
                    Err(e) => return (None, Err(e)),
                },
            };
            let res = work(&mut server, &p);
            (Some(server).filter(Server::is_connected), res)
        });
        cx.spawn(async move |this, cx| {
            let (server, res) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                if progress.is_cancelled() {
                    // The connection ends with what was cancelled.
                    end(server);
                    this.error = Some(tr("Cancelled").into());
                } else {
                    this.server = server;
                    match res {
                        Ok(done) => done(this, cx),
                        Err(e) => {
                            // What waits would meet the same.
                            this.queue.clear();
                            this.error = Some(e);
                        }
                    }
                }
                this.next(cx);
            });
        })
        .detach();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.queue.clear();
        self.progress.cancel();
        self.progress = Arc::default();
        cx.notify();
    }

    /// Lists the folders that are shown again.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let (base, open) = (self.base.clone(), self.open.clone());
        self.found = None;
        let what = if base.is_empty() { trf("Connecting to {host}…", &[("host", &self.cfg.host)]) } else { trf("Reading {folder}…", &[("folder", &base)]) };
        self.ask(
            what,
            move |s, p| {
                let mut base = if base.is_empty() { s.folder().to_string() } else { base };
                // A folder that is gone, or not there yet: the nearest one above it.
                let mut first = s.entries(&base);
                while first.is_err() && base != "/" && s.is_connected() && !p.is_cancelled() {
                    base = browse::split(&base).0.to_string();
                    first = s.entries(&base);
                }
                let mut folders = HashMap::from([(base.clone(), first?)]);
                for d in open.into_iter().filter(|d| d.starts_with(&base)) {
                    if p.is_cancelled() {
                        break;
                    }
                    if let Ok(e) = s.entries(&d) {
                        folders.insert(d, e);
                    }
                }
                Ok(Box::new(move |v: &mut Self, cx: &mut Context<Self>| {
                    v.open.retain(|d| folders.contains_key(d));
                    v.set_base(base, cx);
                    v.folders = folders;
                    v.arrange(cx);
                }))
            },
            cx,
        );
    }

    fn set_base(&mut self, base: String, cx: &mut Context<Self>) {
        self.path.update(cx, |e, cx| e.replace_all_text(&base, cx));
        self.base = base;
    }

    /// Shows another folder of the server at the top.
    pub fn go_to(&mut self, dir: &str, cx: &mut Context<Self>) {
        let dir = dir.trim();
        let dir = if dir.len() > 1 { dir.trim_end_matches('/') } else { dir };
        if !dir.starts_with('/') || dir.split('/').any(|p| p == "..") {
            self.error = Some(tr("Enter a full path, such as /srv/app").into());
            return cx.notify();
        }
        let dir = dir.to_string();
        self.ask(
            trf("Reading {folder}…", &[("folder", &dir)]),
            move |s, _| {
                let entries = s.entries(&dir)?;
                Ok(Box::new(move |v: &mut Self, cx: &mut Context<Self>| {
                    v.found = None;
                    v.folders.insert(dir.clone(), entries);
                    v.set_base(dir, cx);
                    (v.cursor, v.anchor) = (0, 0);
                    v.chosen.clear();
                    v.arrange(cx);
                }))
            },
            cx,
        );
    }

    fn toggle(&mut self, dir: String, cx: &mut Context<Self>) {
        if self.open.remove(&dir) {
            return self.arrange(cx);
        }
        self.ask(
            trf("Reading {folder}…", &[("folder", &dir)]),
            move |s, _| {
                let entries = s.entries(&dir)?;
                Ok(Box::new(move |v: &mut Self, cx: &mut Context<Self>| {
                    v.folders.insert(dir.clone(), entries);
                    v.open.insert(dir);
                    v.arrange(cx);
                }))
            },
            cx,
        );
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let text = self.find.read(cx).text_string().trim().to_string();
        if text.is_empty() {
            self.found = None;
            return self.arrange(cx);
        }
        let dir = self.folder();
        self.ask(
            trf("Looking for {text} in {folder}…", &[("text", &text), ("folder", &dir)]),
            move |s, p| {
                let found = s.find(&dir, &text, MAX_FOUND, p)?;
                Ok(Box::new(move |v: &mut Self, cx: &mut Context<Self>| {
                    v.found = Some((dir, found));
                    v.chosen.clear();
                    (v.cursor, v.anchor) = (0, 0);
                    v.arrange(cx);
                }))
            },
            cx,
        );
    }

    // --- The list ----------------------------------------------------------------------

    fn arrange(&mut self, cx: &mut Context<Self>) {
        let at = self.rows.get(self.cursor).map(|r| r.path.clone());
        self.rows = match &self.found {
            Some((_, f)) => f.files.iter().map(|(p, e)| Row { path: p.clone(), depth: 0, entry: e.clone() }).collect(),
            None => {
                let mut out = Vec::new();
                self.rows_below(&self.base, 0, &mut out);
                out
            }
        };
        let rows = &self.rows;
        self.chosen.retain(|p| rows.iter().any(|r| r.path == *p));
        self.cursor = at.and_then(|p| rows.iter().position(|r| r.path == p)).unwrap_or(self.cursor).min(rows.len().saturating_sub(1));
        self.anchor = self.anchor.min(rows.len().saturating_sub(1));
        cx.notify();
    }

    fn rows_below(&self, dir: &str, depth: usize, out: &mut Vec<Row>) {
        for e in self.folders.get(dir).into_iter().flatten() {
            let path = browse::child(dir, &e.name);
            let open = e.is_dir && self.open.contains(&path);
            out.push(Row { path: path.clone(), depth, entry: e.clone() });
            // A link may lead to a folder around it: every level of it was opened by hand.
            if open {
                self.rows_below(&path, depth + 1, out);
            }
        }
    }

    fn selected(&self) -> Vec<&Row> {
        if self.chosen.is_empty() {
            return self.rows.get(self.cursor).into_iter().collect();
        }
        self.rows.iter().filter(|r| self.chosen.contains(&r.path)).collect()
    }

    /// The selected files and folders, without those in a selected folder.
    pub fn selection(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for r in self.selected() {
            if !out.iter().any(|p| r.path.strip_prefix(p.as_str()).is_some_and(|rest| rest.starts_with('/'))) {
                out.push(r.path.clone());
            }
        }
        out
    }

    /// The one selected file or folder, and whether it is a folder.
    pub fn single(&self) -> Option<(String, bool)> {
        match self.selected().as_slice() {
            [r] => Some((r.path.clone(), r.entry.is_dir)),
            _ => None,
        }
    }

    /// Where new files go: the selected folder, or the one the selected file is in.
    pub fn folder(&self) -> String {
        match self.selected().first() {
            Some(r) if r.entry.is_dir => r.path.clone(),
            Some(r) => browse::split(&r.path).0.to_string(),
            None => self.base.clone(),
        }
    }

    pub fn is_ready(&self) -> bool {
        !self.base.is_empty()
    }

    fn go(&mut self, to: usize, extend: bool, cx: &mut Context<Self>) {
        self.cursor = to.min(self.rows.len().saturating_sub(1));
        self.chosen.clear();
        if extend {
            let (a, b) = (self.anchor.min(self.cursor), self.anchor.max(self.cursor));
            self.chosen.extend(self.rows.iter().skip(a).take(b - a + 1).map(|r| r.path.clone()));
        } else {
            self.anchor = self.cursor;
        }
        self.scroll.scroll_to_item(self.cursor, ScrollStrategy::Top);
        cx.notify();
    }

    fn click(&mut self, i: usize, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        let Some(path) = self.rows.get(i).map(|r| r.path.clone()) else { return };
        if e.button == MouseButton::Right {
            if !self.chosen.contains(&path) {
                self.go(i, false, cx);
            }
            // Else the empty place under the rows opens its menu too.
            cx.stop_propagation();
            return cx.emit(RemoteEvent::Menu(e.position));
        }
        if e.modifiers.control || e.modifiers.platform {
            if self.chosen.is_empty() {
                self.chosen.extend(self.rows.get(self.cursor).map(|r| r.path.clone()));
            }
            if !self.chosen.remove(&path) {
                self.chosen.insert(path);
            }
            (self.cursor, self.anchor) = (i, i);
            return cx.notify();
        }
        self.go(i, e.modifiers.shift, cx);
        if e.click_count == 2 {
            self.enter(cx);
        }
    }

    /// Opens a file; opens or closes a folder.
    pub fn enter(&mut self, cx: &mut Context<Self>) {
        let Some((path, is_dir)) = self.rows.get(self.cursor).map(|r| (r.path.clone(), r.entry.is_dir)) else { return };
        match is_dir {
            true if self.found.is_some() => self.go_to(&path, cx),
            true => self.toggle(path, cx),
            false => cx.emit(RemoteEvent::Open(path)),
        }
    }

    fn up(&mut self, cx: &mut Context<Self>) {
        if self.found.take().is_some() {
            return self.arrange(cx);
        }
        if self.base.len() > 1 {
            let above = browse::split(&self.base).0.to_string();
            self.open.insert(self.base.clone());
            self.go_to(&above, cx);
        }
    }

    // --- Names and permissions ----------------------------------------------------------

    pub fn start(&mut self, prompt: Prompt, window: &mut Window, cx: &mut Context<Self>) {
        let text = match &prompt {
            Prompt::NewFile(_) | Prompt::NewFolder(_) => String::new(),
            Prompt::Rename(p) => browse::split(p).1.to_string(),
            Prompt::Permissions(paths) => {
                let mode = self.rows.iter().find(|r| paths.first() == Some(&r.path)).and_then(|r| r.entry.mode);
                mode.map_or(String::new(), |m| format!("{m:03o}"))
            }
        };
        self.answer.update(cx, |e, cx| {
            e.replace_all_text(&text, cx);
            e.buffer.select_all();
        });
        self.prompt = Some(prompt);
        self.error = None;
        window.focus(&self.answer.read(cx).focus_handle(cx));
        cx.notify();
    }

    /// Enter in the line under the bar.
    pub fn answered(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.prompt.clone() else { return };
        let text = self.answer.read(cx).text_string().trim().to_string();
        let work: Work = match prompt {
            Prompt::Permissions(paths) => {
                let Some(mode) = browse::parse_mode(&text) else {
                    self.error = Some(tr("Permissions are three or four digits from 0 to 7, such as 644").into());
                    return cx.notify();
                };
                Box::new(move |s, _| {
                    for p in &paths {
                        s.set_mode(p, mode)?;
                    }
                    Ok(Box::new(|v: &mut Self, cx: &mut Context<Self>| v.refresh(cx)))
                })
            }
            Prompt::NewFile(dir) | Prompt::NewFolder(dir) | Prompt::Rename(dir) if browse::check_name(&text).is_err() => {
                let _ = dir;
                self.error = browse::check_name(&text).err();
                return cx.notify();
            }
            Prompt::Rename(from) => {
                let to = browse::child(browse::split(&from).0, &text);
                if from == to {
                    return self.answer_closed(window, cx);
                }
                Box::new(move |s, _| {
                    s.rename(&from, &to)?;
                    Ok(changed(to))
                })
            }
            Prompt::NewFile(ref dir) | Prompt::NewFolder(ref dir) => {
                let (path, folder) = (browse::child(dir, &text), matches!(prompt, Prompt::NewFolder(_)));
                // The new name is seen in its folder.
                if *dir != self.base {
                    self.open.insert(dir.clone());
                }
                Box::new(move |s, _| {
                    s.create(&path, folder)?;
                    Ok(changed(path))
                })
            }
        };
        self.answer_closed(window, cx);
        self.queue.push_back((tr("Changing files on the server…").into(), work));
        self.next(cx);
    }

    fn answer_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt = None;
        self.error = None;
        window.focus(&self.focus);
        cx.notify();
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, m) = (e.keystroke.key.as_str(), e.keystroke.modifiers);
        let on = |f: &Entity<Editor>, cx: &App| f.read(cx).focus_handle(cx).is_focused(window);
        let (path, find, answer) = (on(&self.path, cx), on(&self.find, cx), on(&self.answer, cx));
        if path || find || answer {
            match key {
                _ if m.modified() => return,
                "enter" if answer => self.answered(window, cx),
                "enter" if path => {
                    let to = self.path.read(cx).text_string();
                    window.focus(&self.focus);
                    self.go_to(&to, cx);
                }
                "enter" => {
                    window.focus(&self.focus);
                    self.search(cx);
                }
                "escape" if answer => self.answer_closed(window, cx),
                "escape" => {
                    if find {
                        self.find.update(cx, |f, cx| f.replace_all_text("", cx));
                        self.search(cx);
                    }
                    window.focus(&self.focus);
                }
                _ => return,
            }
            return cx.stop_propagation();
        }
        if !self.focus.is_focused(window) || m.alt || m.platform {
            return;
        }
        let last = self.rows.len().saturating_sub(1);
        match (key, m.control) {
            ("up", false) => self.go(self.cursor.saturating_sub(1), m.shift, cx),
            ("down", false) => self.go(self.cursor + 1, m.shift, cx),
            ("pageup", false) => self.go(self.cursor.saturating_sub(20), m.shift, cx),
            ("pagedown", false) => self.go(self.cursor + 20, m.shift, cx),
            ("home", _) => self.go(0, m.shift, cx),
            ("end", _) => self.go(last, m.shift, cx),
            ("a", true) => {
                self.chosen = self.rows.iter().map(|r| r.path.clone()).collect();
                cx.notify();
            }
            ("right", false) => match self.rows.get(self.cursor).map(|r| (r.entry.is_dir && self.found.is_none(), r.path.clone())) {
                Some((true, p)) if !self.open.contains(&p) => self.toggle(p, cx),
                _ => self.go(self.cursor + 1, false, cx),
            },
            ("left", false) => match self.rows.get(self.cursor).map(|r| (r.path.clone(), r.depth)) {
                Some((p, _)) if self.open.contains(&p) => self.toggle(p, cx),
                Some((_, depth)) if depth > 0 => {
                    let above = self.rows[..self.cursor].iter().rposition(|r| r.depth < depth).unwrap_or(0);
                    self.go(above, false, cx);
                }
                _ => {}
            },
            ("enter", false) => self.enter(cx),
            ("backspace", false) => self.up(cx),
            ("f2", false) => {
                if let Some((p, _)) = self.single() {
                    self.start(Prompt::Rename(p), window, cx);
                }
            }
            ("delete", false) if !self.selection().is_empty() => cx.emit(RemoteEvent::Delete(self.selection())),
            ("f", true) => window.focus(&self.find.read(cx).focus_handle(cx)),
            ("f5", false) => self.refresh(cx),
            ("escape", false) if self.busy.is_some() => self.cancel(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    // --- Drawing -----------------------------------------------------------------------

    fn note(&self) -> Option<(String, gpui::Hsla)> {
        if let Some(b) = &self.busy {
            let n = self.progress.done();
            let text = if n > 0 { format!("{b} {n}") } else { b.clone() };
            return Some((text, Theme::text_muted()));
        }
        if let Some(e) = &self.error {
            return Some((e.clone(), Theme::error()));
        }
        let (dir, f) = self.found.as_ref()?;
        let n = f.files.len().to_string();
        let mut text = match f.more {
            true => trf("The first {n} found in {folder}: look for a longer name", &[("n", &n), ("folder", dir)]),
            false => trf("Found in {folder}: {n}", &[("n", &n), ("folder", dir)]),
        };
        if f.unreadable > 0 {
            text += &format!(". {}", trf("Folders that could not be read: {n}", &[("n", &f.unreadable.to_string())]));
        }
        Some((text, Theme::text_muted()))
    }

    fn render_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let on = |f: &Entity<Editor>| f.read(cx).focus_handle(cx).is_focused(window);
        let (path, find) = (on(&self.path), on(&self.find));
        let h = ui_kit::COMPACT_H;
        let tool = |id, icon, tip: &'static str| ui_kit::icon_button(id, icon, true).size(ui_px(h)).tooltip(move |_, cx| cx.new(|_| crate::workspace::Tip(tip.into())).into());
        div()
            .flex_shrink_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(5.))
            .border_b_1()
            .border_color(Theme::divider())
            .child(tool("remote-up", "arrow-up", tr("Folder above (Backspace)")).on_click(cx.listener(|this, _, _, cx| this.up(cx))))
            .child(ui_kit::editor_field(&self.path, tr("Folder on the server"), path, false, h, cx).flex_1().min_w(px(180.)))
            .child(ui_kit::editor_field(&self.find, tr("Find by name in the selected folder"), find, false, h, cx).flex_1().min_w(px(180.)).max_w(px(320.)))
            .child(match self.busy {
                None => tool("remote-refresh", "rotate-cw", tr("Refresh (F5)")).on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                Some(_) => tool("remote-stop", "x", tr("Cancel (Esc)")).on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
            })
    }

    fn render_prompt(&self, window: &Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let name = |p: &str| browse::split(p).1.to_string();
        let label = match self.prompt.as_ref()? {
            Prompt::NewFile(dir) => trf("New file in {folder}", &[("folder", dir)]),
            Prompt::NewFolder(dir) => trf("New folder in {folder}", &[("folder", dir)]),
            Prompt::Rename(p) => trf("Rename {name} to", &[("name", &name(p))]),
            Prompt::Permissions(p) if p.len() == 1 => trf("Permissions of {name}, such as 644", &[("name", &name(&p[0]))]),
            Prompt::Permissions(p) => trf("Permissions of the selected files ({n}), such as 644", &[("n", &p.len().to_string())]),
        };
        let focused = self.answer.read(cx).focus_handle(cx).is_focused(window);
        let h = ui_kit::COMPACT_H;
        Some(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(10.))
                .py(px(5.))
                .border_b_1()
                .border_color(Theme::divider())
                .bg(Theme::panel())
                .text_size(ui_px(12.5))
                .child(div().min_w_0().one_line().child(label))
                .child(ui_kit::editor_field(&self.answer, "", focused, false, h, cx).flex_1().min_w(px(140.)).max_w(px(360.)))
                .child(ui_kit::button("remote-ok", tr("OK"), true, true).h(ui_px(h)).on_click(cx.listener(|this, _, window, cx| this.answered(window, cx))))
                .child(ui_kit::button("remote-no", tr("Cancel"), true, false).h(ui_px(h)).on_click(cx.listener(|this, _, window, cx| this.answer_closed(window, cx)))),
        )
    }

    fn render_row(&self, i: usize, focused: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(r) = self.rows.get(i) else { return div().into_any_element() };
        let e = &r.entry;
        let on = self.chosen.contains(&r.path) || (self.chosen.is_empty() && i == self.cursor);
        // A result is told by where it is.
        let name = match &self.found {
            Some((dir, _)) => r.path.strip_prefix(dir.as_str()).unwrap_or(&r.path).trim_start_matches('/').to_string(),
            None => e.name.clone(),
        };
        let cell = |w: f32, text: String| div().w(ui_px(w)).flex_shrink_0().px(px(6.)).text_color(Theme::text_muted()).child(div().one_line().child(text));
        let tree = self.found.is_none();
        let kind = crate::icons::file_kind(&e.name, e.is_dir);
        let path = r.path.clone();
        div()
            .id(("remote-row", i))
            .h(ui_px(ROW_H))
            .w_full()
            .flex()
            .items_center()
            .text_size(ui_px(12.5))
            .when(on, |d| d.bg(if focused { Theme::selection_row() } else { Theme::hover_row() }))
            .when(!on, |d| d.hover(|s| s.bg(Theme::hover_row())))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pl(ui_px(8. + 14. * r.depth as f32))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .when(tree, |d| {
                        let arrow = crate::icons::tree_arrow(e.is_dir, self.open.contains(&r.path), Theme::text_dim());
                        d.child(div().id(("remote-arrow", i)).child(arrow).when(e.is_dir, |d| {
                            d.on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    window.focus(&this.focus);
                                    this.toggle(path.clone(), cx);
                                }),
                            )
                        }))
                    })
                    .child(crate::icons::file_icon_el(kind, 16.))
                    .child(div().min_w_0().one_line().child(name))
                    .children(e.to.as_ref().map(|to| div().flex_1().min_w(px(40.)).one_line().text_color(Theme::text_dim()).child(format!("→ {to}")))),
            )
            .child(cell(80., if e.is_dir { String::new() } else { size_label(e.size) }))
            .child(cell(124., date(i64::from(e.mtime))))
            .child(cell(92., e.mode.map(browse::mode_text).unwrap_or_default()))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, window, cx| this.click(i, e, window, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, window, cx| this.click(i, e, window, cx)))
            .into_any_element()
    }
}

/// After a change: the folders again, with `path` selected.
fn changed(path: String) -> Done {
    Box::new(move |v, cx| {
        v.refresh(cx);
        v.ask(
            String::new(),
            |_, _| {
                Ok(Box::new(move |v: &mut RemoteView, cx: &mut Context<RemoteView>| {
                    if let Some(i) = v.rows.iter().position(|r| r.path == path) {
                        v.go(i, false, cx);
                    }
                }))
            },
            cx,
        );
    })
}

impl Render for RemoteView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = uniform_list(
            "remote-rows",
            self.rows.len(),
            cx.processor(|this, range: Range<usize>, window: &mut Window, cx| {
                let focused = this.focus.is_focused(window);
                range.map(|i| this.render_row(i, focused, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.scroll.clone())
        .size_full();
        let empty = match (&self.busy, &self.error, &self.found) {
            (Some(_), ..) => tr("Asking the server…"),
            (_, _, Some(_)) => tr("Nothing has this name"),
            (_, Some(_), _) if self.base.is_empty() => tr("Not connected"),
            _ => tr("The folder is empty"),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .bg(Theme::editor_bg())
            .font_family(ui_font())
            .text_color(Theme::text())
            .on_key_down(cx.listener(Self::key))
            .child(self.render_bar(window, cx))
            .children(self.render_prompt(window, cx))
            .children(self.note().filter(|n| !n.0.is_empty()).map(|(text, color)| {
                div().id("remote-note").flex_shrink_0().px(px(10.)).py(px(4.)).text_size(ui_px(12.)).text_color(color).child(text)
            }))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    // Under the rows: the menu of the folder at the top.
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, e: &MouseDownEvent, window, cx| {
                            window.focus(&this.focus);
                            cx.emit(RemoteEvent::Menu(e.position));
                        }),
                    )
                    .map(|d| if self.rows.is_empty() { d.child(ui_kit::empty_state("folder", empty)) } else { d.child(list) }),
            )
    }
}

#[cfg(feature = "smoke")]
impl RemoteView {
    /// The shown rows, by their depth: "  name size mode".
    pub fn lines(&self) -> Vec<String> {
        let line = |r: &Row| format!("{}{}{}", "  ".repeat(r.depth), if self.found.is_some() { &r.path } else { &r.entry.name }, if r.entry.is_dir { "/" } else { "" });
        self.rows.iter().map(line).collect()
    }

    pub fn is_busy(&self) -> bool {
        self.busy.is_some() || !self.queue.is_empty()
    }

    pub fn error(&self) -> String {
        self.error.clone().unwrap_or_default()
    }

    pub fn select(&mut self, names: &[&str], cx: &mut Context<Self>) {
        self.chosen = self.rows.iter().filter(|r| names.contains(&r.entry.name.as_str())).map(|r| r.path.clone()).collect();
        self.cursor = self.rows.iter().position(|r| names.first() == Some(&r.entry.name.as_str())).unwrap_or(0);
        cx.notify();
    }

    pub fn look_for(&mut self, text: &str, cx: &mut Context<Self>) {
        self.find.update(cx, |f, cx| f.replace_all_text(text, cx));
        self.search(cx);
    }

    pub fn say(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.answer.update(cx, |f, cx| f.replace_all_text(text, cx));
        self.answered(window, cx);
    }
}
