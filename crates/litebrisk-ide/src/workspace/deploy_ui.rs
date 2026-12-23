//! Deployment: the project's folder on a server over SFTP (crate `deploy`, through the
//! system's ssh). Upload and Download of files, folders and what changed, a comparison with
//! the server, and an optional upload of every saved file. Nothing is overwritten that was not
//! seen here before without a list that says so, and nothing is deleted there except files
//! that were chosen by name in the comparison.

mod config;

use super::file_job_ui::{FileLine, Question};
use super::folder_compare_ui::folder_name;
use super::menu_ui::Entry;
use super::Workspace;
use crate::diff_view::DiffView;
use crate::folder_view::{Ask, CompareFn, Compared, Sides};
use compare::{Ignore, Options, Progress, Row, Scan};
use deploy::{Config, Direction, Item, Memory, Outcome, Plan, Server, Stamp, Status};
use git::FileStatus;
use gpui::prelude::*;
use gpui::{Context, Window};
use i18n::{mark, tr, trf};
use keymap::Action;
use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Files above this size are not read from the server for a diff.
const MAX_DIFF: u64 = 20 * 1024 * 1024;

#[derive(Default)]
pub struct Deploy {
    /// The project's server; read from the disk when it is first asked for.
    config: OnceCell<Option<Config>>,
    pub(super) dialog: Option<config::ConfigDialog>,
    /// Saved files that wait for their upload.
    saved: BTreeSet<String>,
    /// The last upload on save failed: the next failure is not told in a balloon again.
    save_failed: bool,
}

/// The files of a transfer.
enum Files {
    /// Files and folders by their paths in the project.
    Chosen(Vec<(String, bool)>),
    /// The files Git shows as changed (with a repository) and those that changed since their
    /// last transfer.
    ChangedHere(Option<git::Repo>),
    /// Known files that are not on the server as the last transfer left them.
    ChangedThere,
}

struct Prepared {
    server: Server,
    plan: Plan,
    /// Nothing was ever transferred to or from this server.
    first: bool,
    /// Uploaded files that are gone here: they stay on the server.
    gone: usize,
}

fn join(sub: &str, rel: &str) -> String {
    if sub.is_empty() {
        rel.to_string()
    } else {
        format!("{sub}/{rel}")
    }
}

fn resolve(s: &mut Server, d: Direction, files: Files, root: &Path, cfg: &Config, memory: &Memory, p: &Progress) -> Result<(Vec<String>, Plan, usize), String> {
    let ignore = Ignore::excluded_in(&[root], root).with_patterns(&cfg.excluded, "");
    let (mut out, mut plan, mut gone) = (BTreeSet::new(), Plan::default(), 0);
    match files {
        Files::Chosen(paths) => {
            for (rel, is_dir) in paths {
                if !is_dir {
                    // The IDE's own exclusions do not stop a file that was chosen; the server's do.
                    if Ignore::default().with_patterns(&cfg.excluded, "").skips_path(&rel, false) {
                        plan.blocked.push((rel, tr("Excluded in the deployment configuration").into()));
                    } else {
                        out.insert(rel);
                    }
                    continue;
                }
                let (found, unreadable) = match d {
                    Direction::Upload => deploy::local_files(root, &rel, cfg, p)?,
                    Direction::Download => {
                        let ignore = Ignore::excluded_in(&[&root.join(&rel)], root).with_patterns(&cfg.excluded, &rel);
                        let Scan { entries, unreadable } = s.list(&rel, &ignore, p)?;
                        let files = entries.into_iter().filter(|(_, e)| e.kind == compare::Kind::File).map(|(f, _)| join(&rel, &f)).collect();
                        (files, unreadable.into_iter().map(|f| join(&rel, &f)).collect())
                    }
                };
                out.extend(found);
                plan.blocked.extend(unreadable.into_iter().map(|f| (f, tr("Cannot be read").to_string())));
            }
        }
        Files::ChangedHere(repo) => {
            // Asked now: the files were saved a moment ago.
            let git: Vec<String> = match repo {
                Some(r) => {
                    let changes = r.status().map_err(|e| e.to_string())?.changes;
                    changes.iter().filter(|c| c.status != FileStatus::Deleted).filter_map(|c| project::rel_path(root, &r.abs(&c.path))).collect()
                }
                None => Vec::new(),
            };
            let (changed, lost) = memory.changed_here(root);
            gone = lost.len();
            out.extend(git.into_iter().chain(changed).filter(|f| !ignore.skips_path(f, false) && root.join(f).is_file()));
        }
        Files::ChangedThere => out.extend(memory.files.keys().filter(|f| !ignore.skips_path(f, false)).cloned()),
    }
    Ok((out.into_iter().collect(), plan, gone))
}

