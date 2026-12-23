//! `LITEBRISK_IDE_SMOKE_BROWSE=1` on an empty folder: Tools › Deployment › Browse Remote Host.
//! No host is contacted: `ssh` on the PATH is `crates/deploy/examples/fake_ssh.rs`, whose
//! "server" is the folder `FAKE_SSH_HOME`. The tree, a file opened, saved back, and one that
//! changed there meanwhile, new files and folders, renaming, permissions, search, uploading,
//! downloading and deleting with their questions, and a server that cannot be reached. Exits
//! with code 1 on a failed check. `=tree|menu|rename|changed|find|delete|refused` stops there.

use crate::remote_view::{Prompt, RemoteView};
use crate::workspace::Workspace;
use deploy::Config;
use gpui::{AsyncWindowContext, Context, Entity, WeakEntity, Window};
use keymap::Action;
use std::path::{Path, PathBuf};
use std::time::Duration;

async fn wait(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, until: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
    for _ in 0..200 {
        if this.update(cx, |t, cx| until(t, cx)).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    false
}

fn lines(t: &Workspace, cx: &gpui::App) -> Vec<String> {
    t.remote_view().filter(|v| !v.read(cx).is_busy()).map(|v| v.read(cx).lines()).unwrap_or_default()
}

fn job(t: &Workspace) -> String {
    t.file_job_state().map(|s| s.0).unwrap_or_default()
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

fn write(p: &Path, text: &str) {
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = std::fs::write(p, text) {
        eprintln!("smoke-browse: cannot write {}: {e}", p.display());
    }
}

fn set_up(t: &mut Workspace, host: &str, window: &mut Window, cx: &mut Context<Workspace>) {
    let cfg = Config { host: host.into(), folder: "site".into(), ..Config::default() };
    if let Err(e) = cfg.save(&t.root) {
        eprintln!("smoke-browse: cannot save the configuration: {e}");
    }
    t.browse_remote(cfg, window, cx);
}

impl Workspace {
    pub(in crate::workspace) fn browse_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stop = std::env::var("LITEBRISK_IDE_SMOKE_BROWSE").unwrap_or_default();
        let root = self.root.clone();
        let home = std::env::var_os("FAKE_SSH_HOME").map(PathBuf::from).unwrap_or_default();
        let site = home.join("site");
        write(&site.join("app/main.py"), "print('from the server')\n");
        write(&site.join("app/дані.txt"), "one\r\ntwo\r\n");
        write(&site.join("config.ini"), "[a]\n");
        write(&site.join("old/deep/x.txt"), "x\n");
        write(&root.join("upload/new.txt"), "here\n");
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-browse: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            check(home.is_dir(), "FAKE_SSH_HOME is the fake server's folder");
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            pause(800).await;
            let view = |cx: &mut AsyncWindowContext, f: &mut dyn FnMut(&mut RemoteView, &mut Window, &mut Context<RemoteView>)| {
                let v: Option<Entity<RemoteView>> = this.update(cx, |t, _| t.remote_view()).ok().flatten();
                if let Some(v) = v {
                    let _ = v.update_in(cx, |v, window, cx| f(v, window, cx));
                }
            };
            let go = |cx: &mut AsyncWindowContext| this.update(cx, |t, cx| t.file_job_go(cx));
            let shows = |t: &Workspace, cx: &gpui::App, want: &[&str]| lines(t, cx) == want;

            let _ = this.update_in(cx, |t, window, cx| set_up(t, "refused", window, cx));
            let refused = |t: &Workspace, cx: &gpui::App| t.remote_view().is_some_and(|v| v.read(cx).error().contains("Connection refused"));
            check(wait(&this, cx, refused).await, "ssh's own words when it cannot connect");
            if stop == "refused" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| {
                t.dispatch(Action::CloseTab, window, cx);
                set_up(t, "fake", window, cx);
            });
            let first = ["app/", "old/", "config.ini"];
            check(wait(&this, cx, |t, cx| shows(t, cx, &first)).await, "the folder of the project, folders first");
            view(cx, &mut |v, _, cx| {
                v.select(&["app"], cx);
                v.enter(cx);
            });
            let open = ["app/", "  main.py", "  дані.txt", "old/", "config.ini"];
            check(wait(&this, cx, |t, cx| shows(t, cx, &open)).await, "a folder opens in place");
            if stop == "tree" {
                return;
            }
            if stop == "menu" {
                view(cx, &mut |_, _, cx| cx.emit(crate::remote_view::RemoteEvent::Menu(gpui::point(gpui::px(420.), gpui::px(160.)))));
                return;
            }

            // --- Editing ---
            view(cx, &mut |v, _, cx| {
                v.select(&["дані.txt"], cx);
                v.enter(cx);
            });
            let opened = |t: &Workspace, cx: &gpui::App| t.active_editor().is_some_and(|e| e.read(cx).title().contains("дані.txt"));
            check(wait(&this, cx, opened).await, "Enter opens a file");
            let save = |cx: &mut AsyncWindowContext, text: &'static str| {
                this.update(cx, |t, cx| {
                    if let Some(e) = t.active_editor().cloned() {
                        e.update(cx, |e, cx| e.replace_all_text(text, cx));
                    }
                    t.save_all(cx);
                })
            };
            let there = site.join("app/дані.txt");
            let _ = save(cx, "one\nthree\n");
            check(wait(&this, cx, |t, _| read(&there) == "one\r\nthree\r\n" && t.status.contains("Saved to")).await, "saving sends it back, with its line ends");
            write(&there, "edited on the server\n");
            let _ = save(cx, "mine\n");
            check(wait(&this, cx, |t, _| job(t).starts_with("ask The File on the Server Changed")).await, "a file that changed there meanwhile asks");
            check(read(&there) == "edited on the server\n", "and is not overwritten before the answer");
            if stop == "changed" {
                return;
            }
            let _ = go(cx);
            check(wait(&this, cx, |_, _| read(&there).trim() == "mine").await, "Overwrite writes it");

            // --- New, rename, permissions, search ---
            let _ = this.update_in(cx, |t, window, cx| set_up(t, "fake", window, cx));
            view(cx, &mut |v, window, cx| {
                v.select(&["config.ini"], cx);
                v.start(Prompt::NewFolder(v.folder()), window, cx);
                v.say("нова папка", window, cx);
            });
            check(wait(&this, cx, |t, cx| lines(t, cx).contains(&"нова папка/".to_string())).await && site.join("нова папка").is_dir(), "a new folder");
            view(cx, &mut |v, window, cx| {
                v.start(Prompt::NewFile(v.folder()), window, cx);
                v.say("a.txt", window, cx);
            });
            check(wait(&this, cx, |t, cx| lines(t, cx).contains(&"  a.txt".to_string())).await, "a new file in it, shown there");
            view(cx, &mut |v, window, cx| {
                v.select(&["config.ini"], cx);
                if let Some((p, _)) = v.single() {
                    v.start(Prompt::Rename(p), window, cx);
                }
                if stop != "rename" {
                    v.say("old", window, cx);
                }
            });
            if stop == "rename" {
                return;
            }
            let taken = |t: &Workspace, cx: &gpui::App| t.remote_view().is_some_and(|v| v.read(cx).error().contains("is there already"));
            check(wait(&this, cx, taken).await && site.join("config.ini").exists(), "a name that is taken is refused");
            view(cx, &mut |v, window, cx| {
                v.start(Prompt::Rename(format!("{}/config.ini", v.folder())), window, cx);
                v.say("b.ini", window, cx);
            });
            check(wait(&this, cx, |t, cx| lines(t, cx).contains(&"b.ini".to_string())).await && !site.join("config.ini").exists(), "renamed");
            view(cx, &mut |v, window, cx| {
                v.start(Prompt::Permissions(v.selection()), window, cx);
                v.say("9", window, cx);
            });
            check(this.update(cx, |t, cx| t.remote_view().is_some_and(|v| v.read(cx).error().contains("digits"))).unwrap_or(false), "permissions that are none are refused");
            view(cx, &mut |v, window, cx| v.say("600", window, cx));
            check(wait(&this, cx, |t, cx| t.remote_view().is_some_and(|v| !v.read(cx).is_busy() && v.read(cx).error().is_empty())).await, "permissions are set");
            view(cx, &mut |v, _, cx| {
                v.select(&["old"], cx);
                v.look_for("X.T", cx);
            });
            let found = |t: &Workspace, cx: &gpui::App| matches!(lines(t, cx).as_slice(), [one] if one.ends_with("/site/old/deep/x.txt"));
            check(wait(&this, cx, found).await, "search by a part of the name");
            if stop == "find" {
                return;
            }
            view(cx, &mut |v, _, cx| v.look_for("", cx));

            // --- Both ways, and deleting ---
            let (up, down) = (root.join("upload"), root.join("down"));
            let _ = std::fs::create_dir_all(&down);
            let copy = |cx: &mut AsyncWindowContext| {
                this.update(cx, |t, cx| {
                    let Some(v) = t.remote_view() else { return };
                    let dir = v.read(cx).folder().rsplit_once("/site").map(|p| format!("{}/site", p.0)).unwrap_or_default();
                    t.remote_upload(v, vec![up.clone()], dir, cx);
                })
            };
            let _ = copy(cx);
            check(wait(&this, cx, |t, _| job(t).is_empty() && read(&site.join("upload/new.txt")) == "here\n").await, "a new folder is uploaded without a question");
            write(&site.join("upload/new.txt"), "changed there\n");
            let _ = copy(cx);
            check(wait(&this, cx, |t, _| job(t).starts_with("ask Overwrite")).await && read(&site.join("upload/new.txt")) == "changed there\n", "overwriting asks");
            let _ = go(cx);
            check(wait(&this, cx, |t, _| job(t).is_empty() && read(&site.join("upload/new.txt")) == "here\n").await, "and then overwrites");
            wait(&this, cx, |t, cx| !lines(t, cx).is_empty()).await;
            view(cx, &mut |v, _, cx| v.select(&["old", "b.ini"], cx));
            let _ = this.update(cx, |t, cx| {
                let Some(v) = t.remote_view() else { return };
                let paths = v.read(cx).selection();
                t.remote_download(v, paths, down.clone(), cx);
            });
            check(wait(&this, cx, |t, _| job(t).is_empty() && read(&down.join("old/deep/x.txt")) == "x\n" && down.join("b.ini").exists()).await, "a file and a folder are downloaded");
            wait(&this, cx, |t, cx| !lines(t, cx).is_empty()).await;
            view(cx, &mut |v, _, cx| {
                v.select(&["old"], cx);
                cx.emit(crate::remote_view::RemoteEvent::Delete(v.selection()));
            });
            check(wait(&this, cx, |t, _| job(t) == "ask Delete on Server").await, "deleting asks");
            let note = this.update(cx, |t, _| t.file_job_state().map(|s| s.1[0].note.clone()).unwrap_or_default());
            check(note.is_ok_and(|n| n.ends_with(": 2")) && site.join("old").exists(), "with what is in the folder");
            if stop == "delete" {
                return;
            }
            let _ = go(cx);
            check(wait(&this, cx, |t, cx| job(t).is_empty() && !lines(t, cx).contains(&"old/".to_string()) && !site.join("old").exists()).await, "the folder is deleted");
            check(site.join("app/main.py").exists(), "and only that one");
            std::process::exit(failed as i32);
        })
        .detach();
    }
}
