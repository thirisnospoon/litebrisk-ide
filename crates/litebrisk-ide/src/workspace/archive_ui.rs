//! Archives in the workspace: the tab of one (`archive_view.rs`), an entry in a read-only
//! editor, an entry written to a place the user picks.

use super::{Tab, Workspace};
use crate::archive_view::{say, ArchiveEvent, ArchiveView};
use crate::editor::Editor;
use gpui::{AppContext as _, Context, Focusable as _, Window};
use i18n::{tr, trf};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use text::encoding::{self, Decoded};

/// The largest entry shown as text.
const MAX_SHOWN: u64 = 16 << 20;
/// The largest entry written out alone.
const MAX_WRITTEN: u64 = 32 << 30;

impl Workspace {
    pub(super) fn open_archive(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        match self.tabs.iter().position(|t| matches!(t, Tab::Archive(v) if v.read(cx).path == path)) {
            Some(i) => self.active = Some(i),
            None => {
                let v = cx.new(|cx| ArchiveView::new(path.to_path_buf(), cx));
                cx.subscribe_in(&v, window, |this, v, e: &ArchiveEvent, window, cx| {
                    let archive = v.read(cx).path.clone();
                    match e {
                        ArchiveEvent::Open { at, name, line } => this.open_archive_entry(archive, *at, name.clone(), *line, window, cx),
                        ArchiveEvent::Extract { at, name } => this.extract_archive_entry(archive, *at, name, cx),
                        ArchiveEvent::ExtractAll => this.offer_extract(&archive, cx),
                    }
                })
                .detach();
                self.add_tab(Tab::Archive(v));
                self.enforce_tab_limit(window, cx);
            }
        }
        if let Some(t) = self.active.and_then(|i| self.tabs.get(i)) {
            let f = t.focus(cx);
            window.focus(&f);
        }
        cx.notify();
    }

    fn open_archive_entry(&mut self, archive: PathBuf, at: usize, name: String, line: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let short = name.rsplit('/').next().unwrap_or(&name).to_string();
        self.status = trf("Reading {file}…", &[("file", &short)]);
        let from = archive.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let task = cx.background_executor().spawn(async move {
            let bytes = archive::read(&archive, at, MAX_SHOWN, &AtomicBool::new(false)).map_err(|e| say(&e))?;
            match encoding::decode(&bytes, encoding::system_legacy()) {
                Decoded::Text { text, encoding, .. } => Ok((text, encoding)),
                Decoded::Binary => Err(tr("It is not text: Extract File… writes it to a file").to_string()),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let read = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.status = String::new();
                match read {
                    Ok((text, encoding)) => {
                        let ed = cx.new(|cx| {
                            let mut e = Editor::scratch(&text, cx);
                            e.set_language(syntax::Lang::from_path(Path::new(&short)));
                            e.title_override = Some(format!("{short} ({from})"));
                            e.buffer.read_only = true;
                            e.show_encoding(encoding);
                            e
                        });
                        window.focus(&ed.focus_handle(cx));
                        if let Some(l) = line {
                            ed.update(cx, |e, cx| e.select_on_line(l, 0..0, cx));
                        }
                        this.status = trf("{file} is read from the archive and cannot be changed there", &[("file", &short)]);
                        this.add_tab(Tab::Editor(ed));
                    }
                    Err(why) => this.show_toast(trf("Cannot open {file}: {error}", &[("file", &short), ("error", &why)]), true, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn extract_archive_entry(&mut self, archive: PathBuf, at: usize, name: &str, cx: &mut Context<Self>) {
        let dir = archive.parent().unwrap_or(&self.root).to_path_buf();
        let rx = cx.prompt_for_new_path(&dir, Some(&archive::file_name(name)));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(to))) = rx.await {
                let _ = this.update(cx, |this, cx| this.write_archive_entry(archive, at, to, cx));
            }
        })
        .detach();
    }

    pub(super) fn write_archive_entry(&mut self, archive: PathBuf, at: usize, to: PathBuf, cx: &mut Context<Self>) {
        let name = to.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.status = trf("Extracting {file}…", &[("file", &name)]);
        let file = to.clone();
        let task = cx.background_executor().spawn(async move {
            // Beside its place first: what fails half-way leaves nothing, and an older file of
            // the name stays whole until then.
            let part = file.with_file_name(format!(".{}.part", std::process::id()));
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&part).map_err(|e| e.to_string())?;
            let done = archive::copy(&archive, at, MAX_WRITTEN, &mut f, &AtomicBool::new(false)).map_err(|e| say(&e));
            let done = done.and_then(|_| f.sync_all().map_err(|e| e.to_string()));
            drop(f);
            let done = done.and_then(|()| platform::fs::replace_atomic(&part, &file).map_err(|e| e.to_string()));
            if done.is_err() {
                let _ = std::fs::remove_file(&part);
            }
            done
        });
        cx.spawn(async move |this, cx| {
            let done = task.await;
            let _ = this.update(cx, |this, cx| {
                match done {
                    Ok(()) => {
                        if let Some(parent) = to.parent().and_then(|p| this.tree.find(p)) {
                            this.tree.reload(parent);
                        }
                        this.status = trf("Extracted {file}", &[("file", &to.display().to_string())]);
                    }
                    Err(e) => {
                        this.status = String::new();
                        this.show_toast(trf("Cannot extract {file}: {error}", &[("file", &name), ("error", &e)]), true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