fn prepare(root: &Path, cfg: &Config, d: Direction, files: Files, progress: &Arc<Progress>) -> Result<Prepared, String> {
    let mut memory = Memory::load(root, cfg);
    let first = memory.files.is_empty();
    let there = matches!(files, Files::ChangedThere);
    let known = memory.clone();
    let mut server = Server::connect(cfg, progress)?;
    let (list, start, gone) = resolve(&mut server, d, files, root, cfg, &memory, progress)?;
    let mut plan = server.plan(d, root, &list, &mut memory, progress)?;
    if there {
        // A file that is gone there is no change to download; one that is the same as at the
        // last transfer has only changes of this side.
        plan.blocked.clear();
        plan.items.retain(|i| known.files.get(&i.rel).is_some_and(|p| Some(p.remote) != i.remote));
    }
    plan.items.retain(|i| i.status != Status::Same);
    plan.blocked.splice(0..0, start.blocked);
    memory.save(root).map_err(|e| cannot_remember(&e))?;
    Ok(Prepared { server, plan, first, gone })
}

fn cannot_remember(e: &std::io::Error) -> String {
    trf("Cannot save what is known about the server: {error}", &[("error", &e.to_string())])
}

/// What a transfer does to the file, for the list that asks.
fn line(d: Direction, i: &Item) -> FileLine {
    let note = match (i.status, d) {
        (Status::New, _) => tr("New"),
        (Status::Update, _) => tr("Overwrites the file as you last transferred it"),
        (Status::Same, _) => tr("The same already"),
        (Status::Unknown, Direction::Upload) => tr("Overwrites a file on the server that did not come from here"),
        (Status::Unknown, Direction::Download) => tr("Overwrites your file, which differs"),
        (Status::Changed, Direction::Upload) => tr("Overwrites changes made on the server since the last transfer"),
        (Status::Changed, Direction::Download) => tr("Overwrites your changes made since the last transfer"),
    };
    FileLine { path: i.rel.clone(), note: note.into(), warn: i.status.is_surprise() }
}

fn compare_with_server(root: &Path, sub: &str, place: &str, ask: Ask, progress: &Arc<Progress>) -> Result<Compared, String> {
    let cfg = Config::load(root).filter(|c| c.place() == place).ok_or_else(other_server)?;
    let dir = root.join(sub);
    let ignore = if ask.everything { Ignore::default() } else { Ignore::excluded_in(&[&dir], root).with_patterns(&cfg.excluded, sub) };
    let o = Options { ignore_line_ends: ask.ignore_line_ends, whole_seconds: true, ignore_case: platform::fs::IGNORES_CASE };
    let mut server = Server::connect(&cfg, progress)?;
    let (left, right) = (server.list(sub, &ignore, progress)?, compare::scan(&dir, &ignore, progress)?);
    let mut rows = compare::pair(left.entries, right.entries, o);
    if !server.decide(&mut rows, sub, &dir, o, progress)? {
        return Err(tr("Cancelled").into());
    }
    let mut unreadable = left.unreadable;
    unreadable.extend(right.unreadable);
    Ok(Compared { rows, unreadable })
}

fn other_server() -> String {
    tr("The deployment configuration changed: compare with the server again").into()
}

impl Workspace {
    pub(super) fn deploy_config(&self) -> Option<&Config> {
        self.deploy.config.get_or_init(|| Config::load(&self.root)).as_ref()
    }

