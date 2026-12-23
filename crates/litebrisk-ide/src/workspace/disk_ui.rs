//! Keeping the window in step with the disk: open files changed by other programs reload (or
//! show a conflict banner when they have unsaved edits), deleted files close their tabs, and
//! expanded Project view folders pick up added and removed files. Polling, about every 1.5 s:
//! one metadata call per open file and per expanded folder, made off the UI thread together
//! with the re-read of the folders that changed (an `npm install` or a `git checkout` can put
//! tens of thousands of files in one folder); the UI thread only applies the result. While the
//! window is inactive the poll runs about every 10 s, and once right away when it is activated.
//! The same poll watches the Python tool configs (`pyproject.toml`, `ruff.toml`, `ty.toml`) in
//! the project root and the folders of open Python files: when one appears, changes or goes,
//! ty is told and open files are checked again, so the new rules apply without reopening.

use super::Workspace;
use crate::document_view::DocumentView;
use crate::editor::{DiskCheck, Editor};
use crate::translations_view::TranslationsView;
use gpui::{Context, Entity, Window};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

pub const POLL: Duration = Duration::from_millis(1500);
/// The poll period while the window is inactive.
const POLL_INACTIVE: Duration = Duration::from_secs(10);

/// Last seen modification time of each expanded folder, and when Litebrisk IDE last saved files.
#[derive(Default)]
pub struct DirStamps(HashMap<PathBuf, Option<SystemTime>>, Option<Instant>, ConfigStamps);

/// Files whose change alters what Ruff and ty report.
const PY_CONFIGS: [&str; 4] = ["pyproject.toml", "ruff.toml", ".ruff.toml", "ty.toml"];

/// Last seen stamp of each watched config file (None: absent).
type ConfigStamps = HashMap<PathBuf, Option<FileStamp>>;

impl DirStamps {
    /// Files were saved (and Git refreshed for them). A save through a temporary file changes
    /// its folder's time, which the next poll sees.
    pub(super) fn saved(&mut self) {
        self.1 = Some(Instant::now());
    }

    fn saved_recently(&self) -> bool {
        self.1.is_some_and(|t| t.elapsed() < POLL * 2)
    }
}

fn dir_mtime(p: &std::path::Path) -> Option<SystemTime> {
    std::fs::metadata(p).ok()?.modified().ok()
}

/// A file's modification time and length.
type FileStamp = (SystemTime, u64);

fn file_stamp(p: &std::path::Path) -> Option<FileStamp> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// What the UI thread hands the background poll: open files and expanded folders.
struct Snapshot {
    editors: Vec<(Entity<Editor>, PathBuf)>,
    documents: Vec<(Entity<DocumentView>, PathBuf)>,
    /// The table of translations on screen and its files.
    translations: Option<(Entity<TranslationsView>, Vec<PathBuf>)>,
    dirs: Vec<PathBuf>,
    stamps: HashMap<PathBuf, Option<SystemTime>>,
    /// Python tool configs to stamp.
    configs: Vec<PathBuf>,
    /// Re-read every expanded folder whether its time changed or not (Reload All from Disk:
    /// some file systems and tools leave the folder's time alone).
    all_dirs: bool,
}

/// What the background poll hands back.
struct Polled {
    editors: Vec<(Entity<Editor>, Option<FileStamp>)>,
    documents: Vec<(Entity<DocumentView>, Option<FileStamp>)>,
    translations: Option<(Entity<TranslationsView>, Vec<Option<FileStamp>>)>,
    stamps: HashMap<PathBuf, Option<SystemTime>>,
    /// Changed folders with their fresh listings, shallowest first.
    changed: Vec<(PathBuf, Vec<project::Entry>)>,
    configs: ConfigStamps,
}

impl Snapshot {
    fn poll(self) -> Polled {
        let editors = self.editors.into_iter().map(|(e, p)| (e, file_stamp(&p))).collect();
        let documents = self.documents.into_iter().map(|(d, p)| (d, file_stamp(&p))).collect();
        let translations = self.translations.map(|(v, files)| (v, files.iter().map(|p| file_stamp(p)).collect()));
        let mut stamps = HashMap::with_capacity(self.dirs.len());
        let mut changed: Vec<PathBuf> = Vec::new();
        for p in &self.dirs {
            let now = dir_mtime(p);
            if self.all_dirs || matches!(self.stamps.get(p), Some(old) if *old != now) {
                changed.push(p.clone());
            }
            stamps.insert(p.clone(), now);
        }
        changed.sort_by_key(|p| p.components().count());
        let changed = changed
            .into_iter()
            .map(|d| {
                let e = project::read_entries(&d);
                (d, e)
            })
            .collect();
        let configs = self.configs.into_iter().map(|p| {
            let st = file_stamp(&p);
            (p, st)
        });
        Polled { editors, documents, translations, stamps, changed, configs: configs.collect() }
    }
}

