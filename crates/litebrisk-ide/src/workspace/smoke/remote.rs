//! `LITEBRISK_IDE_SMOKE_REMOTE=1` on an empty folder: comparing two folders (copy, undo), the
//! deployment to a server and GitLab's merge requests. No host is contacted: `ssh` on the PATH
//! is `crates/deploy/examples/fake_ssh.rs`, whose "server" is the folder `FAKE_SSH_HOME`
//! (without it that part fails), and GitLab is `forge::fake` at 127.0.0.1. Exits with code 1
//! on a failed check. `=folders|ask|config|upload|server|delete|login|gitlab|files` stops at
//! that place, for screenshots.

use super::super::pr_ui::sign_in::smoke as gitlab;
use crate::folder_view::FolderView;
use crate::workspace::{Tab, Workspace};
use forge::fake::{Fake, TOKEN};
use gpui::{AsyncWindowContext, ClipboardItem, Context, Entity, WeakEntity, Window};
use keymap::Action;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The project's folder on the fake server.
const FOLDER: &str = "site/мой проект";

async fn wait(this: &WeakEntity<Workspace>, cx: &mut AsyncWindowContext, until: impl Fn(&Workspace, &gpui::App) -> bool) -> bool {
    for _ in 0..150 {
        if this.update(cx, |t, cx| until(t, cx)).unwrap_or(false) {
            return true;
        }
        cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    false
}

fn view(t: &Workspace) -> Option<Entity<FolderView>> {
    match t.active.and_then(|i| t.tabs.get(i)) {
        Some(Tab::Folders(v)) => Some(v.clone()),
        _ => None,
    }
}

fn lines(t: &Workspace, cx: &gpui::App) -> Vec<String> {
    view(t).filter(|v| !v.read(cx).is_running()).map(|v| v.read(cx).lines()).unwrap_or_default()
}

fn job(t: &Workspace) -> String {
    t.file_job_state().map(|s| s.0).unwrap_or_default()
}

fn note(t: &Workspace, path: &str) -> String {
    t.file_job_state().and_then(|s| s.1.into_iter().find(|f| f.path == path)).map(|f| f.note).unwrap_or_default()
}

fn write(p: &Path, text: &str) {
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = std::fs::write(p, text) {
        eprintln!("smoke-remote: cannot write {}: {e}", p.display());
    }
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

fn select(t: &mut Workspace, paths: &[&Path], window: &mut Window) {
    let ids: Vec<_> = paths.iter().filter_map(|p| t.tree.reveal(p)).collect();
    t.tree_selected = ids.first().copied();
    t.compare.multi = ids.into_iter().skip(1).collect();
    window.focus(&t.tree_focus);
}

fn configure(t: &mut Workspace, host: &str, on_save: bool, window: &mut Window, cx: &mut Context<Workspace>) {
    t.dispatch(Action::DeploymentConfiguration, window, cx);
    if let Some([h, f]) = t.deploy.dialog.as_ref().map(|d| [d.fields()[0].clone(), d.fields()[1].clone()]) {
        h.update(cx, |e, cx| e.replace_all_text(host, cx));
        f.update(cx, |e, cx| e.replace_all_text(FOLDER, cx));
    }
    if let Some(d) = t.deploy.dialog.as_mut() {
        d.set_upload_on_save(on_save);
    }
}

impl Workspace {
    pub(in crate::workspace) fn remote_smoke(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stop = std::env::var("LITEBRISK_IDE_SMOKE_REMOTE").unwrap_or_default();
        let root = self.root.clone();
        let (a, b) = (root.join("left"), root.join("right"));
        for (p, text) in [
            ("left/same.txt", "same\n"),
            ("right/same.txt", "same\n"),
            ("left/eol.txt", "one\r\ntwo\r\n"),
            ("right/eol.txt", "one\ntwo\n"),
            ("left/changed.txt", "new text\n"),
            ("right/changed.txt", "old\n"),
            ("left/только слева.txt", "left\n"),
            ("right/new/r.txt", "right\n"),
            ("left/.venv/pyvenv.cfg", "home = x\n"),
            (".env", "SECRET=1\n"),
        ] {
            write(&root.join(p), text);
        }
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = false;
            let mut check = |ok: bool, what: &str| {
                eprintln!("smoke-remote: {} {what}", if ok { "ok" } else { "FAIL" });
                failed |= !ok;
            };
            let bg = cx.background_executor().clone();
            let pause = |ms| bg.timer(Duration::from_millis(ms));
            pause(800).await;
            let act = |cx: &mut AsyncWindowContext, a: Action| this.update_in(cx, |t, window, cx| t.dispatch(a, window, cx));
            let go = |cx: &mut AsyncWindowContext| this.update(cx, |t, cx| t.file_job_go(cx));
            let press = |cx: &mut AsyncWindowContext, k: &'static str| this.update_in(cx, |t, window, cx| t.smoke_press(k, window, cx));
            let on_view = |cx: &mut AsyncWindowContext, f: fn(&mut FolderView, &mut Context<FolderView>)| {
                this.update(cx, |t, cx| view(t).map(|v| v.update(cx, f)))
            };

            // --- Two folders ---
            let _ = this.update_in(cx, |t, window, cx| {
                t.reload_tree_near(&root);
                select(t, &[&a, &b], window);
                t.dispatch(Action::CompareFiles, window, cx);
            });
            let all = ["≠ changed.txt", "≠ eol.txt", "→ new/r.txt", "← только слева.txt"];
            check(wait(&this, cx, |t, cx| lines(t, cx) == all).await, "Ctrl+D on two folders lists what differs, without .venv");
            if stop == "folders" {
                return;
            }
            let _ = on_view(cx, |v, cx| {
                v.select_all();
                v.copy_selected(true, cx);
            });
            check(wait(&this, cx, |t, _| job(t).starts_with("ask")).await, "copying asks first");
            let _ = this.update(cx, |t, _| {
                check(note(t, "только слева.txt") == "New" && note(t, "changed.txt").starts_with("Overwrites"), "the list says what is overwritten");
            });
            check(read(&b.join("changed.txt")) == "old\n", "nothing is written before the answer");
            if stop == "ask" {
                return;
            }
            let _ = go(cx);
            check(wait(&this, cx, |t, cx| job(t).is_empty() && lines(t, cx) == ["→ new/r.txt"]).await, "the copies are equal, what is only right stays");
            check(read(&b.join("eol.txt")) == "one\r\ntwo\r\n" && read(&b.join("только слева.txt")) == "left\n", "copied byte for byte");
            let _ = on_view(cx, |_, cx| cx.emit(crate::folder_view::FolderEvent::UndoCopy));
            check(wait(&this, cx, |t, cx| job(t).is_empty() && lines(t, cx) == all).await, "Undo Copy brings everything back");
            check(read(&b.join("changed.txt")) == "old\n" && !b.join("только слева.txt").exists(), "the old text and no new file");
            let row = |cx: &mut AsyncWindowContext| on_view(cx, |v, cx| v.open_first(cx));
            let _ = row(cx);
            let diff = |t: &Workspace, _: &gpui::App| matches!(t.active.and_then(|i| t.tabs.get(i)), Some(Tab::Diff(_)));
            check(wait(&this, cx, diff).await, "Enter opens the diff of a file");

            // --- The server ---
            let home = std::env::var_os("FAKE_SSH_HOME").map(PathBuf::from).unwrap_or_default();
            check(home.is_dir(), "FAKE_SSH_HOME is the fake server's folder");
            let there = home.join(FOLDER);
            let _ = this.update_in(cx, |t, window, cx| configure(t, "refused", false, window, cx));
            if stop == "config" {
                return;
            }
            let _ = this.update_in(cx, |t, window, cx| {
                t.save_deploy_config(window, cx);
                select(t, &[&root], window);
                t.dispatch(Action::UploadToServer, window, cx);
            });
            let refused = |t: &Workspace, _: &gpui::App| t.toast.as_ref().is_some_and(|x| x.1 && x.0.contains("Connection refused"));
            check(wait(&this, cx, refused).await, "ssh's own words when it cannot connect");
            let _ = this.update_in(cx, |t, window, cx| {
                configure(t, "fake", false, window, cx);
                t.save_deploy_config(window, cx);
            });
            write(&there.join("left/changed.txt"), "from the server\n");
            write(&there.join("old.txt"), "old\n");
            let _ = this.update_in(cx, |t, window, cx| {
                select(t, &[&root], window);
                t.dispatch(Action::UploadToServer, window, cx);
            });
            check(wait(&this, cx, |t, _| job(t).starts_with("ask")).await, "the first upload asks");
            let _ = this.update(cx, |t, _| {
                check(note(t, "left/changed.txt").contains("did not come from here"), "the file that is there already is marked");
                check(note(t, "right/new/r.txt") == "New" && note(t, ".env").is_empty(), "new files are listed, .env is not");
            });
            check(read(&there.join("left/changed.txt")) == "from the server\n", "nothing is uploaded before the answer");
            if stop == "upload" {
                return;
            }
            let _ = go(cx);
            check(wait(&this, cx, |t, _| job(t).is_empty()).await, "the upload ends");
            let uploaded = read(&there.join("left/changed.txt")) == "new text\n" && read(&there.join("left/только слева.txt")) == "left\n";
            check(uploaded && !there.join(".env").exists() && there.join("old.txt").exists(), "the files are there, .env is not, nothing was deleted");

            // Changed on both sides: asks again, and Esc leaves the server's file.
            write(&there.join("left/changed.txt"), "edited on the server\n");
            write(&a.join("changed.txt"), "edited here\n");
            let _ = act(cx, Action::UploadChangedFiles);
            check(wait(&this, cx, |t, _| job(t).starts_with("ask")).await, "a file that changed there is not overwritten without a question");
            let _ = this.update(cx, |t, _| check(note(t, "left/changed.txt").contains("changes made on the server"), "and the question says so"));
            let _ = press(cx, "escape");
            check(read(&there.join("left/changed.txt")) == "edited on the server\n", "Esc uploads nothing");

            let _ = this.update_in(cx, |t, window, cx| {
                select(t, &[&root], window);
                t.dispatch(Action::SyncWithServer, window, cx);
            });
            let rows = ["≠ left/changed.txt", "← old.txt"];
            check(wait(&this, cx, |t, cx| lines(t, cx) == rows).await, "the comparison with the server");
            if stop == "server" {
                return;
            }
            let _ = row(cx);
            check(wait(&this, cx, diff).await, "the diff of the server's file");
            let _ = this.update(cx, |t, cx| {
                let Some(Tab::Diff(d)) = t.active.and_then(|i| t.tabs.get(i)) else { return };
                check(d.read(cx).summary().0.ends_with("left/changed.txt"), "names its place on the server");
            });
            let _ = act(cx, Action::SyncWithServer);
            wait(&this, cx, |t, cx| lines(t, cx) == rows).await;
            let _ = on_view(cx, |v, cx| {
                v.select_last();
                v.delete_selected(cx);
            });
            check(wait(&this, cx, |t, _| job(t).starts_with("ask")).await, "deleting on the server asks with the names");
            if stop == "delete" {
                return;
            }
            let _ = press(cx, "enter");
            pause(300).await;
            check(there.join("old.txt").exists(), "Enter alone does not delete");
            let _ = go(cx);
            check(wait(&this, cx, |t, cx| job(t).is_empty() && lines(t, cx) == rows[..1]).await, "the named file is deleted");
            check(!there.join("old.txt").exists() && there.join("left/same.txt").exists(), "and only that one");
            let _ = act(cx, Action::DownloadChangedFiles);
            check(wait(&this, cx, |t, _| job(t).starts_with("ask")).await, "a download over local changes asks");
            let _ = go(cx);
            check(wait(&this, cx, |t, _| job(t).is_empty()).await && read(&a.join("changed.txt")) == "edited on the server\n", "the server's file is here");

            let _ = this.update(cx, |t, _| {
                let labels = t.deploy_menu(false).labels();
                let expected = ["Deployment:", "Upload to fake", "Download from fake", "Compare with Deployed Version on fake", "Sync with Deployed to fake…"];
                check(labels.starts_with(&expected.map(String::from)), "Tools › Deployment names the server");
            });

            // Upload on save.
            let _ = this.update_in(cx, |t, window, cx| {
                configure(t, "fake", true, window, cx);
                t.save_deploy_config(window, cx);
                t.open_file(&a.join("same.txt"), window, cx);
                if let Some(e) = t.active_editor().cloned() {
                    e.update(cx, |e, cx| e.replace_all_text("saved here\n", cx));
                }
                t.save_all(cx);
            });
            let there_same = there.join("left/same.txt");
            check(wait(&this, cx, |t, _| job(t).is_empty() && read(&there_same) == "saved here\n").await, "a saved file is uploaded");
            let parts = std::fs::read_dir(there.join("left")).map(|d| d.flatten().count()).unwrap_or(0);
            check(parts == 4, "no temporary file is left there");

            // --- GitLab ---
            let Ok(fake) = Fake::start() else { return check(false, "the fake GitLab server") };
            write(&root.join(".git/config"), &format!("[remote \"origin\"]\n\turl = http://{}/team/app.git\n", fake.host));
            let clipboard = this.update(cx, |_, cx| cx.read_from_clipboard()).ok().flatten();
            let _ = this.update_in(cx, |t, window, cx| {
                gitlab::open(t, window, cx);
                t.dispatch(Action::ViewPullRequests, window, cx);
            });
            check(wait(&this, cx, |t, cx| gitlab::state(t, cx).starts_with("login")).await, "GitLab asks for a token");
            if stop == "login" {
                return;
            }
            let paste = |cx: &mut AsyncWindowContext, text: &str| {
                this.update_in(cx, |t, window, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
                    window.focus(&t.pulls.focus);
                    t.smoke_press("ctrl-v", window, cx);
                })
            };
            let _ = paste(cx, "glpat-wrong");
            let refused = wait(&this, cx, |t, cx| gitlab::state(t, cx).contains("does not accept")).await;
            let state = this.update(cx, |t, cx| gitlab::state(t, cx)).unwrap_or_default();
            check(refused, &format!("a wrong token is refused: {state}"));
            let _ = this.update(cx, |t, cx| check(!gitlab::state(t, cx).contains("glpat"), "and is not shown"));
            let _ = paste(cx, TOKEN);
            let loaded = wait(&this, cx, |t, cx| gitlab::state(t, cx) == "list 2, !7, files 3, +1 -1, checks 4, threads 1").await;
            check(loaded, "the merge requests, with changes, pipeline and discussion");
            let _ = this.update(cx, |_, cx| cx.write_to_clipboard(clipboard.unwrap_or_else(|| ClipboardItem::new_string(String::new()))));
            if stop == "files" || stop == "gitlab" {
                let _ = this.update(cx, |t, cx| gitlab::show(t, stop == "files", cx));
                return;
            }
            let _ = this.update(cx, |t, cx| {
                let menu: Vec<String> = t.main_menu_entries(cx).iter().flat_map(|e| e.labels()).skip_while(|l| l != "GitLab:").take(4).collect();
                check(menu == ["GitLab:", "Create Merge Request…", "View Merge Requests", "Copy GitLab Link"], "Git › GitLab");
            });
            let _ = this.update_in(cx, gitlab::approve);
            let question = |t: &Workspace, cx: &gpui::App| gitlab::question(t, cx) == "Approve !7?";
            check(wait(&this, cx, question).await && fake.writes().is_empty(), "approving asks first");
            let _ = this.update(cx, gitlab::send);
            let mut sent = false;
            for _ in 0..50 {
                sent = fake.writes().iter().any(|w| w.path.ends_with("merge_requests/7/approve"));
                if sent {
                    break;
                }
                pause(100).await;
            }
            check(sent, "and is sent");
            let kept = read(&platform::dirs::config_dir().join("credentials.json"));
            check(kept.contains(&fake.host) && !kept.contains(TOKEN), "the token is not kept as text");

            eprintln!("smoke-remote: {}", if failed { "FAIL" } else { "ok" });
            std::process::exit(failed as i32);
        })
        .detach();
    }
}