    /// The configuration for an action; without one its dialog opens. None too when the
    /// project is not trusted.
    fn deploy_ready(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Config> {
        if !self.require_trust(cx) {
            return None;
        }
        let cfg = self.deploy_config().cloned();
        if cfg.is_none() {
            self.open_deploy_config(window, cx);
        }
        cfg
    }

    pub(super) fn deploy_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match action {
            Action::DeploymentConfiguration => self.open_deploy_config(window, cx),
            Action::BrowseRemoteHost => {
                if let Some(cfg) = self.deploy_ready(window, cx) {
                    self.browse_remote(cfg, window, cx);
                }
            }
            Action::UploadToServer | Action::DownloadFromServer => {
                let d = if action == Action::UploadToServer { Direction::Upload } else { Direction::Download };
                let chosen = self.deploy_chosen(window, cx);
                if chosen.is_empty() {
                    self.status = tr("Select files or folders of the project first").into();
                } else if let Some(cfg) = self.deploy_ready(window, cx) {
                    self.deploy_transfer(cfg, d, Files::Chosen(chosen), false, cx);
                }
            }
            Action::UploadChangedFiles => {
                let Some(cfg) = self.deploy_ready(window, cx) else { return true };
                let repo = self.git(cx).map(|g| g.repo.clone());
                self.deploy_transfer(cfg, Direction::Upload, Files::ChangedHere(repo), false, cx);
            }
            Action::DownloadChangedFiles => {
                if let Some(cfg) = self.deploy_ready(window, cx) {
                    self.deploy_transfer(cfg, Direction::Download, Files::ChangedThere, false, cx);
                }
            }
            Action::CompareWithServer => {
                let chosen = self.deploy_chosen(window, cx);
                let Some(cfg) = self.deploy_ready(window, cx) else { return true };
                match chosen.as_slice() {
                    [(rel, false)] => self.deploy_diff(cfg, rel.clone(), rel.clone(), window, cx),
                    [(rel, true)] => self.deploy_compare(cfg, rel.clone(), window, cx),
                    _ => self.status = tr("Select one file or folder to compare with the server").into(),
                }
            }
            // The folder that is selected, else the whole project.
            Action::SyncWithServer => {
                let folder = self.selected_paths().into_iter().filter(|(_, dir)| *dir && self.tree_focus.is_focused(window)).find_map(|(p, _)| project::rel_path(&self.root, &p));
                if let Some(cfg) = self.deploy_ready(window, cx) {
                    self.deploy_compare(cfg, folder.unwrap_or_default(), window, cx);
                }
            }
            Action::AutomaticUpload => {
                if let Some(cfg) = self.deploy_ready(window, cx) {
                    self.toggle_automatic_upload(cfg, cx);
                }
            }
            _ => return false,
        }
        true
    }

    fn toggle_automatic_upload(&mut self, mut cfg: Config, cx: &mut Context<Self>) {
        cfg.upload_on_save = !cfg.upload_on_save;
        if let Err(e) = cfg.save(&self.root) {
            return self.show_toast(trf("Cannot save the configuration: {error}", &[("error", &e.to_string())]), true, cx);
        }
        self.status = if cfg.upload_on_save { tr("Saved files are uploaded") } else { tr("Saved files are no longer uploaded") }.into();
        self.deploy.config = OnceCell::from(Some(cfg));
    }

    /// What an action is about: the selection of the Project view when it has the focus (or no
    /// file is open), else the open file.
    fn deploy_chosen(&self, window: &Window, cx: &gpui::App) -> Vec<(String, bool)> {
        let open = self.active_editor().and_then(|e| e.read(cx).path.clone()).filter(|_| !self.tree_focus.is_focused(window));
        let paths = match open {
            Some(p) => vec![(p, false)],
            None => self.selected_paths(),
        };
        paths.into_iter().filter_map(|(p, dir)| Some((project::rel_path(&self.root, &p)?, dir))).collect()
    }