impl Workspace {
    pub(super) fn start_disk_poll(&self, window: &mut Window, cx: &mut Context<Self>) {
        let bg = cx.background_executor().clone();
        // Smokes drive a window that often does not have the focus; they expect the 1.5 s poll.
        let smoke = crate::smoke::active();
        cx.spawn_in(window, async move |this, cx| {
            let mut last = Instant::now();
            // The first look is what the next ones compare with: it does not wait longer.
            let mut pause = POLL;
            loop {
                bg.timer(pause).await;
                pause = super::power_ui::disk_pause(POLL);
                let Ok(active) = this.update_in(cx, |_, window, _| window.is_window_active()) else { break };
                if !active && !smoke && last.elapsed() < POLL_INACTIVE {
                    continue;
                }
                last = Instant::now();
                let Ok(snap) = this.update(cx, |this, cx| this.disk_snapshot(cx)) else { break };
                let polled = bg.spawn(async move { snap.poll() }).await;
                if this.update_in(cx, |this, window, cx| this.apply_disk_poll(polled, window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Files were saved (`save_all` refreshes Git for them). The folder-time change a save makes
    /// does not rescan the file list, so a saved ignore file does.
    pub(super) fn disk_files_saved(&mut self, saved: &[PathBuf], cx: &mut Context<Self>) {
        if saved.is_empty() {
            return;
        }
        self.dir_stamps.saved();
        if saved.iter().any(|p| p.file_name().is_some_and(|n| n == ".gitignore" || n == ".ignore")) {
            self.reindex_files(cx);
        }
    }

    /// One poll now (the window was activated), besides the periodic one.
    pub(super) fn poll_disk_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snap = self.disk_snapshot(cx);
        let bg = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let polled = bg.spawn(async move { snap.poll() }).await;
            let _ = this.update_in(cx, |this, window, cx| this.apply_disk_poll(polled, window, cx));
        })
        .detach();
    }

    fn disk_snapshot(&mut self, cx: &mut Context<Self>) -> Snapshot {
        // Live diffs' own editors too: a file changed under one gets its banner in the diff.
        let editors = self.file_editors(cx).into_iter().filter_map(|e| Some((e.clone(), e.read(cx).path.clone()?))).collect();
        let documents = self.documents().map(|d| (d.clone(), d.read(cx).path.clone())).collect();
        let dirs = self.tree.expanded_dirs().into_iter().map(|i| self.tree.nodes[i].path.clone()).collect();
        let configs = self.py_config_paths(cx);
        Snapshot { editors, documents, translations: self.translations_on_screen(cx), dirs, stamps: self.dir_stamps.0.clone(), configs, all_dirs: false }
    }

    /// The Python tool configs that apply to open files: in the project root and in each
    /// folder from an open Python file's up to the root (Ruff and ty use the nearest one).
    fn py_config_paths(&self, cx: &Context<Self>) -> Vec<PathBuf> {
        let mut dirs = vec![self.root.clone()];
        for e in self.editors() {
            let e = e.read(cx);
            let Some(p) = e.path.as_deref().filter(|_| e.is_python()) else { continue };
            let mut d = p.parent();
            while let Some(dir) = d.filter(|d| d.starts_with(&self.root) && *d != self.root.as_path()) {
                if !dirs.iter().any(|x| x == dir) {
                    dirs.push(dir.to_path_buf());
                }
                d = dir.parent();
            }
        }
        dirs.iter().flat_map(|d| PY_CONFIGS.iter().map(move |n| d.join(n))).collect()
    }

    /// Configs that appeared, changed or went away since the last poll: tell ty and check the
    /// open files again. The first sight of a config is not a change.
    fn py_configs_polled(&mut self, now: ConfigStamps, cx: &mut Context<Self>) {
        let old = std::mem::take(&mut self.dir_stamps.2);
        let (mut created, mut changed, mut deleted) = (Vec::new(), Vec::new(), Vec::new());
        for (p, st) in &now {
            match (old.get(p), st) {
                (None, _) => {}
                (Some(None), Some(_)) => created.push(p.clone()),
                (Some(Some(_)), None) => deleted.push(p.clone()),
                (Some(Some(a)), Some(b)) if a != b => changed.push(p.clone()),
                _ => {}
            }
        }
        self.dir_stamps.2 = now;
        if created.is_empty() && changed.is_empty() && deleted.is_empty() {
            return;
        }
        if let Some(ty) = self.lsp.ty() {
            ty.files_created_deleted(&created, &deleted);
            ty.files_changed(&changed);
        }
        self.relint_all(cx);
    }

    /// The disk poll has seen the Python tool configs once: from now on their changes count.
    #[cfg(feature = "smoke")]
    pub(super) fn configs_watched(&self) -> bool {
        !self.dir_stamps.2.is_empty()
    }

    /// Reload All from Disk (Ctrl+Alt+Y): the disk poll now, re-reading every expanded folder.
    /// Unsaved edits are kept; a file changed under them gets the conflict banner.
    pub(super) fn reload_all_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snap = Snapshot { all_dirs: true, ..self.disk_snapshot(cx) };
        self.status = i18n::tr("Reloading from disk…").into();
        let bg = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let polled = bg.spawn(async move { snap.poll() }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.apply_disk_poll(polled, window, cx);
                this.status = i18n::tr("Reloaded all files from disk").into();
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_disk_poll(&mut self, polled: Polled, window: &mut Window, cx: &mut Context<Self>) {
        crate::stall::note("disk poll: apply");
        self.diagnostics_refreshed(cx);
        self.poll_big(cx);
        // Open files.
        let mut gone = Vec::new();
        let mut reloaded = false;
        for (e, now) in &polled.editors {
            let r = e.update(cx, |e, cx| {
                let r = e.disk_check_at(*now);
                if r != DiskCheck::Same {
                    cx.notify();
                }
                r
            });
            match r {
                DiskCheck::Deleted => gone.push(e.clone()),
                DiskCheck::Reloaded => reloaded = true,
                DiskCheck::Conflict | DiskCheck::Same => {}
            }
        }
        for (d, now) in &polled.documents {
            d.update(cx, |d, cx| d.disk_check(*now, cx));
        }
        if let Some((v, stamps)) = polled.translations {
            self.translations_polled(&v, stamps, cx);
        }
        // A live diff's own editor stays with its diff.
        gone.retain(|e| self.editors().any(|t| t == e));
        for e in gone {
            let name = e.read(cx).title();
            self.close_editor(&e, window, cx);
            self.status = i18n::trf("{file} was deleted on disk; its tab was closed", &[("file", &name)]);
        }
        if reloaded {
            self.symbols.stale = true;
        }

        self.py_configs_polled(polled.configs, cx);
        // Expanded folders in the Project view, from the listings read in the background (a
        // folder expanded or collapsed meanwhile is read here or skipped).
        self.dir_stamps.0 = polled.stamps;
        let changed = !polled.changed.is_empty();
        if changed {
            // Only folders that gained or lost entries change the file list; a save through a
            // temporary file changes the folder's time alone.
            let mut renamed = Vec::new();
            for (p, entries) in polled.changed {
                if let Some(id) = self.tree.find(&p) {
                    if self.tree.set_entries(id, entries) {
                        renamed.push(p);
                    }
                }
            }
            if !renamed.is_empty() {
                self.reindex_dirs(renamed, cx);
                self.refresh_git(cx);
            } else {
                // Another program may have saved a file the same way.
                self.symbols.stale = true;
                // Litebrisk IDE's own save refreshed Git already.
                if !self.dir_stamps.saved_recently() {
                    self.refresh_git(cx);
                }
            }
        }
        if reloaded || changed {
            cx.notify();
        }
    }
}

impl Workspace {
    /// Smoke check (LITEBRISK_IDE_SMOKE_DISK=1, run on a scratch project): external edits, conflicts,
    /// files appearing in the tree, legacy encodings, binary files.
    #[cfg(feature = "smoke")]
    pub(super) fn disk_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let a = root.join("disk_a.py");
        let _ = std::fs::write(&a, "a = 1\n");
        self.open_file(&a, window, cx);
        let Some(ed) = self.active_editor().cloned() else { return };
        let bg = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let wait = |ms| bg.timer(Duration::from_millis(ms));
            let text = |cx: &mut gpui::AsyncWindowContext| ed.read_with(cx, |e, _| e.buffer.text()).unwrap_or_default();
            wait(300).await;
            let _ = std::fs::write(&a, "a = 2\n");
            wait(2000).await;
            eprintln!("smoke-disk: external write, clean editor -> {:?}", text(cx));

            let _ = ed.update(cx, |e, cx| {
                e.buffer.set_caret(0, false);
                e.buffer.insert("# mine\n");
                cx.notify();
            });
            let _ = std::fs::write(&a, "a = 3  # theirs\n");
            wait(2000).await;
            let conflict = ed.read_with(cx, |e, _| e.disk_conflict.clone()).ok().flatten();
            let _ = this.update(cx, |this, cx| this.save_all(cx));
            let disk = std::fs::read_to_string(&a).unwrap_or_default();
            eprintln!("smoke-disk: external write, dirty editor -> conflict={conflict:?}, after save_all disk={disk:?}");
            let tabs = this.update_in(cx, |this, window, cx| {
                let i = this.active.unwrap_or(0);
                this.close_tab(i, window, cx);
                this.tabs.len()
            });
            eprintln!("smoke-disk: close tab during the conflict -> tabs={tabs:?} (still open)");
            let _ = ed.update(cx, |e, cx| e.resolve_conflict(false, cx));
            eprintln!("smoke-disk: Keep Mine -> disk={:?}", std::fs::read_to_string(&a).unwrap_or_default());
            let _ = std::fs::write(&a, "a = 4\n");
            wait(2000).await;
            let _ = ed.update(cx, |e, cx| {
                e.buffer.set_caret(0, false);
                e.buffer.insert("# again\n");
                cx.notify();
            });
            let _ = std::fs::write(&a, "a = 5\n");
            wait(2000).await;
            let _ = ed.update(cx, |e, cx| e.resolve_conflict(true, cx));
            eprintln!("smoke-disk: Reload from Disk -> editor={:?} dirty={:?}", text(cx), ed.read_with(cx, |e, _| e.buffer.is_dirty()).ok());

            // A file created by another program shows up in the Project view.
            let _ = std::fs::write(root.join("disk_created.py"), "");
            wait(2000).await;
            let listed = this.update(cx, |this, _| this.tree.rows().to_vec().iter().any(|r| this.tree.nodes[r.id].name == "disk_created.py")).unwrap_or(false);
            eprintln!("smoke-disk: created outside -> in tree={listed}");

            // Deleted outside with nothing unsaved: the tab closes.
            let _ = std::fs::remove_file(&a);
            wait(2000).await;
            let open = this.read_with(cx, |this, cx| this.editors().any(|e| e.read(cx).path.as_deref() == Some(a.as_path()))).unwrap_or(true);
            eprintln!("smoke-disk: deleted outside -> tab open={open}");

            // A file in the ANSI code page, which non-UTF-8 files are read as: the label is
            // this machine's code page (windows-1251 on Russian Windows, windows-1252 on
            // English), the text one that code page has.
            let legacy = text::encoding::system_legacy();
            let sample = ["# привет\n", "# café\n"].into_iter().find(|s| !legacy.encode(s).2).unwrap_or("# x\n");
            let w = root.join("disk_legacy.py");
            let (bytes, _, _) = legacy.encode(sample);
            let _ = std::fs::write(&w, &bytes);
            let _ = this.update_in(cx, |this, window, cx| {
                this.open_file(&w, window, cx);
                if let Some(e) = this.active_editor().cloned() {
                    let label = e.read(cx).encoding_label();
                    e.update(cx, |e, _| {
                        e.buffer.set_caret(0, false);
                        e.buffer.insert("x = 1\n");
                    });
                    this.save_all(cx);
                    let raw = std::fs::read(&w).unwrap_or_default();
                    let mut want = b"x = 1\n".to_vec();
                    want.extend_from_slice(&bytes);
                    eprintln!("smoke-disk: {} file -> label={label}, bytes kept after edit+save={}", legacy.name(), raw == want);
                }
                let b = this.root.join("disk_blob.bin");
                let _ = std::fs::write(&b, [0x89, b'P', b'N', b'G', 0, 0, 1, 2]);
                this.open_file(&b, window, cx);
                let err = this.active_editor().and_then(|e| e.read(cx).read_error.clone());
                eprintln!("smoke-disk: binary file -> {err:?}");
            });
            eprintln!("smoke-disk: done");
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}
