//! Tools › Deployment › Browse Remote Host: the tree of the server's files
//! (`crate::remote_view`), its menu, and what the workspace does with them: opening a file as a
//! local copy that goes back when it is saved, uploads, downloads and deleting. Nothing on the
//! server is overwritten or deleted without a question that names it.

use super::file_job_ui::{FileLine, Question};
use super::folder_picker_ui::Purpose;
use super::menu_ui::{Entry, MenuFn};
use super::{Tab, Workspace};
use crate::remote_view::{Prompt, RemoteEvent, RemoteView};
use compare::Progress;
use deploy::browse::{self, Moved};
use deploy::copies::{self, Copy, Sent};
use deploy::{Config, Direction, Outcome, Server};
use gpui::prelude::*;
use gpui::{Context, Entity, PathPromptOptions, Window};
use i18n::{mark, tr, trf};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

/// Files above this size are downloaded, not opened.
const MAX_OPEN: u64 = 20 * 1024 * 1024;

#[derive(Default)]
pub struct RemoteFiles {
    /// The copies that are being sent; true: saved once more since.
    sending: HashMap<PathBuf, bool>,
    /// The folders a folder dialog was opened for: what is downloaded, or where to upload.
    chosen: Option<(Entity<RemoteView>, Vec<String>)>,
}

impl Workspace {
    pub(super) fn remote_view(&self) -> Option<Entity<RemoteView>> {
        self.all_tabs().find_map(|t| if let Tab::Remote(v) = t { Some(v.clone()) } else { None })
    }

    pub(super) fn browse_remote(&mut self, cfg: Config, window: &mut Window, cx: &mut Context<Self>) {
        let same = self.tabs.iter().position(|t| matches!(t, Tab::Remote(v) if v.read(cx).cfg.place() == cfg.place()));
        match same {
            Some(i) => self.active = Some(i),
            None => {
                // Copies that the server has as they are and nobody has open.
                let (root, open) = (self.root.clone(), self.editors().filter_map(|e| e.read(cx).path.clone()).collect::<Vec<_>>());
                cx.background_executor().spawn(async move { copies::clean(&root, &open) }).detach();
                let view = cx.new(|cx| RemoteView::new(cfg, cx));
                cx.subscribe_in(&view, window, Self::remote_event).detach();
                self.add_tab(Tab::Remote(view));
            }
        }
        self.focus_editor(window, cx);
        cx.notify();
    }