    /// Finds out what the transfer does, asks when it is the first one, `ask`, or something
    /// would be lost, and does it.
    fn deploy_transfer(&mut self, cfg: Config, d: Direction, files: Files, ask: bool, cx: &mut Context<Self>) {
        let title = trf("Comparing with {host}", &[("host", &cfg.host)]);
        let Some(progress) = self.file_job_start(title, 0, true, cx) else { return };
        // After the start: an upload on save waits for this job then.
        self.save_all(cx);
        let (root, c) = (self.root.clone(), cfg.clone());
        let task = cx.background_executor().spawn(async move { prepare(&root, &c, d, files, &progress) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(p) => this.deploy_prepared(cfg, d, p, ask, cx),
                Err(e) => this.file_job_fail(e, cx),
            });
        })
        .detach();
    }

    fn deploy_prepared(&mut self, cfg: Config, d: Direction, p: Prepared, ask: bool, cx: &mut Context<Self>) {
        let Prepared { server, plan, first, gone } = p;
        if self.file_job_cancelled() {
            return self.file_job_fail(String::new(), cx);
        }
        if plan.items.is_empty() {
            let done = if plan.blocked.is_empty() { tr("Nothing to transfer: both sides are the same") } else { tr("Nothing was transferred") };
            return self.file_job_end(done.into(), plan.blocked, cx);
        }
        let surprises = plan.items.iter().filter(|i| i.status.is_surprise()).count();
        if !(first || ask || surprises > 0) {
            return self.deploy_run(cfg, d, plan, Some(server), cx);
        }
        // The question may stay open for long: the connection does not.
        drop(server);
        let bytes: u64 = plan.items.iter().map(|i| i.size(d)).sum();
        let args = [("n", plan.items.len().to_string()), ("size", crate::file_open::size_label(bytes)), ("place", cfg.place())];
        let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let mut text = match d {
            Direction::Upload => trf("Files to upload to {place}: {n} ({size}).", &args),
            Direction::Download => trf("Files to download from {place}: {n} ({size}).", &args),
        };
        if plan.new_folder {
            text += &format!(" {}", tr("The folder does not exist there yet and is created."));
        }
        if gone > 0 {
            text += &format!(" {}", trf("Deleted here, but they stay on the server: {n}.", &[("n", &gone.to_string())]));
        }
        let mut files: Vec<FileLine> = plan.items.iter().map(|i| line(d, i)).collect();
        // What can be lost is seen without scrolling.
        files.sort_by_key(|f| !f.warn);
        files.extend(plan.blocked.iter().map(|(f, e)| FileLine { path: f.clone(), note: trf("Skipped: {reason}", &[("reason", e)]), warn: false }));
        let q = Question {
            title: if d == Direction::Upload { trf("Upload to {place}", &[("place", &cfg.host)]) } else { trf("Download from {place}", &[("place", &cfg.host)]) },
            text,
            warning: (surprises > 0).then(|| match d {
                Direction::Upload => trf("Files on the server that were not seen here and are overwritten for good: {n}.", &[("n", &surprises.to_string())]),
                Direction::Download => trf("Your files that are overwritten: {n}. Local History keeps the text ones.", &[("n", &surprises.to_string())]),
            }),
            files,
            button: if d == Direction::Upload { tr("Upload") } else { tr("Download") },
            danger: false,
        };
        self.file_job_ask(q, move |this, cx| this.deploy_run(cfg, d, plan, None, cx), cx);
    }

    /// Transfers the files of an agreed plan.
    fn deploy_run(&mut self, cfg: Config, d: Direction, plan: Plan, server: Option<Server>, cx: &mut Context<Self>) {
        let total = plan.items.len();
        let title = match d {
            Direction::Upload => trf("Uploading to {host}", &[("host", &cfg.host)]),
            Direction::Download => trf("Downloading from {host}", &[("host", &cfg.host)]),
        };
        let written = if d == Direction::Download { plan.items.iter().map(|i| self.root.join(&i.rel)).collect() } else { Vec::new() };
        let root = self.root.clone();
        let items = plan.items;
        let work = move |s: &mut Server, m: &mut Memory, p: &Progress| match d {
            Direction::Upload => s.upload(&root, &items, m, p),
            Direction::Download => s.download(&root, &items, m, p),
        };
        let done = move |o: &Outcome| {
            let args = [("n", o.done.to_string()), ("total", total.to_string()), ("size", crate::file_open::size_label(o.bytes))];
            let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
            match d {
                Direction::Upload => trf("Uploaded: {n} of {total} ({size})", &args),
                Direction::Download => trf("Downloaded: {n} of {total} ({size})", &args),
            }
        };
        self.deploy_job(cfg, title, total, server, work, done, plan.blocked, written, cx);
    }

    /// One job on the server; what it did is remembered even when it ended half-way.
    #[allow(clippy::too_many_arguments)]
    fn deploy_job(
        &mut self,
        cfg: Config,
        title: String,
        total: usize,
        server: Option<Server>,
        work: impl FnOnce(&mut Server, &mut Memory, &Progress) -> Outcome + Send + 'static,
        done: impl FnOnce(&Outcome) -> String + 'static,
        skipped: Vec<(String, String)>,
        written: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let Some(progress) = self.file_job_continue(title, total, cx) else { return };
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move {
            let mut memory = Memory::load(&root, &cfg);
            let mut server = match server {
                Some(s) => s,
                None => Server::connect(&cfg, &progress)?,
            };
            let out = work(&mut server, &mut memory, &progress);
            memory.save(&root).map_err(|e| cannot_remember(&e))?;
            Ok::<_, String>(out)
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                this.files_changed_on_disk(&written, cx);
                match res {
                    Ok(out) => {
                        let text = done(&out);
                        this.file_job_end(text, out.failed.into_iter().chain(skipped).collect(), cx);
                    }
                    Err(e) => this.file_job_fail(e, cx),
                }
            });
        })
        .detach();
    }

    fn deploy_compare(&mut self, cfg: Config, sub: String, window: &mut Window, cx: &mut Context<Self>) {
        self.save_all(cx);
        let (root, place) = (self.root.clone(), cfg.place());
        let local = self.root.join(&sub);
        let title = trf("{folder} ↔ server", &[("folder", &folder_name(&local))]);
        let names = [if sub.is_empty() { place.clone() } else { join(&place, &sub) }, if sub.is_empty() { tr("Project").into() } else { sub.clone() }];
        let sides = Sides::Server { place: place.clone(), sub: sub.clone() };
        let compare: CompareFn = Arc::new(move |ask, p| compare_with_server(&root, &sub, &place, ask, p));
        self.open_folder_view(title, sides, names, compare, window, cx);
    }

    /// The configuration for a comparison's action, when it is still that of its server.
    fn deploy_same(&mut self, place: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<Config> {
        let cfg = self.deploy_ready(window, cx)?;
        if cfg.place() != place {
            self.show_toast(other_server(), true, cx);
            return None;
        }
        Some(cfg)
    }

    pub(super) fn deploy_open_row(&mut self, place: &str, sub: &str, row: &Row, window: &mut Window, cx: &mut Context<Self>) {
        let here = join(sub, row.on_right());
        if !row.is_file() {
            self.status = tr("Only files can be opened").into();
        } else if row.left.is_none() {
            self.open_file(&self.root.join(here), window, cx);
        } else if let Some(cfg) = self.deploy_same(place, window, cx) {
            self.deploy_diff(cfg, join(sub, &row.path), here, window, cx);
        }
        cx.notify();
    }

    pub(super) fn deploy_copy_rows(&mut self, place: &str, sub: &str, to_right: bool, rows: &[Row], window: &mut Window, cx: &mut Context<Self>) {
        let Some(cfg) = self.deploy_same(place, window, cx) else { return };
        let files = rows.iter().map(|r| (join(sub, if to_right { &r.path } else { r.on_right() }), false)).collect();
        let d = if to_right { Direction::Download } else { Direction::Upload };
        self.deploy_transfer(cfg, d, Files::Chosen(files), true, cx);
    }

    /// Asks with every name, then deletes the files that are still as they were listed.
    pub(super) fn deploy_delete_rows(&mut self, place: &str, sub: &str, rows: &[Row], window: &mut Window, cx: &mut Context<Self>) {
        let Some(cfg) = self.deploy_same(place, window, cx) else { return };
        if self.file_job_taken() {
            return self.file_job_show(cx);
        }
        let files: Vec<(String, Stamp)> = rows
            .iter()
            .filter_map(|r| r.left.as_ref().map(|e| (join(sub, &r.path), Stamp { size: e.size, mtime: e.mtime.div_euclid(1000) })))
            .collect();
        let n = files.len();
        let here = |r: &Row| if r.right.is_some() { tr("You have this file here") } else { tr("Only on the server") };
        let q = Question {
            title: tr("Delete on Server").into(),
            text: trf("Files to delete from {place}: {n}.", &[("n", &n.to_string()), ("place", place)]),
            warning: Some(tr("They cannot be brought back from here.").into()),
            files: rows.iter().map(|r| FileLine { path: join(sub, &r.path), note: here(r).into(), warn: r.right.is_none() }).collect(),
            button: tr("Delete on Server"),
            danger: true,
        };
        let go = move |this: &mut Self, cx: &mut Context<Self>| {
            let title = trf("Deleting on {host}", &[("host", &cfg.host)]);
            let work = move |s: &mut Server, m: &mut Memory, p: &Progress| s.delete(&files, m, p);
            let done = move |o: &Outcome| trf("Deleted on the server: {n} of {total}", &[("n", &o.done.to_string()), ("total", &n.to_string())]);
            this.deploy_job(cfg, title, n, None, work, done, Vec::new(), Vec::new(), cx);
        };
        self.file_job_ask(q, go, cx);
    }

    /// The file on the server (left) against the one here (right, editable).
    fn deploy_diff(&mut self, cfg: Config, there: String, here: String, window: &mut Window, cx: &mut Context<Self>) {
        self.save_all(cx);
        self.status = trf("Reading {file} from {host}…", &[("file", &there), ("host", &cfg.host)]);
        cx.notify();
        let label = join(&cfg.place(), &there);
        let name = folder_name(Path::new(&there));
        let task = cx.background_executor().spawn(async move {
            let bytes = Server::connect(&cfg, &Arc::new(Progress::default()))?.read(&there, MAX_DIFF)?;
            String::from_utf8(bytes).map(|t| t.replace("\r\n", "\n")).map_err(|_| trf("{file} is a binary file", &[("file", &there)]))
        });
        let path = self.root.join(&here);
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.status.clear();
                let title = trf("{file} ↔ server", &[("file", &name)]);
                match res {
                    Err(e) => this.show_toast(e, true, cx),
                    Ok(left) if path.is_file() => this.diff_with_file(title, label, left, path, window, cx),
                    Ok(left) => {
                        let view = cx.new(|cx| DiffView::new(title, None, label, &left, tr("Not here").into(), "", cx));
                        this.open_diff(view, window, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Upload on save: the saved files wait for their turn and go without a window.
    pub(super) fn deploy_files_saved(&mut self, saved: &[PathBuf], cx: &mut Context<Self>) {
        if saved.is_empty() || platform::trust::restricted() || !self.deploy_config().is_some_and(|c| c.upload_on_save) {
            return;
        }
        let root = self.root.clone();
        self.deploy.saved.extend(saved.iter().filter_map(|p| project::rel_path(&root, p)));
        self.deploy_saved_next(cx);
    }

    /// Uploads the files that wait, unless another job has the server now.
    pub(super) fn deploy_saved_next(&mut self, cx: &mut Context<Self>) {
        if self.deploy.saved.is_empty() || self.file_job_taken() {
            return;
        }
        let files = std::mem::take(&mut self.deploy.saved);
        let Some(cfg) = self.deploy_config().cloned() else { return };
        let title = trf("Uploading to {host}", &[("host", &cfg.host)]);
        let Some(progress) = self.file_job_start(title, 0, false, cx) else { return };
        let root = self.root.clone();
        let task = cx.background_executor().spawn(async move { upload_saved(&root, &cfg, files, &progress) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                let cancelled = this.file_job_cancelled();
                this.file_job_clear();
                match res {
                    _ if cancelled => {}
                    Ok(None) => this.deploy.save_failed = false,
                    Ok(Some(text)) => {
                        this.deploy.save_failed = false;
                        this.status = text;
                    }
                    Err(e) => {
                        let e = trf("Not uploaded on save: {error}", &[("error", &e)]);
                        // Without a network every save would show the same balloon.
                        if std::mem::replace(&mut this.deploy.save_failed, true) {
                            this.status = e;
                        } else {
                            this.show_toast(e, true, cx);
                        }
                    }
                }
                this.deploy_saved_next(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Tools › Deployment, also in the right-click menus once the project has a server. `editor`:
    /// it is about the open file.
    pub(super) fn deploy_menu(&self, editor: bool) -> Entry {
        let cfg = self.deploy_config();
        let item = |label: &str, a: Action| self.action_entry(label, a, true, editor);
        let named = |a: Action, label: &'static str| match cfg {
            Some(c) => item(&trf(label, &[("place", &c.host)]), a),
            None => item(tr(a.info().title), a),
        };
        let plain = |a: Action| item(tr(a.info().title), a);
        let automatic = tr(Action::AutomaticUpload.info().title);
        let automatic = if cfg.is_some_and(|c| c.upload_on_save) { format!("✓ {automatic}") } else { automatic.to_string() };
        let entries = vec![
            named(Action::UploadToServer, mark("Upload to {place}")),
            named(Action::DownloadFromServer, mark("Download from {place}")),
            named(Action::CompareWithServer, mark("Compare with Deployed Version on {place}")),
            named(Action::SyncWithServer, mark("Sync with Deployed to {place}…")),
            Entry::Separator,
            plain(Action::UploadChangedFiles),
            plain(Action::DownloadChangedFiles),
            Entry::Separator,
            item(&automatic, Action::AutomaticUpload),
            plain(Action::BrowseRemoteHost),
            item(tr("Configuration…"), Action::DeploymentConfiguration),
        ];
        Entry::Submenu { label: tr("Deployment").into(), entries }
    }
}

/// What is said about the saved files; None when none of them belongs on the server.
fn upload_saved(root: &Path, cfg: &Config, files: BTreeSet<String>, progress: &Arc<Progress>) -> Result<Option<String>, String> {
    let ignore = Ignore::excluded_in(&[root], root).with_patterns(&cfg.excluded, "");
    let files: Vec<String> = files.into_iter().filter(|f| !ignore.skips_path(f, false)).collect();
    if files.is_empty() {
        return Ok(None);
    }
    let mut memory = Memory::load(root, cfg);
    let mut server = Server::connect(cfg, progress)?;
    let mut plan = server.plan(Direction::Upload, root, &files, &mut memory, progress)?;
    // Nobody is asked here, so nothing unseen is overwritten.
    let unseen: Vec<String> = plan.items.iter().filter(|i| i.status.is_surprise()).map(|i| i.rel.clone()).collect();
    plan.items.retain(|i| matches!(i.status, Status::New | Status::Update));
    let out = server.upload(root, &plan.items, &mut memory, progress);
    memory.save(root).map_err(|e| cannot_remember(&e))?;
    if let Some((f, e)) = out.failed.first().or(plan.blocked.first()) {
        return Err(format!("{f}: {e}"));
    }
    if let Some(f) = unseen.first() {
        return Err(trf("{file} on the server did not come from here or changed there. Tools › Deployment › Upload shows what it would overwrite.", &[("file", f)]));
    }
    if out.done == 0 {
        return Ok(None);
    }
    Ok(Some(trf("Saved files uploaded to {place}: {n}", &[("n", &out.done.to_string()), ("place", &cfg.place())])))
}