    fn remote_event(&mut self, view: &Entity<RemoteView>, ev: &RemoteEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            RemoteEvent::Open(path) => self.remote_open(view.read(cx).cfg.host.clone(), path.clone(), window, cx),
            RemoteEvent::Menu(at) => {
                let entries = self.remote_menu(view, cx);
                self.open_menu(*at, entries, cx);
            }
            RemoteEvent::Delete(paths) => self.remote_delete(view.clone(), paths.clone(), cx),
        }
    }

    pub(super) fn remote_menu(&self, view: &Entity<RemoteView>, cx: &gpui::App) -> Vec<Entry> {
        let v = view.read(cx);
        let (single, selection, ready) = (v.single(), v.selection(), v.is_ready());
        let some = !selection.is_empty();
        let item = |label: &'static str, shortcut: &str, enabled: bool, run: MenuFn| Entry::Item { label: tr(label).into(), shortcut: shortcut.into(), enabled, run };
        let on = |f: fn(&mut RemoteView, &mut Window, &mut Context<RemoteView>)| -> MenuFn {
            let view = view.clone();
            Rc::new(move |_, window, cx| view.update(cx, |v, cx| f(v, window, cx)))
        };
        let with = |f: fn(&mut Workspace, Entity<RemoteView>, &mut Window, &mut Context<Workspace>)| -> MenuFn {
            let view = view.clone();
            Rc::new(move |this, window, cx| f(this, view.clone(), window, cx))
        };
        vec![
            item(mark("Open"), "Enter", single.is_some(), on(|v, _, cx| v.enter(cx))),
            Entry::Separator,
            item(mark("New File…"), "", ready, on(|v, window, cx| v.start(Prompt::NewFile(v.folder()), window, cx))),
            item(mark("New Folder…"), "", ready, on(|v, window, cx| v.start(Prompt::NewFolder(v.folder()), window, cx))),
            Entry::Separator,
            item(mark("Upload Files Here…"), "", ready, with(|this, v, window, cx| this.remote_choose_files(v, window, cx))),
            item(mark("Upload Folder Here…"), "", ready, with(|this, v, window, cx| {
                this.remote_files.chosen = Some((v.clone(), vec![v.read(cx).folder()]));
                this.choose_folder(Purpose::RemoteUpload, None, window, cx);
            })),
            item(mark("Download to…"), "", some, with(|this, v, window, cx| {
                this.remote_files.chosen = Some((v.clone(), v.read(cx).selection()));
                this.choose_folder(Purpose::RemoteDownload, None, window, cx);
            })),
            Entry::Separator,
            item(mark("Rename…"), "F2", single.is_some(), on(|v, window, cx| {
                if let Some((p, _)) = v.single() {
                    v.start(Prompt::Rename(p), window, cx);
                }
            })),
            item(mark("Permissions…"), "", some, on(|v, window, cx| v.start(Prompt::Permissions(v.selection()), window, cx))),
            item(mark("Delete…"), "Delete", some, with(|this, v, _, cx| {
                let paths = v.read(cx).selection();
                this.remote_delete(v, paths, cx);
            })),
            Entry::Separator,
            item(mark("Copy Path"), "", some, with(|this, v, _, cx| {
                let text = v.read(cx).selection().join("\n");
                this.status = trf("Copied {expression}", &[("expression", &text)]);
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            })),
            item(mark("Refresh"), "F5", true, on(|v, _, cx| v.refresh(cx))),
        ]
    }

    // --- A file in the editor ----------------------------------------------------------

    pub(super) fn remote_open(&mut self, host: String, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.status = trf("Reading {file} from {host}…", &[("file", &path), ("host", &host)]);
        cx.notify();
        let root = self.root.clone();
        let cfg = self.remote_view().map(|v| v.read(cx).cfg.clone()).filter(|c| c.host == host).unwrap_or(Config { host: host.clone(), folder: "/".into(), ..Config::default() });
        let task = cx.background_executor().spawn(async move {
            let progress = Arc::new(Progress::default());
            let mut server = Server::connect(&cfg, &progress)?;
            copies::open(&mut server, &root, &host, &path, MAX_OPEN, &progress)
        });
        cx.spawn_in(window, async move |this, cx| {
            let res = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.status.clear();
                match res {
                    Err(e) => this.show_toast(e, true, cx),
                    Ok(copy) => {
                        this.open_file(&copy.file, window, cx);
                        this.focus_editor(window, cx);
                        this.status = match copy.is_unsent() {
                            true => trf("{file} has changes that are not on the server: save it to send them", &[("file", &copy.place())]),
                            false => trf("{file}: saving sends it to the server", &[("file", &copy.place())]),
                        };
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Saved copies of the server's files go back there.
    pub(super) fn remote_files_saved(&mut self, saved: &[PathBuf], cx: &mut Context<Self>) {
        for file in saved {
            if let Some(copy) = Copy::of(&self.root, file) {
                self.remote_send(copy, false, cx);
            }
        }
    }

    fn remote_send(&mut self, mut copy: Copy, force: bool, cx: &mut Context<Self>) {
        // Leaving restricted mode sends it with the next save.
        if !self.require_trust(cx) {
            return;
        }
        if let Some(again) = self.remote_files.sending.get_mut(&copy.file) {
            *again = true;
            return;
        }
        self.remote_files.sending.insert(copy.file.clone(), false);
        self.status = trf("Saving to {place}…", &[("place", &copy.place())]);
        let task = cx.background_executor().spawn(async move {
            let progress = Arc::new(Progress::default());
            let sent = copy.connect(&progress).and_then(|mut s| copy.send(&mut s, force, &progress));
            (copy, sent)
        });
        cx.spawn(async move |this, cx| {
            let (copy, sent) = task.await;
            let _ = this.update(cx, |this, cx| {
                let again = this.remote_files.sending.remove(&copy.file) == Some(true);
                let place = copy.place();
                match sent {
                    // The newer text goes after it; what failed because of it is not worth a word.
                    _ if again => {}
                    Ok(Sent::Nothing) => this.status.clear(),
                    Ok(Sent::Done) => this.status = trf("Saved to {place}", &[("place", &place)]),
                    Ok(Sent::Changed) => return this.remote_ask_over(copy, cx),
                    Err(e) => {
                        this.status = trf("Not saved to the server: {error}", &[("error", &e)]);
                        this.show_toast(trf("{place} was not saved to the server; your text is kept here and goes with the next save. {error}", &[("place", &place), ("error", &e)]), true, cx);
                    }
                }
                if again {
                    this.remote_files_saved(std::slice::from_ref(&copy.file), cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Someone else changed the file, or it is gone.
    fn remote_ask_over(&mut self, copy: Copy, cx: &mut Context<Self>) {
        let place = copy.place();
        if self.file_job_taken() {
            let text = trf("{place} changed on the server since you opened it, and was not overwritten. Save it again to decide.", &[("place", &place)]);
            return self.show_toast(text, true, cx);
        }
        let q = Question {
            title: tr("The File on the Server Changed").into(),
            text: trf("{place} is no longer as you opened it. Nothing was written there.", &[("place", &place)]),
            warning: Some(tr("Overwriting it loses the changes that were made there.").into()),
            files: vec![FileLine { path: place, note: tr("Changed or deleted on the server").into(), warn: true }],
            button: tr("Overwrite"),
            danger: true,
        };
        self.file_job_ask(q, move |this, cx| this.remote_send(copy, true, cx), cx);
    }

    // --- Copying and deleting ------------------------------------------------------------

    fn remote_choose_files(&mut self, view: Entity<RemoteView>, window: &mut Window, cx: &mut Context<Self>) {
        let dir = view.read(cx).folder();
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some(tr("Upload").into()) });
        cx.spawn_in(window, async move |this, cx| {
            let res = rx.await;
            let _ = this.update(cx, |this, cx| match res {
                Ok(Ok(Some(paths))) => this.remote_upload(view, paths, dir, cx),
                Ok(Ok(None)) => {}
                Ok(Err(_)) | Err(_) => this.show_toast(tr("This system has no file dialog: use Upload Folder Here…").into(), true, cx),
            });
        })
        .detach();
    }

    /// The folder dialog of Upload Folder Here… or Download to… has its answer.
    pub(super) fn remote_folder_chosen(&mut self, upload: bool, dir: PathBuf, cx: &mut Context<Self>) {
        let Some((view, paths)) = self.remote_files.chosen.take() else { return };
        if upload {
            let to = paths.into_iter().next().unwrap_or_default();
            self.remote_upload(view, vec![dir], to, cx);
        } else {
            self.remote_download(view, paths, dir, cx);
        }
    }

    pub(super) fn remote_upload(&mut self, view: Entity<RemoteView>, from: Vec<PathBuf>, dir: String, cx: &mut Context<Self>) {
        self.save_all(cx);
        let to = dir.clone();
        self.remote_copy(view, Direction::Upload, dir, move |s, p| s.plan_send(&from, &to, p), cx);
    }

    pub(super) fn remote_download(&mut self, view: Entity<RemoteView>, paths: Vec<String>, into: PathBuf, cx: &mut Context<Self>) {
        let place = into.display().to_string();
        self.remote_copy(view, Direction::Download, place, move |s, p| s.plan_fetch(&paths, &into, p), cx);
    }

    /// Finds out what would be overwritten, asks if anything is, and copies.
    fn remote_copy(
        &mut self,
        view: Entity<RemoteView>,
        d: Direction,
        to: String,
        plan: impl FnOnce(&mut Server, &Progress) -> Result<browse::Moves, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let cfg = view.read(cx).cfg.clone();
        let title = trf("Comparing with {host}", &[("host", &cfg.host)]);
        let Some(progress) = self.file_job_start(title, 0, true, cx) else { return };
        let c = cfg.clone();
        let task = cx.background_executor().spawn(async move {
            let mut server = Server::connect(&c, &progress)?;
            plan(&mut server, &progress).map(|moves| (server, moves))
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                let (server, (moves, blocked)) = match res {
                    Ok(_) if this.file_job_cancelled() => return this.file_job_fail(String::new(), cx),
                    Ok(r) => r,
                    Err(e) => return this.file_job_fail(e, cx),
                };
                if moves.is_empty() {
                    return this.file_job_end(tr("Nothing was transferred").into(), blocked, cx);
                }
                let over: Vec<&Moved> = moves.iter().filter(|m| m.over.is_some()).collect();
                if over.is_empty() {
                    return this.remote_run(view, cfg, d, moves, blocked, Some(server), cx);
                }
                let files = over.iter().map(|m| FileLine { path: if d == Direction::Upload { m.remote.clone() } else { m.local.display().to_string() }, note: tr("Overwrites the file there").into(), warn: true });
                let args = [("n", moves.len().to_string()), ("over", over.len().to_string()), ("place", to)];
                let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
                let q = Question {
                    title: if d == Direction::Upload { tr("Overwrite Files on the Server").into() } else { tr("Overwrite Files Here").into() },
                    text: trf("Files to copy to {place}: {n}. Already there and overwritten: {over}.", &args),
                    warning: None,
                    files: files.collect(),
                    button: tr("Overwrite"),
                    danger: true,
                };
                // The question may stay open for long: the connection does not.
                drop(server);
                this.file_job_ask(q, move |this, cx| this.remote_run(view, cfg, d, moves, blocked, None, cx), cx);
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn remote_run(&mut self, view: Entity<RemoteView>, cfg: Config, d: Direction, moves: Vec<Moved>, blocked: Vec<(String, String)>, server: Option<Server>, cx: &mut Context<Self>) {
        let total = moves.len();
        let host = cfg.host.clone();
        let title = match d {
            Direction::Upload => trf("Uploading to {host}", &[("host", &host)]),
            Direction::Download => trf("Downloading from {host}", &[("host", &host)]),
        };
        let written: Vec<PathBuf> = if d == Direction::Download { moves.iter().map(|m| m.local.clone()).collect() } else { Vec::new() };
        let done = move |o: &Outcome| {
            let args = [("n", o.done.to_string()), ("total", total.to_string()), ("size", crate::file_open::size_label(o.bytes))];
            let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
            match d {
                Direction::Upload => trf("Uploaded: {n} of {total} ({size})", &args),
                Direction::Download => trf("Downloaded: {n} of {total} ({size})", &args),
            }
        };
        self.remote_job(view, cfg, title, total, server, move |s, p| s.copy(d, &moves, p), done, blocked, written, cx);
    }

    /// Counts what is in the folders, asks with the names, deletes.
    fn remote_delete(&mut self, view: Entity<RemoteView>, paths: Vec<String>, cx: &mut Context<Self>) {
        let cfg = view.read(cx).cfg.clone();
        let title = trf("Comparing with {host}", &[("host", &cfg.host)]);
        let Some(progress) = self.file_job_start(title, 0, true, cx) else { return };
        let (c, list) = (cfg.clone(), paths.clone());
        let task = cx.background_executor().spawn(async move { Server::connect(&c, &progress)?.count(&list, &progress) });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                let counts = match res {
                    Ok(_) if this.file_job_cancelled() => return this.file_job_fail(String::new(), cx),
                    Ok(c) => c,
                    Err(e) => return this.file_job_fail(e, cx),
                };
                let note = |c: &Option<usize>| match c {
                    Some(0) => String::new(),
                    Some(n) => trf("with files and folders in it: {n}", &[("n", &n.to_string())]),
                    None => tr("A folder in it cannot be read").into(),
                };
                let files = paths.iter().zip(&counts).map(|(p, c)| FileLine { path: p.clone(), note: note(c), warn: *c != Some(0) }).collect();
                let q = Question {
                    title: tr("Delete on Server").into(),
                    text: trf("To delete on {place}: {n}.", &[("n", &paths.len().to_string()), ("place", &cfg.host)]),
                    warning: Some(tr("They cannot be brought back from here.").into()),
                    files,
                    button: tr("Delete on Server"),
                    danger: true,
                };
                let go = move |this: &mut Self, cx: &mut Context<Self>| {
                    let (title, total) = (trf("Deleting on {host}", &[("host", &cfg.host)]), paths.len());
                    let done = move |o: &Outcome| trf("Deleted on the server: {n} of {total}", &[("n", &o.done.to_string()), ("total", &total.to_string())]);
                    this.remote_job(view, cfg, title, 0, None, move |s, p| s.delete_all(&paths, p), done, Vec::new(), Vec::new(), cx);
                };
                this.file_job_ask(q, go, cx);
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn remote_job(
        &mut self,
        view: Entity<RemoteView>,
        cfg: Config,
        title: String,
        total: usize,
        server: Option<Server>,
        work: impl FnOnce(&mut Server, &Progress) -> Outcome + Send + 'static,
        done: impl FnOnce(&Outcome) -> String + 'static,
        blocked: Vec<(String, String)>,
        written: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let Some(progress) = self.file_job_continue(title, total, cx) else { return };
        let task = cx.background_executor().spawn(async move {
            let mut server = match server {
                Some(s) => s,
                None => Server::connect(&cfg, &progress)?,
            };
            Ok::<_, String>(work(&mut server, &progress))
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |this, cx| {
                this.files_changed_on_disk(&written, cx);
                match res {
                    Ok(out) => {
                        let text = done(&out);
                        this.file_job_end(text, out.failed.into_iter().chain(blocked).collect(), cx);
                    }
                    Err(e) => this.file_job_fail(e, cx),
                }
                view.update(cx, |v, cx| v.refresh(cx));
            });
        })
        .detach();
    }
}
